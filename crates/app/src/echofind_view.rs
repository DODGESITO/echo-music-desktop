//! Echo Find window (Kotlin `EchoFindModal` and `startEchoFind`): listens to the microphone for
//! 10 seconds, asks Shazam, keeps a history and plays the song from YouTube Music.

use crate::{App, AppWindow, SongRow, art, later, play_songs, show_toast};
use slint::{ModelRc, SharedString, VecModel};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use store::{RecognitionHistory, RecognizedSong};
use ytmusic::Song;

const MONTHS: [&str; 12] = [
    "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic",
];

#[derive(Default)]
pub struct State {
    history: Option<RecognitionHistory>,
    found: Option<RecognizedSong>,
    /// Stops the recording in progress.
    cancel: Option<Arc<AtomicBool>>,
}

fn history(app: &mut App) -> &mut RecognitionHistory {
    let dir = app.dir.clone();
    app.echofind
        .history
        .get_or_insert_with(|| RecognitionHistory::load(&dir))
}

fn when(millis: i64) -> String {
    let local = millis / 60_000 + crate::scrobble::local_offset_minutes();
    let (_, m, d) = crate::scrobble::civil_from_days(local.div_euclid(1440));
    let minute = local.rem_euclid(1440);
    format!(
        "{d} {}, {:02}:{:02}",
        MONTHS[(m as usize).clamp(1, 12) - 1],
        minute / 60,
        minute % 60
    )
}

fn show_history(app: &mut App, ui: &AppWindow) {
    let rows: Vec<SongRow> = history(app)
        .list()
        .iter()
        .map(|s| SongRow {
            video_id: SharedString::new(),
            title: s.title.as_str().into(),
            subtitle: format!("{} • {}", s.artist, when(s.recognized_at)).into(),
            duration: SharedString::new(),
            art_url: s
                .cover_url
                .as_deref()
                .map(|u| art::url(u, art::ROW_PX))
                .unwrap_or_default()
                .into(),
            explicit: false,
            unavailable: false,
            has_artist: false,
        })
        .collect();
    ui.set_ef_history(ModelRc::new(VecModel::from(rows)));
}

pub fn open(app: &mut App, ui: &AppWindow) {
    if ui.get_ef_open() {
        return;
    }
    ui.set_ef_state(0);
    ui.set_ef_open(true);
    show_history(app, ui);
}

pub fn close(app: &mut App, ui: &AppWindow) {
    if let Some(cancel) = app.echofind.cancel.take() {
        cancel.store(true, Ordering::SeqCst);
    }
    ui.set_ef_open(false);
}

pub fn start(app: &mut App, ui: &AppWindow) {
    if let Some(cancel) = app.echofind.cancel.take() {
        cancel.store(true, Ordering::SeqCst);
    }
    let cancel = Arc::new(AtomicBool::new(false));
    app.echofind.cancel = Some(cancel.clone());
    ui.set_ef_state(1);
    ui.set_ef_progress(0.0);
    let keep_history = !app.prefs.pause_history();
    std::thread::spawn(move || {
        let mine = cancel.clone();
        let progress = move |p: f32| {
            let mine = mine.clone();
            later(move |app, ui| {
                if is_current(app, &mine) {
                    ui.set_ef_progress(p);
                }
            });
        };
        let outcome = echofind::record::record(echofind::RECORD_SECS, &cancel, progress)
            .and_then(|pcm| {
                if echofind::rms(&pcm) < 30.0 {
                    return Err("No se escuchó sonido. Revisa que el micrófono esté conectado y que Windows permita usarlo a las apps de escritorio (Configuración → Privacidad y seguridad → Micrófono).".into());
                }
                let mine = cancel.clone();
                later(move |app, ui| {
                    if is_current(app, &mine) {
                        ui.set_ef_state(2);
                    }
                });
                let signature = echofind::signature::from_samples(&pcm);
                let ms = pcm.len() as u64 * 1000 / u64::from(echofind::SAMPLE_RATE);
                echofind::shazam::recognize(&signature, ms)
                    .map_err(|e| format!("No se pudo identificar: {e}"))
            });
        later(move |app, ui| {
            if !is_current(app, &cancel) {
                return;
            }
            app.echofind.cancel = None;
            match outcome {
                Ok(Some(found)) => {
                    let song = RecognizedSong {
                        title: found.title,
                        artist: found.artist,
                        album: found.album,
                        cover_url: found.cover,
                        youtube_video_id: found.youtube_id,
                        recognized_at: store::now_millis(),
                    };
                    ui.set_ef_found_title(song.title.as_str().into());
                    ui.set_ef_found_artist(song.artist.as_str().into());
                    ui.set_ef_found_album(song.album.clone().unwrap_or_default().into());
                    ui.set_ef_found_art(song.cover_url.clone().unwrap_or_default().into());
                    if keep_history && let Err(e) = history(app).add(song.clone()) {
                        log::warn!("recognition history: {e}");
                    }
                    app.echofind.found = Some(song);
                    ui.set_ef_state(3);
                    show_history(app, ui);
                }
                Ok(None) => ui.set_ef_state(4),
                Err(message) => {
                    ui.set_ef_message(message.into());
                    ui.set_ef_state(5);
                }
            }
        });
    });
}

