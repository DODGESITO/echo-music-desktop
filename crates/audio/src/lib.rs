//! Audio playback for Echo Music: streams an AAC (m4a) file from the network and plays it
//! while it downloads.
//!
//! Playback starts as soon as the file header arrives. Seeking waits for the rest of the file
//! (a song is a few MB, so this is quick) and then reopens it with random access.

mod buffer;
mod effects;

pub use buffer::{StreamBuffer, StreamRequest};
pub use effects::{BANDS_HZ, Effects, MAX_GAIN_DB, MAX_SPEED, MIN_SPEED};

use effects::Fx;

use rodio::{Decoder, Player, Source};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// What the player is doing, as shown in the UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackState {
    Idle,
    Loading,
    Playing,
    Paused,
    /// The song played to the end.
    Ended,
}

/// Snapshot of the player, polled by the UI.
#[derive(Clone, Debug)]
pub struct Status {
    pub state: PlaybackState,
    pub position: Duration,
    pub duration: Option<Duration>,
    pub volume: f32,
    /// Set when the last song could not be played.
    pub error: Option<String>,
}

enum Command {
    Load {
        generation: u64,
        buffer: StreamBuffer,
        duration: Option<Duration>,
        start_at: Option<Duration>,
    },
    Seek {
        generation: u64,
        position: Duration,
    },
}

struct Shared {
    generation: u64,
    buffer: Option<StreamBuffer>,
    state: PlaybackState,
    duration: Option<Duration>,
    error: Option<String>,
    /// Volume as the slider shows it (0..1); the player gets a curved value.
    volume: f32,
    /// Loudness normalization for the song playing (1.0 = unchanged).
    gain: f32,
}

impl Shared {
    /// What the player gets: the slider's curve times the normalization, at most 100%.
    fn output_volume(&self) -> f32 {
        (self.volume * self.volume * self.gain).min(1.0)
    }
}

/// Plays one song at a time. Cheap to call from the UI thread: slow work runs on a worker thread.
pub struct AudioEngine {
    agent: ureq::Agent,
    player: Arc<Player>,
    shared: Arc<Mutex<Shared>>,
    commands: Sender<Command>,
    effects: Arc<Effects>,
}

impl AudioEngine {
    /// Opens the default output device.
    pub fn new(agent: ureq::Agent) -> Result<Self, String> {
        let (player_tx, player_rx) = mpsc::channel::<Result<Arc<Player>, String>>();
        let (commands, command_rx) = mpsc::channel::<Command>();
        let shared = Arc::new(Mutex::new(Shared {
            generation: 0,
            buffer: None,
            state: PlaybackState::Idle,
            duration: None,
            error: None,
            volume: 1.0,
            gain: 1.0,
        }));
        let effects = Arc::new(Effects::default());
        let worker_shared = shared.clone();
        let worker_effects = effects.clone();
        thread::Builder::new()
            .name("audio".into())
            .spawn(move || {
                // The device handle must stay on this thread and alive for as long as audio plays.
                let mut sink = match rodio::DeviceSinkBuilder::open_default_sink() {
                    Ok(sink) => sink,
                    Err(error) => {
                        let _ = player_tx.send(Err(format!("no audio device: {error}")));
                        return;
                    }
                };
                sink.log_on_drop(false);
                let player = Arc::new(Player::connect_new(sink.mixer()));
                let _ = player_tx.send(Ok(player.clone()));
                run_worker(&player, &worker_shared, &worker_effects, command_rx);
            })
            .map_err(|e| e.to_string())?;
        let player = player_rx.recv().map_err(|e| e.to_string())??;
        Ok(AudioEngine {
            agent,
            player,
            shared,
            commands,
            effects,
        })
    }

    /// Equalizer, speed and fades, shared with the audio thread.
    pub fn effects(&self) -> &Effects {
        &self.effects
    }

    /// Loudness normalization for the song playing, as a volume factor (1.0 = unchanged).
    pub fn set_gain(&self, gain: f32) {
        let mut shared = self.shared.lock().unwrap();
        shared.gain = gain.clamp(0.0, 4.0);
        self.player.set_volume(shared.output_volume());
    }

    /// Starts streaming `request` for the song [`AudioEngine::prepare`] returned `token` for.
    /// Returns false (and does nothing) if another song was asked for since.
    pub fn load(&self, token: u64, request: StreamRequest) -> bool {
        let mut shared = self.shared.lock().unwrap();
        if shared.generation != token {
            return false;
        }
        let duration = request.duration.or(shared.duration);
        let start_at = request.start_at.filter(|d| !d.is_zero());
        let buffer = StreamBuffer::start(self.agent.clone(), request);
        if let Some(old) = shared.buffer.replace(buffer.clone()) {
            old.cancel();
        }
        shared.state = PlaybackState::Loading;
        shared.duration = duration;
        shared.error = None;
        self.effects.set_duration(duration);
        let _ = self.commands.send(Command::Load {
            generation: token,
            buffer,
            duration,
            start_at,
        });
        true
    }

    /// Stops the current song and shows a loading state while the caller looks up the next stream.
    /// Returns a token for [`AudioEngine::fail`], so a late failure does not hide a newer song.
    pub fn prepare(&self, duration: Option<Duration>) -> u64 {
        let mut shared = self.shared.lock().unwrap();
        if let Some(old) = shared.buffer.take() {
            old.cancel();
        }
        shared.generation += 1;
        shared.state = PlaybackState::Loading;
        shared.duration = duration;
        shared.error = None;
        self.player.pause();
        shared.generation
    }

