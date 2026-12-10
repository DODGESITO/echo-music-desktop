// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod art;

use audio::{AudioEngine, PlaybackState, StreamRequest};
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel, Weak};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use ytmusic::{Locale, Song, YtMusic, http_agent};

slint::include_modules!();

/// Thumbnail size asked from YouTube's image server.
const THUMB_PX: u32 = 120;
const TOAST_TIME: Duration = Duration::from_secs(4);

/// Everything the UI callbacks and the worker threads share.
struct Core {
    yt: YtMusic,
    engine: AudioEngine,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    results: Vec<Song>,
    queue: Vec<Song>,
    index: Option<usize>,
    /// Bumped on each search so late answers of an older one are dropped.
    search_generation: u64,
    /// Engine token of the song whose end was already handled.
    ended_token: Option<u64>,
    /// Engine token whose error was already shown.
    error_token: Option<u64>,
}

fn main() {
    let locale = Locale::from_tag(&sys_locale::get_locale().unwrap_or_else(|| "es-US".into()));
    let agent = http_agent();
    let engine = match AudioEngine::new(agent.clone()) {
        Ok(engine) => engine,
        Err(error) => {
            eprintln!("Echo Music: {error}");
            std::process::exit(1);
        }
    };
    let core = Arc::new(Core {
        yt: YtMusic::new(agent, locale),
        engine,
        state: Mutex::new(State::default()),
    });

    let ui = AppWindow::new().expect("create window");
    core.engine.set_volume(ui.get_volume());
    // Warm up the guest session so the first search is quicker.
    {
        let core = core.clone();
        thread::spawn(move || {
            let _ = core.yt.visitor_data();
        });
    }
    wire_callbacks(&ui, &core);
    let _status_timer = start_status_timer(&ui, &core);
    // Test hook: ECHO_MUSIC_DEMO="query" searches and plays the first result on start.
    if let Ok(query) = std::env::var("ECHO_MUSIC_DEMO") {
        run_demo(&ui, &core, query);
    }
    ui.show().expect("show window");
    // Set after showing: before that, the window system picks its own first size.
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    slint::run_event_loop().expect("run event loop");
}

fn wire_callbacks(ui: &AppWindow, core: &Arc<Core>) {
    let (c, w) = (core.clone(), ui.as_weak());
    ui.on_search(move |query| search(&c, &w, query.trim().to_string()));

    let (c, w) = (core.clone(), ui.as_weak());
    ui.on_play_result(move |i| {
        let ui = w.unwrap();
        {
            let mut state = c.state.lock().unwrap();
            state.queue = state.results.clone();
        }
        let rows: Vec<SongRow> = ui.get_results().iter().collect();
        ui.set_queue(ModelRc::new(VecModel::from(rows)));
        start_track(&c, &w, i as usize);
    });

    let c = core.clone();
    ui.on_toggle_play(move || c.engine.toggle());

    let (c, w) = (core.clone(), ui.as_weak());
    ui.on_previous(move || {
        let status = c.engine.status();
        let index = c.state.lock().unwrap().index;
        match index {
            // Like most players: "previous" first restarts the current song.
            _ if status.position > Duration::from_secs(3) => c.engine.seek(Duration::ZERO),
            Some(i) if i > 0 => start_track(&c, &w, i - 1),
            _ => c.engine.seek(Duration::ZERO),
        }
    });

    let (c, w) = (core.clone(), ui.as_weak());
    ui.on_next(move || play_next(&c, &w));

    let c = core.clone();
    ui.on_seek(move |fraction| {
        if let Some(duration) = c.engine.status().duration {
            c.engine.seek(duration.mul_f32(fraction.clamp(0.0, 1.0)));
        }
    });

    let c = core.clone();
    ui.on_volume_changed(move |v| c.engine.set_volume(v));

    let c = core.clone();
    ui.on_format_time(move |fraction| {
        let duration = c.engine.status().duration.unwrap_or_default();
        format_time(duration.mul_f32(fraction.clamp(0.0, 1.0))).into()
    });
}

