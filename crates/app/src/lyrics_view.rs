//! Lyrics drawer: fetches the playing song's lyrics when the drawer is open and follows the
//! playback position. Port of the Kotlin lyrics panel.

use crate::{App, AppWindow, LyricRow, later, show_toast};
use lyrics::translate::{self, Service};
use lyrics::{Lyrics, Provider, Request, romanize};
use slint::{ModelRc, SharedString, VecModel};
use std::rc::Rc;
use std::thread;
use std::time::Duration;
use ytmusic::Song;

#[derive(Default)]
pub struct LyricsState {
    pub open: bool,
    /// Song the shown lyrics (or the search in progress) belong to.
    song_id: String,
    lyrics: Option<Lyrics>,
    current: i32,
    /// Bumped on every new search, so late answers for another song are ignored.
    token: u64,
    /// Latin-letter line per lyrics line (empty until computed).
    romanized: Vec<Option<String>>,
    translated: Vec<Option<String>>,
    translate_on: bool,
    translating: bool,
    /// The dynamic island shows the lyrics (they are loaded even with the drawer closed).
    pub island: bool,
    /// Music Flow shows the line being sung ("Mostrar letra en Flow").
    flow: bool,
    searching: bool,
    /// Lyrics moved by the user, per song.
    offsets: store::LyricsOffsets,
}

/// What the island shows of the lyrics at some moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IslandLyrics {
    pub prev: String,
    pub line: String,
    pub next: String,
    pub index: i32,
    /// No lyrics (the line is a status text, shown dimmed).
    pub dim: bool,
}

pub fn init(app: &mut App, ui: &AppWindow) {
    let names: Vec<SharedString> = Provider::ALL.iter().map(|p| p.name().into()).collect();
    ui.set_lyric_providers(ModelRc::new(VecModel::from(names)));
    let services: Vec<SharedString> = Service::ALL.iter().map(|s| s.name().into()).collect();
    ui.set_tr_services(ModelRc::new(VecModel::from(services)));
    app.lyrics.offsets = store::LyricsOffsets::load(&app.dir).unwrap_or_else(|e| {
        log::warn!("lyrics offsets: {e}");
        store::LyricsOffsets::default()
    });
    show_settings(app, ui);
}

fn show_settings(app: &App, ui: &AppWindow) {
    let t = app.prefs.translation();
    ui.set_lyrics_romanize(app.prefs.lyrics_romanize());
    ui.set_lyrics_auto_translate(app.prefs.lyrics_auto_translate());
    let service = Service::from_id(&t.provider);
    ui.set_tr_service(Service::ALL.iter().position(|s| *s == service).unwrap_or(0) as i32);
    ui.set_tr_language(t.language.into());
    ui.set_tr_model(t.model.into());
    ui.set_tr_has_key(!t.api_key.is_empty());
    ui.set_lyric_romanize_on(app.prefs.lyrics_romanize());
}

/// The two switches in Ajustes changed.
pub fn options_changed(app: &mut App, ui: &AppWindow) {
    let romanize_on = ui.get_lyrics_romanize();
    app.prefs.set_lyrics_romanize(romanize_on);
    app.prefs
        .set_lyrics_auto_translate(ui.get_lyrics_auto_translate());
    app.prefs_dirty = true;
    set_romanize(app, ui, romanize_on);
}

pub fn save_translation(
    app: &mut App,
    ui: &AppWindow,
    service: i32,
    language: &str,
    model: &str,
    key: &str,
) {
    let mut t = app.prefs.translation();
    t.provider = Service::ALL
        .get(service as usize)
        .copied()
        .unwrap_or(Service::OpenRouter)
        .id()
        .into();
    t.language = if language.trim().is_empty() {
        "es".into()
    } else {
        language.trim().into()
    };
    t.model = model.trim().into();
    if !key.trim().is_empty() {
        t.api_key = key.trim().into();
    }
    store_translation(app, ui, &t, "Guardado.");
}

