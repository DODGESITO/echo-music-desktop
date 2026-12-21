//! YouTube Music account: sign in (browser window or pasted cookie), sign out, and sync of the
//! user's playlists and liked songs into Biblioteca. Port of the Kotlin `YouTubeSyncService`.

use crate::{App, AppWindow, later, login, show_library, show_toast};
use std::thread;
use store::{Account, SavedSong, UserPlaylist};
use ytmusic::{AccountInfo, Song};

const SIGNED_OUT: i32 = 0;
const SIGNING_IN: i32 = 1;
const SIGNED_IN: i32 = 2;

/// Albums and artists saved in the user's YouTube Music library (Biblioteca tabs).
#[derive(Default)]
pub struct AccountLibrary {
    pub albums: Vec<ytmusic::Item>,
    pub artists: Vec<ytmusic::Item>,
    pub loaded: bool,
    pub loading: bool,
}

/// Reads the saved albums and artists, once per session unless `force`.
pub fn load_library(app: &mut App, force: bool) {
    let lib = &mut app.account_library;
    if app.account.is_none() || lib.loading || (lib.loaded && !force) {
        return;
    }
    lib.loading = true;
    let yt = app.yt.clone();
    thread::spawn(move || {
        let albums = yt.library_albums();
        let artists = yt.library_artists();
        later(move |app, ui| {
            let lib = &mut app.account_library;
            lib.loading = false;
            if let (Err(error), Err(_)) = (&albums, &artists) {
                log::warn!("account library: {error}");
                show_toast(
                    ui,
                    "No se pudo cargar tu biblioteca de YouTube Music".into(),
                );
            } else {
                lib.albums = albums.unwrap_or_default();
                lib.artists = artists.unwrap_or_default();
                lib.loaded = true;
            }
            show_library(app, ui);
        });
    });
}

/// On start: reuse the saved session, if there is one.
pub fn init(app: &mut App, ui: &AppWindow) {
    ui.set_can_browser_login(login::browser_path().is_some());
    if let Some(account) = store::load_account(&app.dir).filter(|a| !a.cookie.is_empty()) {
        app.yt.set_cookie(Some(account.cookie.clone()));
        app.account = Some(account);
    }
    show_account(app, ui);
}

pub fn show_account(app: &App, ui: &AppWindow) {
    match &app.account {
        Some(account) => {
            ui.set_account_state(SIGNED_IN);
            // Signed in: the sign-in window has done its job.
            ui.set_login_open(false);
            ui.set_account_name(account.name.as_str().into());
            ui.set_account_email(account.email.clone().unwrap_or_default().into());
            ui.set_account_avatar(account.avatar_url.clone().unwrap_or_default().into());
        }
        None if app.login.is_some() => ui.set_account_state(SIGNING_IN),
        None => ui.set_account_state(SIGNED_OUT),
    }
    ui.set_syncing(app.syncing);
}

pub fn login_browser(app: &mut App, ui: &AppWindow) {
    if app.login.is_some() {
        return;
    }
    ui.set_account_status("".into());
    let profile = app.dir.join("browser_auth_profile");
    app.login = Some(login::start(&login::YOUTUBE, profile, |outcome| {
        later(move |app, ui| {
            app.login = None;
            match outcome {
                login::Outcome::Cookie(cookie) => connect(app, ui, cookie),
                login::Outcome::Failed(message) => {
                    ui.set_account_status(message.into());
                    show_account(app, ui);
                }
                login::Outcome::Cancelled => show_account(app, ui),
            }
        });
    }));
    show_account(app, ui);
}

pub fn cancel_login(app: &mut App, ui: &AppWindow) {
    if let Some(login) = app.login.take() {
        login.cancel();
    }
    show_account(app, ui);
}

/// Checks the cookie with YouTube, saves the account and syncs the library.
pub fn connect(app: &mut App, ui: &AppWindow, cookie: String) {
    let cookie = cookie
        .trim()
        .trim_start_matches("cookie:")
        .trim()
        .to_string();
    if !cookie.contains("SAPISID") {
        ui.set_account_status(
            "Esa cookie no sirve: debe ser la de music.youtube.com e incluir SAPISID.".into(),
        );
        return;
    }
    ui.set_account_status("Conectando con YouTube Music…".into());
    let yt = app.yt.clone();
    thread::spawn(move || {
        let previous = yt.is_logged_in();
        yt.set_cookie(Some(cookie.clone()));
        let result = yt.account_info();
        if result.is_err() && !previous {
            yt.set_cookie(None);
        }
        later(move |app, ui| match result {
            Ok(info) => {
                let account = account_from(info, cookie, app.account.take());
                if let Err(e) = store::save_account(&app.dir, &account) {
                    log::warn!("account: {e}");
                    show_toast(ui, "Conectado, pero no se pudo guardar la sesión.".into());
                }
                app.account = Some(account);
                ui.set_account_status("".into());
                show_toast(
                    ui,
                    "¡Conectado exitosamente! Sincronizando playlists...".into(),
                );
                show_account(app, ui);
                // The home page becomes personal.
                app.home_loaded = false;
                crate::load_home(app, ui);
                sync(app, ui);
            }
            Err(error) => {
                log::warn!("sign in failed: {error}");
                ui.set_account_status(
                    if error.is_temporary() {
                        "No hay conexión con YouTube Music. Intenta de nuevo."
                    } else {
                        "YouTube Music no aceptó esta sesión. Vuelve a iniciar sesión."
                    }
                    .into(),
                );
                show_account(app, ui);
            }
        });
    });
}

