//! Audio playback for Echo Music: streams an AAC (m4a) file from the network and plays it
//! while it downloads.
//!
//! Playback starts as soon as the file header arrives. Seeking waits for the rest of the file
//! (a song is a few MB, so this is quick) and then reopens it with random access.

mod buffer;
mod effects;
mod opus;
mod output;

pub use buffer::{StreamBuffer, StreamReader, StreamRequest};
pub use effects::{BANDS_HZ, Effects, MAX_GAIN_DB, MAX_SPEED, MIN_SPEED};

pub use output::{OutputDevice, outputs};

use effects::Fx;

use rodio::{Decoder, MixerDeviceSink, Player, Source};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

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
        format: Format,
        duration: Option<Duration>,
        start_at: Option<Duration>,
    },
    Seek {
        generation: u64,
        position: Duration,
    },
    /// Play through this device from now on (`None`: the one Windows uses).
    Output {
        id: Option<String>,
    },
    /// The device opened by the switch with this number is gone (unplugged).
    OutputLost {
        opened: u64,
    },
}

/// Any of the decoders: symphonia's formats or Opus in WebM.
type Sound = Box<dyn Source + Send>;

/// What kind of file the buffer holds, for the decoder.
#[derive(Clone)]
struct Format {
    /// File extension: "m4a" for YouTube streams.
    hint: String,
}

impl Format {
    fn of(path: &Path) -> Self {
        let hint = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("m4a")
            .to_ascii_lowercase();
        Format { hint }
    }

    fn stream() -> Self {
        Format { hint: "m4a".into() }
    }

    fn decoder(&self, buffer: &StreamBuffer, seekable: bool) -> Result<Sound, String> {
        // YouTube's best sound comes as WebM, whatever the file is called.
        if opus::is_webm(buffer) {
            return Ok(Box::new(opus::OpusSource::new(buffer, seekable)?));
        }
        let mut builder = Decoder::builder()
            .with_data(buffer.reader())
            .with_hint(&self.hint);
        if matches!(self.hint.as_str(), "m4a" | "mp4" | "aac") {
            builder = builder.with_mime_type("audio/mp4");
        }
        let builder = if seekable {
            builder
                .with_byte_len(buffer.total_len())
                .with_seekable(true)
        } else {
            // Not seekable on purpose: a seekable mp4 is scanned to the end before it plays.
            builder.with_seekable(false)
        };
        let decoder = builder.build().map_err(|e| e.to_string())?;
        Ok(Box::new(decoder))
    }
}

struct Shared {
    /// Replaced when the output device changes.
    player: Arc<Player>,
    generation: u64,
    buffer: Option<StreamBuffer>,
    format: Format,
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
    shared: Arc<Mutex<Shared>>,
    commands: Sender<Command>,
    effects: Arc<Effects>,
}