pub fn clear_translation_key(app: &mut App, ui: &AppWindow) {
    let mut t = app.prefs.translation();
    t.api_key.clear();
    store_translation(app, ui, &t, "Clave borrada.");
}

fn store_translation(app: &mut App, ui: &AppWindow, t: &store::TranslationSettings, done: &str) {
    match app
        .prefs
        .set_translation(t)
        .map_err(|e| e.to_string())
        .and_then(|_| app.prefs.save().map_err(|e| e.to_string()))
    {
        Ok(()) => ui.set_tr_status(done.into()),
        Err(e) => {
            log::warn!("translation settings: {e}");
            ui.set_tr_status("No se pudo guardar.".into());
        }
    }
    // Translations made with the old settings no longer apply.
    app.lyrics.translated.clear();
    app.lyrics.translate_on = false;
    show_settings(app, ui);
    refresh_rows(app, ui);
}

fn request(song: &Song) -> Request {
    Request {
        video_id: song.video_id.clone(),
        title: song.title.clone(),
        artist: song.artists.join(", "),
        album: song.album.clone(),
        duration_secs: song.duration.map_or(0, |d| d.as_secs() as u32),
    }
}

pub fn shown(app: &mut App, ui: &AppWindow, open: bool) {
    app.lyrics.open = open;
    if open {
        load(app, ui);
    }
}

/// The island's lyrics mode was turned on or off.
pub fn island_shown(app: &mut App, ui: &AppWindow, on: bool) {
    app.lyrics.island = on;
    if on {
        load(app, ui);
    }
}

/// Music Flow is shown (with its lyric line on) or hidden: loads the lyrics if needed and
/// puts the line sung at `position` under the song (Kotlin's `currentLyricLine`).
pub fn flow_tick(app: &mut App, ui: &AppWindow, on: bool, position: Duration) {
    if on != app.lyrics.flow {
        app.lyrics.flow = on;
        if on {
            load(app, ui);
        }
    }
    let line = if on {
        let current_song = app.queue.current().map(|s| s.video_id.as_str());
        app.lyrics
            .lyrics
            .as_ref()
            .filter(|l| l.synced && current_song == Some(app.lyrics.song_id.as_str()))
            .and_then(|l| {
                let index = l.line_at(app.lyrics.song_time(position) + 250)?;
                Some(l.lines.get(index)?.text.trim().to_string())
            })
            .unwrap_or_default()
    } else {
        String::new()
    };
    if ui.get_flow_lyric() != line.as_str() {
        ui.set_flow_lyric(line.into());
    }
}

/// The previous, current and next lines at `position` (like the Kotlin island).
pub fn island_lines(app: &App, position: Duration) -> IslandLyrics {
    let current_song = app.queue.current().map(|s| s.video_id.as_str());
    let lyrics = app
        .lyrics
        .lyrics
        .as_ref()
        .filter(|_| current_song == Some(app.lyrics.song_id.as_str()))
        .filter(|l| !l.lines.is_empty());
    let Some(lyrics) = lyrics else {
        let loading = app.lyrics.searching || current_song != Some(app.lyrics.song_id.as_str());
        return IslandLyrics {
            line: if loading {
                "Cargando letra…"
            } else {
                "Letra no disponible"
            }
            .into(),
            index: -1,
            dim: true,
            ..Default::default()
        };
    };
    let index = if lyrics.synced {
        lyrics
            .line_at(app.lyrics.song_time(position) + 250)
            .unwrap_or(0)
    } else {
        0
    };
    let text = |i: Option<usize>| -> String {
        i.and_then(|i| lyrics.lines.get(i))
            .map(|l| l.text.trim().to_string())
            .unwrap_or_default()
    };
    let line = text(Some(index));
    IslandLyrics {
        prev: text(index.checked_sub(1)),
        line: if line.is_empty() { "♪".into() } else { line },
        next: text(Some(index + 1)),
        index: index as i32,
        dim: false,
    }
}

/// Called when another song starts.
pub fn song_changed(app: &mut App, ui: &AppWindow) {
    if app.lyrics.open || app.lyrics.island || app.lyrics.flow {
        load(app, ui);
    }
}

