//! What the user chose not to see: blocked artists, "No me gusta" songs, explicit songs, music
//! videos and Shorts, plus the language and country of the content (port of the Kotlin
//! `applyContentFilters`, `applyContentLocale` and `ContentBlockStore`).

use crate::{App, AppWindow, show_toast};
use store::{DislikedSong, Flag, Preferences};
use ytmusic::{Item, ItemKind, Locale, Song};

/// "Idioma del contenido" choices: code and label ("" = same as Windows).
pub const LANGUAGES: [(&str, &str); 10] = [
    ("", "Igual que Windows"),
    ("es", "Español"),
    ("es-419", "Español (Latinoamérica)"),
    ("en", "English"),
    ("pt-BR", "Português (Brasil)"),
    ("fr", "Français"),
    ("de", "Deutsch"),
    ("it", "Italiano"),
    ("ja", "日本語"),
    ("ko", "한국어"),
];

/// "País del contenido" choices.
pub const COUNTRIES: [(&str, &str); 14] = [
    ("", "Igual que Windows"),
    ("MX", "México"),
    ("CO", "Colombia"),
    ("AR", "Argentina"),
    ("CL", "Chile"),
    ("PE", "Perú"),
    ("VE", "Venezuela"),
    ("EC", "Ecuador"),
    ("ES", "España"),
    ("US", "Estados Unidos"),
    ("BR", "Brasil"),
    ("PR", "Puerto Rico"),
    ("DO", "República Dominicana"),
    ("GB", "Reino Unido"),
];

/// The locale YouTube Music answers in: the chosen language/country, or Windows' own.
pub fn content_locale(prefs: &Preferences) -> Locale {
    let system = Locale::from_tag(&sys_locale::get_locale().unwrap_or_else(|| "es-US".into()));
    let (language, country) = prefs.content_locale();
    Locale {
        hl: if language.is_empty() {
            system.hl
        } else {
            language
        },
        gl: if country.is_empty() {
            system.gl
        } else {
            country
        },
    }
}

/// A YouTube Shorts list (their ids start with "SS").
fn is_shorts(item: &Item) -> bool {
    item.kind == ItemKind::Playlist && item.id.trim_start_matches("VL").starts_with("SS")
}

/// True if the song can be shown and played. `keep_videos`: searches still show videos.
pub fn allowed(app: &App, song: &Song, keep_videos: bool) -> bool {
    if song.explicit && app.prefs.flag(Flag::HideExplicit) {
        return false;
    }
    if song.video && !keep_videos && app.prefs.flag(Flag::HideVideoSongs) {
        return false;
    }
    let Some(blocks) = app.blocks.as_ref() else {
        return true;
    };
    if blocks.is_song_disliked(&song.video_id) {
        return false;
    }
    !song.artists.iter().enumerate().any(|(i, name)| {
        let id = if i == 0 {
            song.artist_id.as_deref()
        } else {
            None
        };
        blocks.is_artist_blocked(id, name)
    })
}

pub fn filter_songs(app: &App, songs: Vec<Song>, keep_videos: bool) -> Vec<Song> {
    songs
        .into_iter()
        .filter(|s| allowed(app, s, keep_videos))
        .collect()
}

/// Cards on Inicio and Explorar: hides blocked artists and filtered songs.
pub fn filter_items(app: &App, items: &[Item]) -> Vec<Item> {
    items
        .iter()
        .filter(|item| match (&item.song, item.kind) {
            (Some(song), _) => allowed(app, song, false),
            (None, ItemKind::Artist) => !app
                .blocks
                .as_ref()
                .is_some_and(|b| b.is_artist_blocked(Some(&item.id), &item.title)),
            _ => !(app.prefs.flag(Flag::HideShorts) && is_shorts(item)),
        })
        .cloned()
        .collect()
}

/// "No me gusta": never recommended again, out of the queue, and skipped if it is playing.
pub fn dislike(app: &mut App, ui: &AppWindow, song: &Song) {
    let Some(blocks) = app.blocks.as_mut() else {
        return;
    };
    let record = DislikedSong {
        id: song.video_id.clone(),
        title: song.title.clone(),
        artist: song.artists_text(),
    };
    if let Err(e) = blocks.dislike(record) {
        show_toast(ui, format!("No se pudo guardar: {e}"));
        return;
    }
    show_toast(ui, format!("No te mostraremos más «{}».", song.title));
    let playing = app
        .queue
        .current()
        .is_some_and(|s| s.video_id == song.video_id);
    let mut i = app.queue.songs().len();
    while i > 0 {
        i -= 1;
        if app.queue.songs()[i].video_id == song.video_id {
            app.queue.remove(i);
        }
    }
    if playing {
        crate::play_next(app, ui);
    }
    crate::show_queue(app, ui);
    show_settings(app, ui);
}

