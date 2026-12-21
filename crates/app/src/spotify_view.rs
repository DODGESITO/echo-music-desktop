//! Library > Spotify (Kotlin `SpotifyLibraryContent` and `SpotifyImporter`): sign in through the
//! browser, see the account's playlists and "Tus me gusta", and bring any of them (or a public
//! link, without signing in) into this PC's library. Each song is looked up on YouTube Music.

use crate::{App, AppWindow, Target, View, load_detail, open_view, show_toast, song_to_saved};
use crate::{art, later, login};
use slint::{ModelRc, SharedString, VecModel};
use spotify::matching::{ENOUGH, GOOD, SURE, Wanted};
use spotify::{LIKED_ID, Spotify};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use store::Flag;
use ytmusic::{Song, YtMusic};

/// Searches on YouTube Music at the same time.
const PARALLEL: usize = 6;

#[derive(Default)]
pub struct State {
    client: Option<Arc<Spotify>>,
    name: String,
    avatar: Option<String>,
    login: Option<login::Login>,
    /// Rows after "Tus me gusta".
    playlists: Vec<spotify::Playlist>,
    liked: u32,
    loaded: bool,
    busy: bool,
    status: String,
}

/// Opens the saved sign-in, if any (no network).
/// The signed-in Spotify session, for the Canvas.
pub fn client(app: &App) -> Option<Arc<Spotify>> {
    app.spotify.client.clone()
}

pub fn init(app: &mut App) {
    if let Some(account) = store::load_spotify(&app.dir) {
        app.spotify.client = Some(Arc::new(Spotify::new(&account.sp_dc, &account.sp_key)));
        app.spotify.name = account.name.unwrap_or_else(|| "Spotify".into());
        app.spotify.avatar = account.avatar_url;
    }
}

fn local_id(spotify_id: &str) -> String {
    format!("spotify_{spotify_id}")
}

/// The account row of Ajustes → Cuentas (no network).
pub fn show_account(app: &App, ui: &AppWindow) {
    let s = &app.spotify;
    ui.set_sp_state(if s.client.is_some() {
        2
    } else if s.login.is_some() {
        1
    } else {
        0
    });
    ui.set_sp_name(s.name.as_str().into());
    ui.set_sp_status(s.status.as_str().into());
}

/// Fills the tab; reads the library the first time it is shown.
pub fn show(app: &mut App, ui: &AppWindow) {
    let s = &app.spotify;
    ui.set_sp_state(if s.client.is_some() {
        2
    } else if s.login.is_some() {
        1
    } else {
        0
    });
    ui.set_sp_name(s.name.as_str().into());
    ui.set_sp_avatar(
        s.avatar
            .as_deref()
            .map(|u| art::url(u, art::ROW_PX))
            .unwrap_or_default()
            .into(),
    );
    ui.set_sp_summary(
        format!(
            "{} playlists · {} Me gusta · al abrir una, sus canciones se buscan en YouTube Music",
            s.playlists.len(),
            s.liked
        )
        .into(),
    );
    ui.set_sp_status(s.status.as_str().into());
    ui.set_sp_busy(s.busy);
    let imported = |id: &str| {
        app.playlists
            .as_ref()
            .is_some_and(|p| p.get(&local_id(id)).is_some())
    };
    let mut rows = vec![crate::SpotifyItem {
        title: "Tus me gusta".into(),
        subtitle: format!("{} canciones", s.liked).into(),
        art_url: SharedString::new(),
        imported: imported(LIKED_ID),
    }];
    rows.extend(s.playlists.iter().map(|p| {
        crate::SpotifyItem {
            title: p.name.as_str().into(),
            subtitle: match (&p.owner, p.count) {
                (Some(owner), Some(n)) => format!("De {owner} · {n} canciones"),
                (Some(owner), None) => format!("De {owner}"),
                (None, Some(n)) => format!("{n} canciones"),
                (None, None) => String::new(),
            }
            .into(),
            art_url: p
                .image
                .as_deref()
                .map(|u| art::url(u, art::ROW_PX))
                .unwrap_or_default()
                .into(),
            imported: imported(&p.id),
        }
    }));
    ui.set_sp_items(ModelRc::new(VecModel::from(rows)));
    if s.client.is_some() && !s.loaded && !s.busy {
        reload(app, ui);
    }
}