/// Searches `query` and plays the first result once the results arrive (see `ECHO_MUSIC_DEMO`).
fn run_demo(ui: &AppWindow, core: &Arc<Core>, query: String) {
    ui.set_query(query.as_str().into());
    ui.set_page(Page::Search);
    search(core, &ui.as_weak(), query);
    let weak = ui.as_weak();
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(250), move || {
        if let Some(ui) = weak.upgrade()
            && !ui.get_searching()
            && ui.get_results().row_count() > 0
            && ui.get_now_index() < 0
        {
            ui.invoke_play_result(0);
        }
    });
    // Leaked on purpose: lives for the whole run.
    std::mem::forget(timer);
}

fn search(core: &Arc<Core>, weak: &Weak<AppWindow>, query: String) {
    if query.is_empty() {
        return;
    }
    let generation = {
        let mut state = core.state.lock().unwrap();
        state.search_generation += 1;
        state.search_generation
    };
    let ui = weak.unwrap();
    ui.set_results_title(format!("Resultados para \u{201c}{query}\u{201d}").into());
    ui.set_results(ModelRc::new(VecModel::<SongRow>::default()));
    ui.set_search_message(SharedString::new());
    ui.set_searching(true);

    let (core, weak) = (core.clone(), weak.clone());
    thread::spawn(move || {
        let result = core.yt.search_songs(&query);
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            if core.state.lock().unwrap().search_generation != generation {
                return;
            }
            ui.set_searching(false);
            match result {
                Ok(songs) => {
                    if songs.is_empty() {
                        ui.set_search_message("No se encontraron canciones.".into());
                    }
                    let rows: Vec<SongRow> = songs.iter().map(song_row).collect();
                    ui.set_results(ModelRc::new(VecModel::from(rows)));
                    load_art(&core, &weak, &songs, generation);
                    core.state.lock().unwrap().results = songs;
                }
                Err(error) => {
                    log::warn!("search failed: {error}");
                    ui.set_search_message(
                        if error.is_temporary() {
                            "No hay conexión con YouTube Music. Revisa tu internet e intenta de nuevo."
                        } else {
                            "No se pudo buscar. Intenta de nuevo."
                        }
                        .into(),
                    );
                }
            }
        });
    });
}

fn load_art(core: &Arc<Core>, weak: &Weak<AppWindow>, songs: &[Song], generation: u64) {
    let items: Vec<(String, String)> = songs
        .iter()
        .filter_map(|s| Some((s.video_id.clone(), s.thumbnail_sized(THUMB_PX)?)))
        .collect();
    let weak = weak.clone();
    let core_check = core.clone();
    art::load_all(
        core.yt.agent().clone(),
        items,
        move |video_id, pixels| {
            let weak = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    apply_art(&ui, &video_id, slint::Image::from_rgba8(pixels));
                }
            });
        },
        move || core_check.state.lock().unwrap().search_generation == generation,
    );
}

/// Puts a downloaded cover on every row (results and queue) of that song.
fn apply_art(ui: &AppWindow, video_id: &str, image: slint::Image) {
    for model in [ui.get_results(), ui.get_queue()] {
        for i in 0..model.row_count() {
            if let Some(mut row) = model.row_data(i)
                && row.video_id == video_id
                && !row.has_art
            {
                row.art = image.clone();
                row.has_art = true;
                model.set_row_data(i, row);
            }
        }
    }
}

fn song_row(song: &Song) -> SongRow {
    let mut subtitle = song.artists_text();
    if let Some(album) = &song.album {
        subtitle = if subtitle.is_empty() {
            album.clone()
        } else {
            format!("{subtitle} • {album}")
        };
    }
    SongRow {
        video_id: song.video_id.as_str().into(),
        title: song.title.as_str().into(),
        subtitle: subtitle.into(),
        duration: song.duration.map(format_time).unwrap_or_default().into(),
        art: Default::default(),
        has_art: false,
        explicit: song.explicit,
    }
}

fn play_next(core: &Arc<Core>, weak: &Weak<AppWindow>) {
    let next = {
        let state = core.state.lock().unwrap();
        state
            .index
            .map(|i| i + 1)
            .filter(|&i| i < state.queue.len())
    };
    if let Some(i) = next {
        start_track(core, weak, i);
    }
}