impl AudioEngine {
    /// Opens the default output device.
    pub fn new(agent: ureq::Agent) -> Result<Self, String> {
        let (shared_tx, shared_rx) = mpsc::channel::<Result<Arc<Mutex<Shared>>, String>>();
        let (commands, command_rx) = mpsc::channel::<Command>();
        let effects = Arc::new(Effects::default());
        let worker_effects = effects.clone();
        let worker_commands = commands.clone();
        thread::Builder::new()
            .name("audio".into())
            .spawn(move || {
                // The device handle must stay on this thread and alive for as long as audio plays.
                let mut sink = match rodio::DeviceSinkBuilder::open_default_sink() {
                    Ok(sink) => sink,
                    Err(error) => {
                        let _ = shared_tx.send(Err(format!("no audio device: {error}")));
                        return;
                    }
                };
                sink.log_on_drop(false);
                let shared = Arc::new(Mutex::new(Shared {
                    player: Arc::new(Player::connect_new(sink.mixer())),
                    generation: 0,
                    buffer: None,
                    format: Format::stream(),
                    state: PlaybackState::Idle,
                    duration: None,
                    error: None,
                    volume: 1.0,
                    gain: 1.0,
                }));
                let _ = shared_tx.send(Ok(shared.clone()));
                run_worker(sink, &shared, &worker_effects, command_rx, worker_commands);
            })
            .map_err(|e| e.to_string())?;
        let shared = shared_rx.recv().map_err(|e| e.to_string())??;
        Ok(AudioEngine {
            agent,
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
        // While loading, the song before may still be fading out: its volume stays.
        if shared.state != PlaybackState::Loading {
            shared.player.set_volume(shared.output_volume());
        }
    }

    /// Plays through the device with this id from now on, going on where the song is.
    /// `None`, or a device that is not there: the one Windows uses.
    pub fn set_output(&self, id: Option<String>) {
        let _ = self.commands.send(Command::Output { id });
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
        self.start(
            &mut shared,
            token,
            buffer,
            Format::stream(),
            duration,
            start_at,
        );
        true
    }

    /// Plays a file from disk (a download or a song on this PC), like [`AudioEngine::load`].
    pub fn load_file(
        &self,
        token: u64,
        path: &Path,
        duration: Option<Duration>,
        start_at: Option<Duration>,
    ) -> bool {
        let mut shared = self.shared.lock().unwrap();
        if shared.generation != token {
            return false;
        }
        let buffer = match StreamBuffer::from_file(path.to_path_buf()) {
            Ok(buffer) => buffer,
            Err(error) => {
                shared.state = PlaybackState::Idle;
                shared.error = Some(format!("No se pudo abrir el archivo: {error}"));
                return true;
            }
        };
        let duration = duration.or(shared.duration);
        let start_at = start_at.filter(|d| !d.is_zero());
        self.start(
            &mut shared,
            token,
            buffer,
            Format::of(path),
            duration,
            start_at,
        );
        true
    }

    fn start(
        &self,
        shared: &mut Shared,
        token: u64,
        buffer: StreamBuffer,
        format: Format,
        duration: Option<Duration>,
        start_at: Option<Duration>,
    ) {
        if let Some(old) = shared.buffer.replace(buffer.clone()) {
            old.cancel();
        }
        shared.format = format.clone();
        shared.state = PlaybackState::Loading;
        shared.duration = duration;
        shared.error = None;
        self.effects.set_duration(duration);
        let _ = self.commands.send(Command::Load {
            generation: token,
            buffer,
            format,
            duration,
            start_at,
        });
    }

    /// Stops the current song and shows a loading state while the caller looks up the next stream.
    /// Returns a token for [`AudioEngine::fail`], so a late failure does not hide a newer song.
    pub fn prepare(&self, duration: Option<Duration>) -> u64 {
        let mut shared = self.shared.lock().unwrap();
        if let Some(old) = shared.buffer.take() {
            old.cancel();
        }
        shared.generation += 1;
        if shared.state == PlaybackState::Playing && self.effects.smooth_skip() {
            self.effects.leave();
        } else if shared.state != PlaybackState::Loading {
            shared.player.pause();
        }
        shared.state = PlaybackState::Loading;
        shared.duration = duration;
        shared.error = None;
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
            shared.player.play();
        }
    }

    pub fn pause(&self) {
        let mut shared = self.shared.lock().unwrap();
        if shared.state == PlaybackState::Playing {
            shared.state = PlaybackState::Paused;
            shared.player.pause();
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
        shared.player.set_volume(shared.output_volume());
    }

    pub fn status(&self) -> Status {
        let mut shared = self.shared.lock().unwrap();
        if shared.state == PlaybackState::Playing && shared.player.empty() {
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

/// Lets a skipped song finish its fade, unless another one was asked for meanwhile.
fn wait_for_fade(player: &Player, shared: &Mutex<Shared>, generation: u64) {
    // A little more than the fade: the device plays what is already in its buffer.
    let end = Instant::now() + effects::SKIP_FADE + Duration::from_millis(100);
    while !player.empty() && !player.is_paused() && Instant::now() < end {
        if shared.lock().unwrap().generation != generation {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn run_worker(
    mut sink: MixerDeviceSink,
    shared: &Mutex<Shared>,
    effects: &Arc<Effects>,
    commands: Receiver<Command>,
    sender: Sender<Command>,
) {
    let mut opened = 0;
    for command in commands {
        let player = shared.lock().unwrap().player.clone();
        let player = player.as_ref();
        match command {
            Command::Output { id } => {
                opened += 1;
                switch_output(&mut sink, shared, effects, id, opened, &sender);
            }
            Command::OutputLost { opened: lost } => {
                if lost == opened {
                    log::warn!("the audio device is gone, using the default one");
                    opened += 1;
                    switch_output(&mut sink, shared, effects, None, opened, &sender);
                }
            }
            Command::Load {
                generation,
                buffer,
                format,
                duration,
                start_at,
            } => {
                if effects.smooth_skip() {
                    wait_for_fade(player, shared, generation);
                }
                player.clear();
                {
                    let shared = shared.lock().unwrap();
                    player.set_volume(shared.output_volume());
                }
                if let Some(position) = start_at {
                    // Resuming: open with random access and jump straight to the saved spot.
                    let result = seek_reopen(player, &buffer, &format, effects, position, false);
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
                let decoder = format.decoder(&buffer, false);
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
                let (buffer, format, was_paused) = {
                    let shared = shared.lock().unwrap();
                    if shared.generation != generation {
                        continue;
                    }
                    match (&shared.buffer, shared.state) {
                        (
                            Some(buffer),
                            PlaybackState::Playing | PlaybackState::Paused | PlaybackState::Ended,
                        ) => (
                            buffer.clone(),
                            shared.format.clone(),
                            shared.state == PlaybackState::Paused,
                        ),
                        _ => continue,
                    }
                };
                if let Err(error) =
                    seek_reopen(player, &buffer, &format, effects, position, was_paused)
                {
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

/// Moves playback to another device, keeping the song and its position.
fn switch_output(
    sink: &mut MixerDeviceSink,
    shared: &Mutex<Shared>,
    effects: &Arc<Effects>,
    id: Option<String>,
    opened: u64,
    sender: &Sender<Command>,
) {
    let sender = sender.clone();
    let lost = move || {
        let _ = sender.send(Command::OutputLost { opened });
    };
    let mut new_sink = match output::open(id.as_deref(), lost) {
        Ok(sink) => sink,
        Err(error) => {
            log::warn!("audio device: {error}");
            return;
        }
    };
    new_sink.log_on_drop(false);
    // The old device goes on playing until the whole file is here to be opened again.
    let (generation, buffer, format) = {
        let shared = shared.lock().unwrap();
        (
            shared.generation,
            shared.buffer.clone(),
            shared.format.clone(),
        )
    };
    let ready = buffer.filter(|b| b.wait_complete().is_ok());
    let player = Arc::new(Player::connect_new(new_sink.mixer()));
    let mut state = shared.lock().unwrap();
    player.set_volume(state.output_volume());
    let paused = state.state == PlaybackState::Paused;
    let playing = state.state == PlaybackState::Playing && !state.player.empty();
    let old = std::mem::replace(&mut state.player, player.clone());
    old.stop();
    if (paused || playing)
        && state.generation == generation
        && let Some(buffer) = ready
    {
        if paused {
            player.pause();
        }
        let position = effects.position();
        if let Err(error) = seek_reopen(&player, &buffer, &format, effects, position, paused) {
            state.state = PlaybackState::Idle;
            state.error = Some(format!("No se pudo cambiar la salida de audio: {error}"));
        }
    }
    drop(state);
    *sink = new_sink;
}

/// Reopens the fully downloaded file with random access and jumps to `position`.
fn seek_reopen(
    player: &Player,
    buffer: &StreamBuffer,
    format: &Format,
    effects: &Arc<Effects>,
    position: Duration,
    paused: bool,
) -> Result<(), String> {
    buffer.wait_complete().map_err(|e| e.to_string())?;
    let decoder = format.decoder(buffer, true)?;
    player.clear();
    player.append(Fx::new(decoder, effects.clone(), Duration::ZERO));
    player.try_seek(position).map_err(|e| e.to_string())?;
    if !paused {
        player.play();
    }
    Ok(())
}