fn refresh_tab(app: &mut App, ui: &AppWindow) {
    if ui.get_page() == crate::Page::Library && ui.get_library_tab() == 5 {
        show(app, ui);
    }
}

fn set_status(app: &mut App, ui: &AppWindow, text: impl Into<String>) {
    app.spotify.status = text.into();
    ui.set_si_status(app.spotify.status.as_str().into());
    refresh_tab(app, ui);
}

/// An import stopped with a problem: shown in the tab and in the import window.
fn import_failed(app: &mut App, ui: &AppWindow, text: impl Into<String>) {
    set_status(app, ui, text);
    ui.set_si_busy(false);
    ui.set_si_error(app.spotify.status.as_str().into());
}

/// "Nueva → Importar de Spotify": the Kotlin import window.
pub fn open_import(app: &mut App, ui: &AppWindow) {
    ui.set_si_busy(app.spotify.busy);
    ui.set_si_status(SharedString::new());
    ui.set_si_error(SharedString::new());
    ui.set_si_open(true);
}

pub fn sign_in(app: &mut App, ui: &AppWindow) {
    if app.spotify.login.is_some() {
        return;
    }
    app.spotify.status.clear();
    let profile = store::spotify_browser_profile(&app.dir);
    app.spotify.login = Some(login::start(&login::SPOTIFY, profile, |outcome| {
        later(move |app, ui| {
            app.spotify.login = None;
            match outcome {
                login::Outcome::Cookie(header) => connect(app, ui, &header),
                login::Outcome::Failed(message) => set_status(app, ui, message),
                login::Outcome::Cancelled => refresh_tab(app, ui),
            }
        });
    }));
    refresh_tab(app, ui);
}

pub fn cancel(app: &mut App, ui: &AppWindow) {
    if let Some(login) = app.spotify.login.take() {
        login.cancel();
    }
    refresh_tab(app, ui);
}