/// Looks up the stream for queue item `index` on a worker thread and starts it.
fn start_track(core: &Arc<Core>, weak: &Weak<AppWindow>, index: usize) {
    let song = {
        let mut state = core.state.lock().unwrap();
        let Some(song) = state.queue.get(index).cloned() else {
            return;
        };
        state.index = Some(index);
        song
    };
    if let Some(ui) = weak.upgrade() {
        ui.set_now_index(index as i32);
        ui.set_progress(0.0);
        ui.set_position_text("0:00".into());
        ui.set_duration_text(song.duration.map(format_time).unwrap_or_default().into());
    }
    let token = core.engine.prepare(song.duration);
    let (core, weak) = (core.clone(), weak.clone());
    thread::spawn(move || {
        let result = core
            .yt
            .resolve_audio(&song.video_id, false, move |_, wait| {
                let weak = weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        show_toast(
                            &ui,
                            format!(
                                "YouTube está ocupado, reintentando en {} s…",
                                wait.as_secs()
                            ),
                        );
                    }
                });
            });
        match result {
            Ok(stream) => {
                log::info!("{}: stream from {}", song.video_id, stream.source);
                core.engine.load(
                    token,
                    StreamRequest {
                        url: stream.url,
                        headers: stream.headers,
                        content_length: stream.content_length,
                        duration: stream.duration.or(song.duration),
                    },
                );
            }
            Err(error) => {
                log::warn!("{}: {error}", song.video_id);
                let message = match &error {
                    ytmusic::Error::Unplayable(reason) => {
                        format!("No se puede reproducir esta canción: {reason}")
                    }
                    e if e.is_temporary() => {
                        "YouTube está ocupado. Intenta de nuevo en un momento.".to_string()
                    }
                    _ => "No se pudo cargar la canción.".to_string(),
                };
                core.engine.fail(token, message);
            }
        }
    });
}

/// Polls the audio engine a few times per second to update the player bar.
fn start_status_timer(ui: &AppWindow, core: &Arc<Core>) -> Timer {
    let timer = Timer::default();
    let (core, weak) = (core.clone(), ui.as_weak());
    timer.start(TimerMode::Repeated, Duration::from_millis(200), move || {
        let Some(ui) = weak.upgrade() else { return };
        let status = core.engine.status();
        ui.set_playing(status.state == PlaybackState::Playing);
        ui.set_loading(status.state == PlaybackState::Loading);
        let duration = status.duration.unwrap_or_default();
        let position = status.position.min(duration);
        ui.set_progress(if duration.is_zero() {
            0.0
        } else {
            position.as_secs_f32() / duration.as_secs_f32()
        });
        ui.set_position_text(format_time(position).into());
        if !duration.is_zero() {
            ui.set_duration_text(format_time(duration).into());
        }

        let token = core.engine.current_token();
        if let Some(error) = status.error {
            let new = {
                let mut state = core.state.lock().unwrap();
                let new = state.error_token != Some(token);
                state.error_token = Some(token);
                new
            };
            if new {
                show_toast(&ui, error);
            }
        }
        if status.state == PlaybackState::Ended {
            let new = {
                let mut state = core.state.lock().unwrap();
                let new = state.ended_token != Some(token);
                state.ended_token = Some(token);
                new
            };
            if new {
                play_next(&core, &weak);
            }
        }
    });
    timer
}

fn show_toast(ui: &AppWindow, text: String) {
    let text: SharedString = text.into();
    ui.set_toast(text.clone());
    let weak = ui.as_weak();
    Timer::single_shot(TOAST_TIME, move || {
        if let Some(ui) = weak.upgrade()
            && ui.get_toast() == text
        {
            ui.set_toast(SharedString::new());
        }
    });
}

fn format_time(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_times() {
        assert_eq!(format_time(Duration::from_secs(0)), "0:00");
        assert_eq!(format_time(Duration::from_secs(205)), "3:25");
        assert_eq!(format_time(Duration::from_secs(3723)), "1:02:03");
    }
}