fn load(app: &mut App, ui: &AppWindow) {
    let Some(song) = app.queue.current().cloned() else {
        clear(app, ui, "Nada sonando.");
        return;
    };
    if app.lyrics.song_id == song.video_id {
        return;
    }
    app.lyrics.song_id = song.video_id.clone();
    clear(app, ui, "");
    ui.set_lyric_loading(true);
    ui.set_lyric_label("Buscando...".into());
    app.lyrics.token += 1;
    app.lyrics.searching = true;
    let token = app.lyrics.token;
    let client = app.lyrics_client.clone();
    thread::spawn(move || {
        let found = client.fetch(&request(&song));
        later(move |app, ui| {
            if app.lyrics.token != token {
                return;
            }
            app.lyrics.searching = false;
            match found {
                Some(lyrics) => show(app, ui, lyrics),
                None => clear(app, ui, NOT_FOUND),
            }
        });
    });
}

/// Kotlin's text when no source has the lyrics.
const NOT_FOUND: &str = "Letras no disponibles para esta canción.\nPrueba otra fuente arriba.";

/// Kotlin's source label: "LRCLIB • palabra por palabra", "… • sincronizada", "… • sin sincronizar".
fn source_label(lyrics: &Lyrics) -> String {
    let kind = if lyrics.has_word_sync() {
        "palabra por palabra"
    } else if lyrics.synced {
        "sincronizada"
    } else {
        "sin sincronizar"
    };
    format!("{} • {kind}", lyrics.provider.name())
}

fn clear(app: &mut App, ui: &AppWindow, status: &str) {
    app.lyrics.lyrics = None;
    app.lyrics.current = -1;
    app.lyrics.romanized.clear();
    app.lyrics.translated.clear();
    app.lyrics.translating = false;
    ui.set_lyric_can_romanize(false);
    ui.set_lyric_can_translate(false);
    ui.set_lyric_translate_on(false);
    ui.set_lyric_lines(ModelRc::default());
    ui.set_lyric_current(-1);
    ui.set_lyric_synced(false);
    ui.set_lyric_provider("".into());
    ui.set_lyric_status(status.into());
    ui.set_lyric_loading(false);
    ui.set_lyric_switching(false);
    ui.set_lyric_translating(false);
    ui.set_lyric_error("".into());
    ui.set_lyric_label("Elegir fuente".into());
}

fn show(app: &mut App, ui: &AppWindow, lyrics: Lyrics) {
    ui.set_lyric_synced(lyrics.synced);
    ui.set_lyric_provider(lyrics.provider.name().into());
    ui.set_lyric_label(source_label(&lyrics).into());
    ui.set_lyric_status("".into());
    ui.set_lyric_loading(false);
    ui.set_lyric_switching(false);
    ui.set_lyric_translating(false);
    ui.set_lyric_error("".into());
    let texts = line_texts(&lyrics);
    app.lyrics.romanized.clear();
    app.lyrics.translated.clear();
    app.lyrics.translating = false;
    app.lyrics.translate_on = false;
    ui.set_lyric_can_romanize(romanize::needed(&texts));
    ui.set_lyric_can_translate(true);
    ui.set_lyric_translate_on(false);
    app.lyrics.current = -1;
    ui.set_lyric_current(-1);
    app.lyrics.lyrics = Some(lyrics);
    show_offset(app, ui);
    refresh_rows(app, ui);
    follow(app, ui, app.engine.status().position);
    if app.prefs.lyrics_romanize() {
        start_romanize(app, ui);
    }
    if app.prefs.lyrics_auto_translate() && can_translate(&app.prefs.translation()) {
        toggle_translate(app, ui);
    }
}

fn can_translate(t: &store::TranslationSettings) -> bool {
    !Service::from_id(&t.provider).needs_key() || !t.api_key.is_empty()
}

fn line_texts(lyrics: &Lyrics) -> Vec<String> {
    lyrics.lines.iter().map(|l| l.text.clone()).collect()
}