    /// Reports a failure found before playback could start (for example, no stream found).
    pub fn fail(&self, token: u64, error: String) {
        let mut shared = self.shared.lock().unwrap();
        if shared.generation == token {
            shared.state = PlaybackState::Idle;
            shared.error = Some(error);
        }
    }

    /// The value [`AudioEngine::prepare`] returned last, to check a lookup is still wanted.
    pub fn current_token(&self) -> u64 {
        self.shared.lock().unwrap().generation
    }

    pub fn play(&self) {
        let mut shared = self.shared.lock().unwrap();
        if shared.state == PlaybackState::Paused {
            shared.state = PlaybackState::Playing;
            self.player.play();
        }
    }

    pub fn pause(&self) {
        let mut shared = self.shared.lock().unwrap();
        if shared.state == PlaybackState::Playing {
            shared.state = PlaybackState::Paused;
            self.player.pause();
        }
    }

    pub fn toggle(&self) {
        let state = self.shared.lock().unwrap().state;
        match state {
            PlaybackState::Playing => self.pause(),
            PlaybackState::Paused => self.play(),
            _ => {}
        }
    }

    pub fn seek(&self, position: Duration) {
        let generation = self.shared.lock().unwrap().generation;
        let _ = self.commands.send(Command::Seek {
            generation,
            position,
        });
    }

    /// 0.0 to 1.0, as on the slider.
    pub fn set_volume(&self, volume: f32) {
        let mut shared = self.shared.lock().unwrap();
        shared.volume = volume.clamp(0.0, 1.0);
        // Perceived loudness is roughly logarithmic, so the slider uses a curve.
        self.player.set_volume(shared.output_volume());
    }

    pub fn status(&self) -> Status {
        let mut shared = self.shared.lock().unwrap();
        if shared.state == PlaybackState::Playing && self.player.empty() {
            shared.state = PlaybackState::Ended;
        }
        Status {
            state: shared.state,
            position: match shared.state {
                PlaybackState::Idle | PlaybackState::Loading => Duration::ZERO,
                // The effects know the song's own time (at 2x it moves twice as fast).
                _ => self.effects.position(),
            },
            duration: shared.duration,
            volume: shared.volume,
            error: shared.error.clone(),
        }
    }
}

fn run_worker(
    player: &Player,
    shared: &Mutex<Shared>,
    effects: &Arc<Effects>,
    commands: Receiver<Command>,
) {
    for command in commands {
        match command {
            Command::Load {
                generation,
                buffer,
                duration,
                start_at,
            } => {
                player.clear();
                if let Some(position) = start_at {
                    // Resuming: open with random access and jump straight to the saved spot.
                    let result = seek_reopen(player, &buffer, effects, position, false);
                    let mut shared = shared.lock().unwrap();
                    if shared.generation == generation {
                        match result {
                            Ok(()) => shared.state = PlaybackState::Playing,
                            Err(error) => {
                                shared.state = PlaybackState::Idle;
                                shared.error = Some(format!("No se pudo abrir el audio: {error}"));
                            }
                        }
                    } else {
                        player.clear();
                    }
                    continue;
                }
                // Not seekable on purpose: a seekable mp4 is scanned to the end before it plays.
                let decoder = Decoder::builder()
                    .with_data(buffer.reader())
                    .with_hint("m4a")
                    .with_mime_type("audio/mp4")
                    .with_seekable(false)
                    .build();
                let mut shared = shared.lock().unwrap();
                if shared.generation != generation {
                    continue;
                }
                match decoder {
                    Ok(decoder) => {
                        if shared.duration.is_none() {
                            shared.duration = decoder.total_duration().or(duration);
                            effects.set_duration(shared.duration);
                        }
                        player.append(Fx::new(decoder, effects.clone(), Duration::ZERO));
                        player.play();
                        shared.state = PlaybackState::Playing;
                    }
                    Err(error) => {
                        shared.state = PlaybackState::Idle;
                        shared.error = Some(format!("No se pudo abrir el audio: {error}"));
                    }
                }
            }
            Command::Seek {
                generation,
                position,
            } => {
                let (buffer, was_paused) = {
                    let shared = shared.lock().unwrap();
                    if shared.generation != generation {
                        continue;
                    }
                    match (&shared.buffer, shared.state) {
                        (
                            Some(buffer),
                            PlaybackState::Playing | PlaybackState::Paused | PlaybackState::Ended,
                        ) => (buffer.clone(), shared.state == PlaybackState::Paused),
                        _ => continue,
                    }
                };
                if let Err(error) = seek_reopen(player, &buffer, effects, position, was_paused) {
                    log::warn!("seek failed: {error}");
                    continue;
                }
                let mut shared = shared.lock().unwrap();
                if shared.generation == generation {
                    shared.state = if was_paused {
                        PlaybackState::Paused
                    } else {
                        PlaybackState::Playing
                    };
                }
            }
        }
    }
}

/// Reopens the fully downloaded file with random access and jumps to `position`.
fn seek_reopen(
    player: &Player,
    buffer: &StreamBuffer,
    effects: &Arc<Effects>,
    position: Duration,
    paused: bool,
) -> Result<(), String> {
    buffer.wait_complete().map_err(|e| e.to_string())?;
    let decoder = Decoder::builder()
        .with_data(buffer.reader())
        .with_hint("m4a")
        .with_mime_type("audio/mp4")
        .with_byte_len(buffer.total_len())
        .build()
        .map_err(|e| e.to_string())?;
    player.clear();
    player.append(Fx::new(decoder, effects.clone(), Duration::ZERO));
    player.try_seek(position).map_err(|e| e.to_string())?;
    if !paused {
        player.play();
    }
    Ok(())
}
