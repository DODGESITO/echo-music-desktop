//! Expanded player: the big cover with its Canvas, or the music video in video mode (port of
//! the Kotlin ExpandedPlayerModal, MusicVideoView and CanvasVideoView). Frames are decoded by
//! Windows on a thread and drawn only while the view is open.

use crate::{App, AppWindow, art, later};
use audio::{PlaybackState, Status};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use video::decoder::Frame;
use video::music_video::{self, NoVideo};
use video::player::{Clock, Player, SharedClock, Timing};

pub struct State {
    open: bool,
    video_mode: bool,
    clock: SharedClock,
    video: Option<Player>,
    canvas: Option<Player>,
    /// Song the video and Canvas belong to.
    song_id: String,
    /// Results of older songs are ignored.
    generation: u64,
    video_loading: bool,
}

impl Default for State {
    fn default() -> Self {
        State {
            open: false,
            video_mode: false,
            clock: Arc::new(Mutex::new(Clock::default())),
            video: None,
            canvas: None,
            song_id: String::new(),
            generation: 0,
            video_loading: false,
        }
    }
}

pub fn show(app: &mut App, ui: &AppWindow) {
    app.np.open = true;
    ui.set_np_open(true);
    refresh(app, ui);
}

pub fn close(app: &mut App, ui: &AppWindow) {
    app.np.open = false;
    ui.set_np_open(false);
    forget(app, ui);
}

/// Stops the players and drops the frames (nothing is decoded while the view is closed).
fn forget(app: &mut App, ui: &AppWindow) {
    let np = &mut app.np;
    np.generation += 1;
    np.video = None;
    np.canvas = None;
    np.song_id.clear();
    np.video_loading = false;
    ui.set_np_has_frame(false);
    ui.set_np_has_canvas(false);
    ui.set_np_frame(Image::default());
    ui.set_np_canvas(Image::default());
    ui.set_np_video_loading(false);
    ui.set_np_video_status("".into());
}

pub fn toggle_video(app: &mut App, ui: &AppWindow) {
    app.np.video_mode = !app.np.video_mode;
    ui.set_np_video_mode(app.np.video_mode);
    if !app.np.video_mode {
        app.np.generation += 1;
        app.np.video = None;
        app.np.video_loading = false;
        ui.set_np_has_frame(false);
        ui.set_np_frame(Image::default());
        ui.set_np_video_loading(false);
        ui.set_np_video_status("".into());
        // The Canvas comes back.
        app.np.song_id.clear();
    }
    refresh(app, ui);
}

pub fn song_changed(app: &mut App, ui: &AppWindow) {
    if app.np.open {
        refresh(app, ui);
    }
}

fn refresh(app: &mut App, ui: &AppWindow) {
    let Some(song) = app.queue.current().cloned() else {
        return;
    };
    ui.set_np_art(
        song.thumbnail
            .as_deref()
            .map(|u| art::url(u, 544))
            .unwrap_or_default()
            .into(),
    );
    if song.video_id != app.np.song_id {
        forget(app, ui);
        app.np.song_id = song.video_id.clone();
        if !app.np.video_mode && app.prefs.flag(store::Flag::ShowCanvas) {
            crate::canvas::start(app, &song);
        }
    }
    if app.np.video_mode && app.np.video.is_none() && !app.np.video_loading {
        start_video(app, ui, song);
    }
}

/// Sends frames to the UI one at a time: if the UI is still busy with the last one, a new frame
/// is dropped instead of piling up.
pub(crate) fn frame_sink(
    generation: u64,
    set: fn(&AppWindow, Image),
) -> impl FnMut(Frame) + Send + 'static {
    let busy = Arc::new(AtomicBool::new(false));
    move |frame| {
        if busy.swap(true, Ordering::AcqRel) {
            return;
        }
        let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
            &frame.rgba,
            frame.width,
            frame.height,
        );
        let busy = busy.clone();
        later(move |app, ui| {
            busy.store(false, Ordering::Release);
            if app.np.generation == generation && app.np.open {
                set(ui, Image::from_rgba8(buffer));
            }
        });
    }
}

pub(crate) fn generation(app: &App) -> u64 {
    app.np.generation
}

pub(crate) fn set_canvas_player(app: &mut App, player: Player) {
    app.np.canvas = Some(player);
}

fn start_video(app: &mut App, ui: &AppWindow, song: ytmusic::Song) {
    let generation = app.np.generation;
    app.np.video_loading = true;
    ui.set_np_video_loading(true);
    ui.set_np_video_status("Buscando el video…".into());
    let (yt, agent) = (app.yt.clone(), app.agent.clone());
    std::thread::spawn(move || {
        let shown = AtomicU32::new(0);
        let result = music_video::prepare(&yt, &agent, &song, |p| {
            let percent = (p * 100.0) as u32;
            if percent >= shown.load(Ordering::Relaxed) + 5 {
                shown.store(percent, Ordering::Relaxed);
                later(move |app, ui| {
                    if app.np.generation == generation {
                        ui.set_np_video_status(format!("Cargando video {percent} %").into());
                    }
                });
            }
        });
        later(move |app, ui| {
            if app.np.generation != generation || !app.np.video_mode {
                return;
            }
            app.np.video_loading = false;
            ui.set_np_video_loading(false);
            match result {
                Ok(path) => {
                    ui.set_np_video_status("".into());
                    let on_frame = frame_sink(generation, |ui, image| {
                        ui.set_np_frame(image);
                        ui.set_np_has_frame(true);
                    });
                    app.np.video = Some(Player::start(
                        path,
                        Timing::Follow(app.np.clock.clone()),
                        on_frame,
                        move |_| {
                            later(move |app, ui| {
                                if app.np.generation == generation {
                                    ui.set_np_has_frame(false);
                                    ui.set_np_video_status(
                                        "No se pudo reproducir el video.".into(),
                                    );
                                }
                            });
                        },
                    ));
                }
                Err(NoVideo::NotFound) => {
                    ui.set_np_video_status("Esta canción no tiene video oficial.".into());
                }
                Err(NoVideo::Failed(e)) => {
                    log::warn!("video: {e}");
                    ui.set_np_video_status("YouTube no dejó descargar el video.".into());
                }
            }
        });
    });
}

/// Every status poll: where the song is, for the video.
pub fn tick(app: &mut App, status: &Status) {
    if app.np.video.is_none() {
        return;
    }
    let rate = app.prefs.playback_speed();
    *app.np.clock.lock().unwrap() = Clock {
        position: status.position,
        playing: status.state == PlaybackState::Playing,
        rate,
        sampled: Instant::now(),
    };
}