/// Rebuilds the drawer rows with the romanized and translated lines that are on.
fn refresh_rows(app: &App, ui: &AppWindow) {
    let Some(lyrics) = &app.lyrics.lyrics else {
        return;
    };
    let romanize_on = ui.get_lyric_romanize_on();
    let sub = |list: &[Option<String>], i: usize, on: bool| -> SharedString {
        if on {
            list.get(i).cloned().flatten().unwrap_or_default().into()
        } else {
            SharedString::default()
        }
    };
    let rows: Vec<LyricRow> = lyrics
        .lines
        .iter()
        .enumerate()
        .map(|(i, l)| LyricRow {
            text: l.text.as_str().into(),
            sub: sub(&app.lyrics.romanized, i, romanize_on),
            translation: sub(&app.lyrics.translated, i, app.lyrics.translate_on),
            time_ms: l.time_ms.clamp(-1, i32::MAX as i64) as i32,
            background: l.background,
            second_voice: l.agent.as_deref().is_some_and(|a| a == "v2"),
        })
        .collect();
    ui.set_lyric_lines(ModelRc::from(Rc::new(VecModel::from(rows))));
}

fn start_romanize(app: &mut App, ui: &AppWindow) {
    let Some(lyrics) = &app.lyrics.lyrics else {
        return;
    };
    let texts = line_texts(lyrics);
    if !app.lyrics.romanized.is_empty() || !romanize::needed(&texts) {
        return;
    }
    let token = app.lyrics.token;
    let _ = ui;
    thread::spawn(move || {
        let romanized = romanize::romanize(&texts);
        later(move |app, ui| {
            if app.lyrics.token == token {
                app.lyrics.romanized = romanized;
                refresh_rows(app, ui);
            }
        });
    });
}

fn set_romanize(app: &mut App, ui: &AppWindow, on: bool) {
    ui.set_lyric_romanize_on(on);
    if on {
        start_romanize(app, ui);
    }
    refresh_rows(app, ui);
}

/// "Aa" in the drawer: shows or hides the Latin-letter lines (and remembers it).
pub fn toggle_romanize(app: &mut App, ui: &AppWindow) {
    let on = !ui.get_lyric_romanize_on();
    app.prefs.set_lyrics_romanize(on);
    app.prefs_dirty = true;
    ui.set_lyrics_romanize(on);
    set_romanize(app, ui, on);
}

/// Translate button in the drawer.
pub fn toggle_translate(app: &mut App, ui: &AppWindow) {
    if app.lyrics.translate_on {
        app.lyrics.translate_on = false;
        ui.set_lyric_translate_on(false);
        refresh_rows(app, ui);
        return;
    }
    let settings = app.prefs.translation();
    if !can_translate(&settings) {
        show_toast(
            ui,
            "Agrega la clave del servicio en Ajustes → Letras, o elige Kilo (gratis).".into(),
        );
        return;
    }
    app.lyrics.translate_on = true;
    ui.set_lyric_translate_on(true);
    if !app.lyrics.translated.is_empty() {
        refresh_rows(app, ui);
        return;
    }
    let Some(lyrics) = &app.lyrics.lyrics else {
        return;
    };
    if app.lyrics.translating {
        return;
    }
    app.lyrics.translating = true;
    let texts = line_texts(lyrics);
    let token = app.lyrics.token;
    ui.set_lyric_translating(true);
    ui.set_lyric_error("".into());
    thread::spawn(move || {
        let service = Service::from_id(&settings.provider);
        let result = translate::translate(
            &texts,
            &translate::Settings {
                service,
                api_key: &settings.api_key,
                language: &settings.language,
                model: &settings.model,
                base_url: &settings.base_url,
            },
        );
        later(move |app, ui| {
            if app.lyrics.token != token {
                return;
            }
            app.lyrics.translating = false;
            ui.set_lyric_translating(false);
            match result {
                Ok(lines) => app.lyrics.translated = lines,
                Err(message) => {
                    app.lyrics.translate_on = false;
                    ui.set_lyric_translate_on(false);
                    ui.set_lyric_error(message.into());
                }
            }
            refresh_rows(app, ui);
        });
    });
}