pub fn block_artist(app: &mut App, ui: &AppWindow, id: Option<String>, name: String) {
    let Some(blocks) = app.blocks.as_mut() else {
        return;
    };
    match blocks.block_artist(id, name.clone()) {
        Ok(true) => show_toast(
            ui,
            format!("{name} bloqueado: no aparecerá en Inicio, búsquedas ni radios."),
        ),
        Ok(false) => show_toast(ui, format!("{name} ya estaba bloqueado.")),
        Err(e) => show_toast(ui, format!("No se pudo guardar: {e}")),
    }
    show_settings(app, ui);
}

pub fn unblock_artist(app: &mut App, ui: &AppWindow, index: usize) {
    if let Some(Ok(Some(artist))) = app.blocks.as_mut().map(|b| b.unblock_artist(index)) {
        show_toast(ui, format!("{} desbloqueado.", artist.name));
    }
    show_settings(app, ui);
}

pub fn undislike(app: &mut App, ui: &AppWindow, index: usize) {
    if let Some(Ok(Some(song))) = app.blocks.as_mut().map(|b| b.undislike(index)) {
        show_toast(
            ui,
            format!("«{}» vuelve a las recomendaciones.", song.title),
        );
    }
    show_settings(app, ui);
}

/// The lists in Ajustes → Contenido.
pub fn show_settings(app: &App, ui: &AppWindow) {
    let (artists, songs): (Vec<slint::SharedString>, Vec<slint::SharedString>) = app
        .blocks
        .as_ref()
        .map(|b| {
            (
                b.artists().iter().map(|a| a.name.as_str().into()).collect(),
                b.songs()
                    .iter()
                    .map(|s| {
                        if s.artist.is_empty() {
                            s.title.as_str().into()
                        } else {
                            format!("{} · {}", s.title, s.artist).into()
                        }
                    })
                    .collect(),
            )
        })
        .unwrap_or_default();
    ui.set_blocked_artists(slint::ModelRc::new(slint::VecModel::from(artists)));
    ui.set_disliked_songs(slint::ModelRc::new(slint::VecModel::from(songs)));
    ui.set_hide_explicit(app.prefs.flag(Flag::HideExplicit));
    ui.set_hide_videos(app.prefs.flag(Flag::HideVideoSongs));
    ui.set_hide_shorts(app.prefs.flag(Flag::HideShorts));
    let (language, country) = app.prefs.content_locale();
    let index = |list: &[(&str, &str)], code: &str| {
        list.iter().position(|(c, _)| *c == code).unwrap_or(0) as i32
    };
    ui.set_content_language(index(&LANGUAGES, &language));
    ui.set_content_country(index(&COUNTRIES, &country));
}

/// Filters or locale changed: saves them and loads Inicio, Explorar and the search again.
pub fn options_changed(app: &mut App, ui: &AppWindow) {
    let before = (
        app.prefs.flag(Flag::HideExplicit),
        app.prefs.flag(Flag::HideVideoSongs),
        app.prefs.flag(Flag::HideShorts),
        app.prefs.content_locale(),
    );
    app.prefs
        .set_flag(Flag::HideExplicit, ui.get_hide_explicit());
    app.prefs
        .set_flag(Flag::HideVideoSongs, ui.get_hide_videos());
    app.prefs.set_flag(Flag::HideShorts, ui.get_hide_shorts());
    let pick =
        |list: &[(&'static str, &str)], i: i32| list.get(i.max(0) as usize).map_or("", |c| c.0);
    app.prefs.set_content_locale(
        pick(&LANGUAGES, ui.get_content_language()),
        pick(&COUNTRIES, ui.get_content_country()),
    );
    let after = (
        app.prefs.flag(Flag::HideExplicit),
        app.prefs.flag(Flag::HideVideoSongs),
        app.prefs.flag(Flag::HideShorts),
        app.prefs.content_locale(),
    );
    app.prefs_dirty = true;
    if before == after {
        return;
    }
    if before.3 != after.3 {
        app.yt.set_locale(content_locale(&app.prefs));
    }
    crate::reload_content(app, ui);
}