fn cookie(header: &str, name: &str) -> String {
    header
        .split(';')
        .filter_map(|part| part.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
        .unwrap_or_default()
}

/// Checks the new sign-in with Spotify, then saves it and reads the library.
fn connect(app: &mut App, ui: &AppWindow, header: &str) {
    let sp_dc = cookie(header, "sp_dc");
    let sp_key = cookie(header, "sp_key");
    app.spotify.busy = true;
    set_status(app, ui, "Conectando con Spotify…");
    std::thread::spawn(move || {
        let client = Spotify::new(&sp_dc, &sp_key);
        let result = client.me();
        later(move |app, ui| {
            app.spotify.busy = false;
            match result {
                Ok(profile) => {
                    let account = store::SpotifyAccount {
                        sp_dc,
                        sp_key,
                        name: Some(profile.name.clone()),
                        avatar_url: profile.avatar.clone(),
                    };
                    if let Err(e) = store::save_spotify(&app.dir, &account) {
                        log::warn!("spotify: {e}");
                    }
                    app.spotify.client = Some(Arc::new(client));
                    app.spotify.name = profile.name.clone();
                    app.spotify.avatar = profile.avatar;
                    app.spotify.status.clear();
                    app.spotify.loaded = false;
                    show_toast(ui, format!("Conectado a Spotify como {}", profile.name));
                    refresh_tab(app, ui);
                }
                Err(e) => set_status(app, ui, format!("Spotify no aceptó la sesión: {e}")),
            }
        });
    });
}

pub fn sign_out(app: &mut App, ui: &AppWindow) {
    store::clear_spotify(&app.dir);
    app.spotify = State::default();
    show_toast(ui, "Sesión de Spotify cerrada".into());
    refresh_tab(app, ui);
}

/// The session stopped working: forget it like the Kotlin app does.
fn signed_out(app: &mut App, error: &spotify::Error) {
    if matches!(error, spotify::Error::SignedOut) {
        store::clear_spotify(&app.dir);
        app.spotify.client = None;
        app.spotify.playlists.clear();
    }
}

pub fn reload(app: &mut App, ui: &AppWindow) {
    let Some(client) = app.spotify.client.clone() else {
        return;
    };
    app.spotify.busy = true;
    app.spotify.loaded = true;
    set_status(app, ui, "Leyendo tu biblioteca de Spotify…");
    std::thread::spawn(move || {
        let playlists = client.playlists();
        let liked = client.liked_count().unwrap_or(0);
        later(move |app, ui| {
            app.spotify.busy = false;
            match playlists {
                Ok(list) => {
                    app.spotify.playlists = list;
                    app.spotify.liked = liked;
                    app.spotify.status.clear();
                }
                Err(e) => {
                    app.spotify.status = e.to_string();
                    signed_out(app, &e);
                }
            }
            refresh_tab(app, ui);
        });
    });
}

/// Row `index` of the list (0 is "Tus me gusta"): opens the copy on this PC, or brings it from
/// Spotify the first time (and when `again`).
pub fn open(app: &mut App, ui: &AppWindow, index: usize, again: bool) {
    if app.spotify.busy {
        return;
    }
    let (id, title, owner, image) = if index == 0 {
        (
            LIKED_ID.to_string(),
            "Tus me gusta de Spotify".to_string(),
            Some(app.spotify.name.clone()),
            None,
        )
    } else {
        let Some(p) = app.spotify.playlists.get(index - 1) else {
            return;
        };
        (
            p.id.clone(),
            p.name.clone(),
            p.owner.clone(),
            p.image.clone(),
        )
    };
    let saved = local_id(&id);
    if !again
        && app
            .playlists
            .as_ref()
            .is_some_and(|p| p.get(&saved).is_some())
    {
        open_view(app, ui, View::Detail(Target::Saved(saved)), true);
        return;
    }
    let Some(client) = app.spotify.client.clone() else {
        return;
    };
    let yt = app.yt.clone();
    let hide_explicit = app.prefs.flag(Flag::HideExplicit);
    app.spotify.busy = true;
    set_status(app, ui, format!("Leyendo \"{title}\" de Spotify…"));
    std::thread::spawn(move || {
        let tracks = client.tracks(&id, |read, total| {
            later(move |app, ui| {
                set_status(
                    app,
                    ui,
                    format!("Leyendo canciones de Spotify: {read} de {total}"),
                );
            });
        });
        let tracks = match tracks {
            Ok(t) if t.is_empty() => Err("Esta lista no tiene canciones.".to_string()),
            Ok(t) => Ok(t),
            Err(e) => {
                let message = e.to_string();
                later(move |app, _| signed_out(app, &e));
                Err(message)
            }
        };
        let result = tracks.map(|tracks| {
            let wanted: Vec<Wanted> = tracks
                .iter()
                .map(|t| Wanted::new(&t.name, &t.artists, t.duration_ms))
                .collect();
            (resolve(&yt, &wanted, hide_explicit), tracks.len())
        });
        let author = format!(
            "Spotify{}",
            owner.map(|o| format!(" • {o}")).unwrap_or_default()
        );
        later(move |app, ui| finish(app, ui, saved, title, author, image, result));
    });
}

/// "Importar": a public playlist link, no sign-in needed.
pub fn import_link(app: &mut App, ui: &AppWindow, text: &str) {
    if app.spotify.busy {
        return;
    }
    let Some(id) = spotify::embed::playlist_id(text) else {
        import_failed(
            app,
            ui,
            "Enlace de Spotify no válido. Debe ser como https://open.spotify.com/playlist/…",
        );
        return;
    };
    let yt = app.yt.clone();
    let hide_explicit = app.prefs.flag(Flag::HideExplicit);
    app.spotify.busy = true;
    ui.set_si_busy(true);
    ui.set_si_error(SharedString::new());
    set_status(app, ui, "Consultando la playlist de Spotify…");
    std::thread::spawn(move || {
        let (title, author, image, result) = match spotify::embed::fetch(&id) {
            Ok(p) => {
                let wanted: Vec<Wanted> = p
                    .tracks
                    .iter()
                    .map(|t| {
                        let artists: Vec<String> =
                            t.artist.split(", ").map(str::to_string).collect();
                        Wanted::new(&t.title, &artists, t.duration_ms)
                    })
                    .collect();
                let result = if wanted.is_empty() {
                    Err("Esta lista no tiene canciones.".to_string())
                } else {
                    Ok((resolve(&yt, &wanted, hide_explicit), wanted.len()))
                };
                let author = if p.author.is_empty() || p.author == "Spotify" {
                    "Spotify".to_string()
                } else {
                    format!("Spotify • {}", p.author)
                };
                (p.title, author, p.image, result)
            }
            Err(e) => (
                String::new(),
                String::new(),
                None,
                Err(format!("No se pudo leer la playlist: {e}")),
            ),
        };
        later(move |app, ui| finish(app, ui, local_id(&id), title, author, image, result));
    });
}

/// Finds each song on YouTube Music, several at a time; keeps Spotify's order.
fn resolve(yt: &YtMusic, wanted: &[Wanted], hide_explicit: bool) -> Vec<Song> {
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let total = wanted.len();
    let slots: Vec<std::sync::Mutex<Option<Song>>> =
        (0..total).map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for _ in 0..PARALLEL.min(total) {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    if i >= total {
                        break;
                    }
                    *slots[i].lock().unwrap() = best_match(yt, &wanted[i], hide_explicit);
                    let n = done.fetch_add(1, Ordering::SeqCst) + 1;
                    if n.is_multiple_of(3) || n == total {
                        later(move |app, ui| {
                            set_status(
                                app,
                                ui,
                                format!("Buscando en YouTube Music: {n} de {total}"),
                            );
                        });
                    }
                }
            });
        }
    });
    let mut seen = std::collections::HashSet::new();
    slots
        .into_iter()
        .filter_map(|slot| slot.into_inner().unwrap())
        .filter(|s| seen.insert(s.video_id.clone()))
        .collect()
}