/// Highlights the line sung at `position` (called from the status timer).
pub fn follow(app: &mut App, ui: &AppWindow, position: Duration) {
    if !app.lyrics.open {
        return;
    }
    let Some(lyrics) = &app.lyrics.lyrics else {
        return;
    };
    // A little early, so the line lights up as it is sung rather than after.
    let at = app.lyrics.song_time(position) + 150;
    let current = lyrics.line_at(at).map_or(-1, |i| i as i32);
    if current != app.lyrics.current {
        app.lyrics.current = current;
        ui.set_lyric_current(current);
    }
}

pub fn seek(app: &mut App, ms: i32) {
    if ms >= 0 && app.resume.is_none() {
        let at = i64::from(ms) - app.lyrics.offsets.get(&app.lyrics.song_id);
        app.engine.seek(Duration::from_millis(at.max(0) as u64));
    }
}

impl LyricsState {
    /// Where the lyrics are when the song is at `position`.
    fn song_time(&self, position: Duration) -> i64 {
        position.as_millis() as i64 + self.offsets.get(&self.song_id)
    }
}

/// "Atrasar" / "Adelantar 0,5 s" (`ms` = 0: back to normal). Remembered for the song.
pub fn move_lines(app: &mut App, ui: &AppWindow, ms: i32) {
    let state = &mut app.lyrics;
    let offset = match ms {
        0 => 0,
        ms => state.offsets.get(&state.song_id) + i64::from(ms),
    };
    if let Err(e) = state.offsets.set(&state.song_id, offset) {
        log::warn!("lyrics offsets: {e}");
        show_toast(ui, "No se pudo guardar el ajuste de la letra.".into());
    }
    show_offset(app, ui);
    follow(app, ui, app.engine.status().position);
}

fn show_offset(app: &App, ui: &AppWindow) {
    let ms = app.lyrics.offsets.get(&app.lyrics.song_id);
    let text = if ms == 0 {
        String::new()
    } else {
        format!("{:+.1} s", ms as f64 / 1000.0).replace('.', ",")
    };
    ui.set_lyric_offset(text.into());
}

/// The synced lines of a song (start in ms and text), looked up if needed. Blocks.
pub fn synced_lines(
    client: &std::sync::Arc<lyrics::LyricsClient>,
    song: &Song,
) -> Vec<(i64, String)> {
    client
        .fetch(&request(song))
        .filter(|l| l.synced)
        .map(|l| l.lines.into_iter().map(|l| (l.time_ms, l.text)).collect())
        .unwrap_or_default()
}

pub fn pick_provider(app: &mut App, ui: &AppWindow, index: i32) {
    let Some(provider) = Provider::ALL.get(index as usize).copied() else {
        return;
    };
    let Some(song) = app.queue.current().cloned() else {
        return;
    };
    ui.set_lyric_switching(true);
    ui.set_lyric_label(format!("Probando {}...", provider.name()).into());
    app.lyrics.token += 1;
    let token = app.lyrics.token;
    let client = app.lyrics_client.clone();
    thread::spawn(move || {
        let req = request(&song);
        let found = client.fetch_from(provider, &req);
        if let Some(l) = &found {
            client.remember(&req, l.clone());
        }
        later(move |app, ui| {
            if app.lyrics.token != token {
                return;
            }
            match found {
                Some(lyrics) => show(app, ui, lyrics),
                None => {
                    // The lines shown before stay; only the label goes back.
                    ui.set_lyric_switching(false);
                    let label = app
                        .lyrics
                        .lyrics
                        .as_ref()
                        .map_or("Elegir fuente".to_string(), source_label);
                    ui.set_lyric_label(label.into());
                    if app.lyrics.lyrics.is_none() {
                        ui.set_lyric_status(NOT_FOUND.into());
                    }
                    show_toast(
                        ui,
                        format!("{} no tiene la letra de esta canción.", provider.name()),
                    );
                }
            }
        });
    });
}