fn is_current(app: &App, mine: &Arc<AtomicBool>) -> bool {
    app.echofind
        .cancel
        .as_ref()
        .is_some_and(|c| Arc::ptr_eq(c, mine))
}

pub fn play_found(app: &mut App, ui: &AppWindow) {
    if let Some(song) = app.echofind.found.clone() {
        play(app, ui, song);
    }
}

pub fn search_found(app: &mut App, ui: &AppWindow) {
    if let Some(song) = app.echofind.found.clone() {
        search_song(app, ui, song);
    }
}

pub fn search_history(app: &mut App, ui: &AppWindow, index: usize) {
    if let Some(song) = history(app).list().get(index).cloned() {
        search_song(app, ui, song);
    }
}

/// Closes Echo Find and searches YouTube Music for the song.
fn search_song(app: &mut App, ui: &AppWindow, song: RecognizedSong) {
    close(app, ui);
    let query = format!("{} {}", song.title, song.artist);
    ui.set_query(query.as_str().into());
    crate::search(app, ui, query);
}

pub fn play_history(app: &mut App, ui: &AppWindow, index: usize) {
    if let Some(song) = history(app).list().get(index).cloned() {
        play(app, ui, song);
    }
}

pub fn remove_history(app: &mut App, ui: &AppWindow, index: usize) {
    if let Err(e) = history(app).remove(index) {
        log::warn!("recognition history: {e}");
    }
    show_history(app, ui);
}

/// By its YouTube id when Shazam knows it, otherwise the best search match.
fn play(app: &mut App, ui: &AppWindow, song: RecognizedSong) {
    close(app, ui);
    if let Some(id) = song.youtube_video_id.clone().filter(|i| !i.is_empty()) {
        let item = Song {
            video_id: id,
            title: song.title.clone(),
            artists: vec![song.artist.clone()],
            thumbnail: song.cover_url.clone(),
            ..Default::default()
        };
        play_songs(app, ui, vec![item], 0, true);
        return;
    }
    let yt = app.yt.clone();
    std::thread::spawn(move || {
        let found = yt
            .search_songs(&format!("{} {}", song.title, song.artist))
            .ok()
            .and_then(|list| list.into_iter().find(|s| !s.unavailable));
        later(move |app, ui| match found {
            Some(item) => play_songs(app, ui, vec![item], 0, true),
            None => show_toast(
                ui,
                format!("No se encontró \"{}\" en YouTube Music", song.title),
            ),
        });
    });
}

/// Songs in the Echo Find history (Ajustes → Privacidad).
pub fn history_len(app: &mut App) -> usize {
    history(app).list().len()
}

/// "Historial de Echo Find" → Borrar.
pub fn clear_history(app: &mut App) -> std::io::Result<()> {
    history(app).clear()
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates_read_like_the_kotlin_app() {
        // 2026-12-17 15:04 UTC.
        let text = super::when(1_797_519_840_000);
        assert!(text.contains("dic,"), "{text}");
    }
}