fn best_match(yt: &YtMusic, wanted: &Wanted, hide_explicit: bool) -> Option<Song> {
    let mut best: Option<(f64, Song)> = None;
    for query in wanted.queries() {
        let Ok(songs) = yt.search_songs(&query) else {
            continue;
        };
        for song in songs {
            if song.unavailable || (hide_explicit && song.explicit) {
                continue;
            }
            let secs = song.duration.map(|d| d.as_secs());
            let Some(score) = wanted.score(&song.title, &song.artists.join(" "), secs) else {
                continue;
            };
            if best.as_ref().is_none_or(|(b, _)| score > *b) {
                best = Some((score, song));
            }
            if best.as_ref().is_some_and(|(b, _)| *b >= SURE) {
                return best.map(|(_, s)| s);
            }
        }
        if best.as_ref().is_some_and(|(b, _)| *b >= GOOD) {
            break;
        }
    }
    best.filter(|(b, _)| *b >= ENOUGH).map(|(_, s)| s)
}

/// Saves the playlist on this PC (replacing an older copy) and opens it.
fn finish(
    app: &mut App,
    ui: &AppWindow,
    id: String,
    title: String,
    author: String,
    image: Option<String>,
    result: Result<(Vec<Song>, usize), String>,
) {
    app.spotify.busy = false;
    let (songs, wanted) = match result {
        Ok((songs, _)) if songs.is_empty() => {
            import_failed(
                app,
                ui,
                "No se encontró ninguna de las canciones en YouTube Music.",
            );
            return;
        }
        Ok(found) => found,
        Err(message) => {
            import_failed(app, ui, message);
            return;
        }
    };
    let Some(playlists) = app.playlists.as_mut() else {
        import_failed(app, ui, "No se pudieron guardar las playlists.");
        return;
    };
    let mut extra = serde_json::Map::new();
    if let Some(old) = playlists.get(&id) {
        extra = old.extra.clone();
    }
    let playlist = store::UserPlaylist {
        id: id.clone(),
        title: title.clone(),
        author,
        thumbnail_url: image.or_else(|| songs.first().and_then(|s| s.thumbnail.clone())),
        source_type: "SPOTIFY".into(),
        saved_songs: songs.iter().map(song_to_saved).collect(),
        extra,
    };
    if let Err(e) = playlists.save_playlist(playlist) {
        import_failed(app, ui, format!("No se pudo guardar la playlist: {e}"));
        return;
    }
    ui.set_si_busy(false);
    ui.set_si_open(false);
    let message = format!(
        "\"{title}\": {} de {wanted} canciones encontradas en YouTube Music",
        songs.len()
    );
    app.spotify.status = message.clone();
    show_toast(ui, message);
    let view = View::Detail(Target::Saved(id));
    if app.view == view {
        if let View::Detail(target) = view {
            load_detail(app, ui, target);
        }
    } else {
        open_view(app, ui, view, true);
    }
}