pub fn logout(app: &mut App, ui: &AppWindow) {
    cancel_login(app, ui);
    store::clear_account(&app.dir);
    app.yt.set_cookie(None);
    app.account = None;
    app.account_library = AccountLibrary::default();
    ui.set_account_status("Sesión cerrada.".into());
    show_account(app, ui);
    app.home_loaded = false;
    crate::load_home(app, ui);
}

fn account_from(info: AccountInfo, cookie: String, old: Option<Account>) -> Account {
    Account {
        name: info.name,
        email: info.email,
        channel_handle: info.channel_handle,
        avatar_url: info.avatar_url,
        cookie,
        extra: old.map(|a| a.extra).unwrap_or_default(),
    }
}

/// What the sync found, handed from the worker thread to the UI thread.
struct Synced {
    info: Option<AccountInfo>,
    playlists: Vec<(ytmusic::Item, Vec<Song>)>,
    liked: Option<Vec<Song>>,
}

/// Brings the user's YouTube Music playlists and liked songs into Biblioteca.
pub fn sync(app: &mut App, ui: &AppWindow) {
    if app.syncing || app.account.is_none() {
        return;
    }
    app.syncing = true;
    show_account(app, ui);
    ui.set_account_status("Buscando tus playlists…".into());
    let yt = app.yt.clone();
    thread::spawn(move || {
        let info = yt.account_info();
        if let Err(ytmusic::Error::NotLoggedIn) = info {
            later(|app, ui| {
                app.syncing = false;
                ui.set_account_status(
                    "Tu sesión de YouTube Music expiró. Cierra sesión y vuelve a entrar.".into(),
                );
                show_account(app, ui);
            });
            return;
        }
        let items = match yt.library_playlists() {
            Ok(items) => items,
            Err(error) => {
                later(move |app, ui| {
                    app.syncing = false;
                    log::warn!("sync: {error}");
                    ui.set_account_status(
                        "No se pudieron leer tus playlists. Intenta de nuevo.".into(),
                    );
                    show_account(app, ui);
                });
                return;
            }
        };
        let total = items.len();
        let mut playlists = Vec::new();
        for (i, item) in items.into_iter().enumerate() {
            let status = format!("Sincronizando {}/{total}: {}", i + 1, item.title);
            later(move |_, ui| ui.set_account_status(status.into()));
            let songs = match yt.playlist(&item.id) {
                Ok(page) => page.songs,
                Err(error) => {
                    log::warn!("sync {}: {error}", item.id);
                    Vec::new()
                }
            };
            playlists.push((item, songs));
        }
        later(|_, ui| ui.set_account_status("Sincronizando tus me gusta…".into()));
        let liked = yt.playlist("LM").map(|p| p.songs).ok();
        let synced = Synced {
            info: info.ok(),
            playlists,
            liked,
        };
        later(move |app, ui| apply_sync(app, ui, synced));
    });
}

fn apply_sync(app: &mut App, ui: &AppWindow, synced: Synced) {
    app.syncing = false;
    app.account_library.loaded = false;
    let author = synced
        .info
        .as_ref()
        .map(|i| i.name.clone())
        .or_else(|| app.account.as_ref().map(|a| a.name.clone()))
        .unwrap_or_else(|| "YouTube Music".into());
    if let (Some(info), Some(old)) = (synced.info, app.account.take()) {
        let cookie = old.cookie.clone();
        let account = account_from(info, cookie, Some(old));
        if let Err(e) = store::save_account(&app.dir, &account) {
            log::warn!("account: {e}");
        }
        app.account = Some(account);
    }

    let mut count = 0;
    if let Some(store) = app.playlists.as_mut() {
        let updated: Vec<UserPlaylist> = synced
            .playlists
            .into_iter()
            .map(|(item, songs)| {
                let id = format!("yt_{}", item.id.trim_start_matches("VL"));
                let existing = store.get(&id).cloned();
                let fetched: Vec<SavedSong> = songs.iter().map(crate::song_to_saved).collect();
                // Never empty a saved playlist because one fetch came back empty.
                let saved_songs = match &existing {
                    Some(old) if fetched.is_empty() && !old.saved_songs.is_empty() => {
                        old.saved_songs.clone()
                    }
                    _ => fetched,
                };
                UserPlaylist {
                    id,
                    title: item.title,
                    author: author.clone(),
                    thumbnail_url: item
                        .thumbnail
                        .or_else(|| existing.as_ref().and_then(|e| e.thumbnail_url.clone())),
                    source_type: "YOUTUBE_MUSIC".into(),
                    saved_songs,
                    extra: Default::default(),
                }
            })
            .collect();
        count = updated.len();
        if let Err(e) = store.save_all(updated) {
            log::warn!("sync playlists: {e}");
        }
    }

    let mut liked_added = 0;
    if let (Some(liked), Some(library)) = (synced.liked, app.library.as_mut()) {
        let remote: Vec<SavedSong> = liked.iter().map(crate::song_to_saved).collect();
        match library.merge_synced_favorites(remote) {
            Ok(n) => liked_added = n,
            Err(e) => log::warn!("sync likes: {e}"),
        }
    }
    let message = format!(
        "Listo: {} y {} {} a favoritos.",
        playlist_count(count),
        liked_added,
        if liked_added == 1 {
            "canción nueva"
        } else {
            "canciones nuevas"
        }
    );
    ui.set_account_status(message.clone().into());
    show_toast(ui, message);
    show_account(app, ui);
    show_library(app, ui);
}

fn playlist_count(n: usize) -> String {
    if n == 1 {
        "1 playlist".into()
    } else {
        format!("{n} playlists")
    }
}
