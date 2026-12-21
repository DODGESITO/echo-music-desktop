//! The playlist card's own tools, like the Kotlin `PlaylistDetailModal`: rename, save to the
//! library, download it all, bring YouTube Music's changes, sort, and delete. YouTube Music
//! playlists of the signed-in account are changed there too.

use crate::{
    App, AppWindow, Target, View, later, load_detail, show_library, show_toast, song_to_saved,
};
use std::collections::VecDeque;
use std::thread;
use store::UserPlaylist;
use ytmusic::Song;

/// A playlist being downloaded song by song.
pub struct PlaylistDownload {
    key: String,
    title: String,
    pending: VecDeque<Song>,
    total: usize,
    ok: usize,
    failed: usize,
}

/// Library id of the playlist shown in the card: a saved one, or "yt_<id>" for a YouTube one.
fn shown_id(app: &App) -> Option<String> {
    match &app.view {
        View::Detail(Target::Saved(id)) => Some(id.clone()),
        View::Detail(Target::Playlist(id)) if !id.starts_with(ytmusic::SHOW_PREFIX) => {
            Some(format!("yt_{}", id.trim_start_matches("VL")))
        }
        _ => None,
    }
}

fn saved(app: &App) -> Option<UserPlaylist> {
    let id = shown_id(app)?;
    app.playlists.as_ref()?.get(&id).cloned()
}

fn is_youtube(p: &UserPlaylist) -> bool {
    p.source_type == "YOUTUBE_MUSIC"
}

/// Same rules as Kotlin `canEditPlaylist`.
fn can_edit(app: &App, p: &UserPlaylist) -> bool {
    if p.source_type == "PODCAST" {
        return false;
    }
    if is_youtube(p) {
        return app.account.is_some() && p.id != "yt_LM" && p.id != "yt_SE";
    }
    true
}

fn can_remove(app: &App, p: &UserPlaylist) -> bool {
    can_edit(app, p) || (p.id == "yt_LM" && app.account.is_some())
}

fn detail_songs(app: &App) -> Vec<Song> {
    app.lists.get("detail").cloned().unwrap_or_default()
}

/// Sets what the playlist header shows (badge, which buttons, download state).
pub fn show_header(app: &App, ui: &AppWindow) {
    let id = shown_id(app);
    let playlist = saved(app);
    let source = match (&playlist, &id) {
        (Some(p), _) => p.source_type.clone(),
        (None, Some(_)) => "YOUTUBE_MUSIC".into(),
        _ => String::new(),
    };
    ui.set_detail_source(source.into());
    ui.set_detail_in_library(playlist.is_some());
    ui.set_detail_artist_blocked(shown_artist(app, ui).is_some_and(|(id, name)| {
        app.blocks
            .as_ref()
            .is_some_and(|b| b.is_artist_blocked(Some(&id), &name))
    }));
    ui.set_detail_can_edit(playlist.as_ref().is_some_and(|p| can_edit(app, p)));
    ui.set_detail_can_remove(playlist.as_ref().is_some_and(|p| can_remove(app, p)));
    if playlist.as_ref().is_none_or(|p| !can_edit(app, p)) {
        ui.set_detail_sorting(false);
    }
    let songs = detail_songs(app);
    let done = songs
        .iter()
        .filter(|s| crate::offline::is_downloaded(app, &s.video_id))
        .count();
    let downloading = app
        .playlist_download
        .as_ref()
        .filter(|d| Some(&d.key) == id.as_ref());
    let (state, text) = match downloading {
        Some(d) => (
            3,
            format!(
                "Descargando {} de {} · clic para cancelar",
                d.ok + d.failed,
                d.total
            ),
        ),
        None if !songs.is_empty() && done == songs.len() => (2, "Descargada completa".into()),
        None if done > 0 => (
            1,
            format!("Descargar las {} que faltan", songs.len() - done),
        ),
        None => (0, "Descargar playlist".into()),
    };
    ui.set_detail_download(state);
    ui.set_detail_download_text(text.into());
}

/// The artist whose page is open: its id and name.
fn shown_artist(app: &App, ui: &AppWindow) -> Option<(String, String)> {
    match &app.view {
        crate::View::Detail(crate::Target::Artist(id)) => {
            Some((id.clone(), ui.get_detail().title.to_string()))
        }
        _ => None,
    }
}

/// Kotlin's "Bloquear artista" / "Desbloquear artista" on the artist page.
fn toggle_block(app: &mut App, ui: &AppWindow) {
    let Some((id, name)) = shown_artist(app, ui) else {
        return;
    };
    let blocked = app.blocks.as_ref().and_then(|b| {
        b.artists()
            .iter()
            .position(|a| a.id.as_deref() == Some(id.as_str()) || a.name == name)
    });
    match blocked {
        Some(index) => crate::blocks::unblock_artist(app, ui, index),
        None => crate::blocks::block_artist(app, ui, Some(id), name),
    }
    show_header(app, ui);
}

/// Buttons of the playlist header.
pub fn action(app: &mut App, ui: &AppWindow, action: &str) {
    match action {
        "block-artist" => toggle_block(app, ui),
        "rename" => {
            if let Some(p) = saved(app) {
                ui.set_rename_text(p.title.as_str().into());
                ui.set_rename_open(true);
            }
        }
        "save" => save_to_library(app, ui),
        "download" => download_all(app, ui),
        "sync" => sync(app, ui),
        "sort" => ui.set_detail_sorting(!ui.get_detail_sorting()),
        "delete" => {
            if let Some(p) = saved(app) {
                let youtube = is_youtube(&p);
                ui.set_confirm_delete_title(
                    if youtube {
                        format!("¿Quitar \"{}\" de tu biblioteca?", p.title)
                    } else {
                        format!("¿Eliminar \"{}\"?", p.title)
                    }
                    .into(),
                );
                ui.set_confirm_delete_text(
                    if youtube {
                        "Solo se quita de Echo Music; en tu cuenta de YouTube Music sigue igual y vuelve al sincronizar.".to_string()
                    } else {
                        format!(
                            "Se borra la playlist y sus {} canciones de la lista. Las canciones descargadas no se borran.",
                            p.saved_songs.len()
                        )
                    }
                    .into(),
                );
                ui.set_confirm_delete_youtube(youtube);
                ui.set_confirm_delete_open(true);
            }
        }
        "delete-confirmed" => delete(app, ui),
        _ => {}
    }
}

fn refresh(app: &mut App, ui: &AppWindow, id: &str) {
    if shown_id(app).as_deref() == Some(id) {
        // Reloading keeps "Ordenar canciones" on.
        let sorting = ui.get_detail_sorting();
        load_detail(app, ui, Target::Saved(id.to_string()));
        ui.set_detail_sorting(sorting);
        show_header(app, ui);
    }
    show_library(app, ui);
}

fn save_update(app: &mut App, ui: &AppWindow, playlist: UserPlaylist) {
    let id = playlist.id.clone();
    if let Some(store) = app.playlists.as_mut()
        && let Err(e) = store.save_playlist(playlist)
    {
        log::warn!("playlists: {e}");
        show_toast(ui, "No se pudo guardar el cambio.".into());
    }
    refresh(app, ui, &id);
}

pub fn rename(app: &mut App, ui: &AppWindow, title: &str) {
    let title = title.trim().to_string();
    let Some(playlist) = saved(app) else { return };
    if title.is_empty() || title == playlist.title || !can_edit(app, &playlist) {
        return;
    }
    if !is_youtube(&playlist) {
        save_update(
            app,
            ui,
            UserPlaylist {
                title: title.clone(),
                ..playlist
            },
        );
        show_toast(ui, format!("Playlist renombrada a \"{title}\""));
        return;
    }
    let yt = app.yt.clone();
    thread::spawn(move || {
        let ok = yt
            .rename_playlist(playlist.id.trim_start_matches("yt_"), &title)
            .inspect_err(|e| log::warn!("rename playlist: {e}"))
            .is_ok();
        later(move |app, ui| {
            if ok {
                save_update(
                    app,
                    ui,
                    UserPlaylist {
                        title: title.clone(),
                        ..playlist
                    },
                );
                show_toast(ui, format!("Playlist renombrada a \"{title}\""));
            } else {
                show_toast(
                    ui,
                    format!("YouTube Music no permitió renombrar \"{}\"", playlist.title),
                );
            }
        });
    });
}

fn save_to_library(app: &mut App, ui: &AppWindow) {
    let Some(id) = shown_id(app) else { return };
    if saved(app).is_some() {
        return;
    }
    let detail = ui.get_detail();
    let songs = detail_songs(app);
    let playlist = UserPlaylist {
        id: id.clone(),
        title: detail.title.to_string(),
        author: Some(detail.subtitle.to_string())
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| "YouTube Music".into()),
        thumbnail_url: app.detail_thumbnail.clone(),
        source_type: "YOUTUBE_MUSIC".into(),
        saved_songs: songs.iter().map(song_to_saved).collect(),
        extra: Default::default(),
    };
    let title = playlist.title.clone();
    if let Some(store) = app.playlists.as_mut()
        && let Err(e) = store.save_playlist(playlist)
    {
        log::warn!("playlists: {e}");
        show_toast(ui, "No se pudo guardar el cambio.".into());
        return;
    }
    show_toast(ui, format!("\"{title}\" guardada en tu biblioteca"));
    show_library(app, ui);
}

fn delete(app: &mut App, ui: &AppWindow) {
    let Some(playlist) = saved(app) else { return };
    if let Some(store) = app.playlists.as_mut() {
        match store.delete(&playlist.id) {
            Ok(_) => show_toast(ui, "Playlist eliminada".into()),
            Err(e) => {
                log::warn!("playlists: {e}");
                show_toast(ui, "No se pudo guardar el cambio.".into());
                return;
            }
        }
    }
    if let Some(view) = app.back.pop() {
        crate::open_view(app, ui, view, false);
    }
    show_library(app, ui);
}

fn sync(app: &mut App, ui: &AppWindow) {
    let Some(playlist) = saved(app).filter(is_youtube) else {
        return;
    };
    if ui.get_detail_syncing() {
        return;
    }
    ui.set_detail_syncing(true);
    show_toast(ui, format!("Actualizando pistas de {}...", playlist.title));
    let yt = app.yt.clone();
    thread::spawn(move || {
        let result = yt.playlist(playlist.id.trim_start_matches("yt_"));
        later(move |app, ui| {
            ui.set_detail_syncing(false);
            match result {
                Ok(page) if !page.songs.is_empty() => {
                    let count = page.songs.len();
                    let updated = UserPlaylist {
                        saved_songs: page.songs.iter().map(song_to_saved).collect(),
                        ..playlist
                    };
                    save_update(app, ui, updated);
                    show_toast(ui, format!("Lista actualizada: {count} canciones"));
                }
                Ok(_) => show_toast(
                    ui,
                    format!("No se pudieron obtener canciones para {}", playlist.title),
                ),
                Err(e) => show_toast(ui, format!("Error: {e}")),
            }
        });
    });
}

/// Fills the YouTube position ids (`setVideoId`) a playlist needs for removing and moving songs.
fn with_set_ids(yt: &ytmusic::YtMusic, mut playlist: UserPlaylist) -> UserPlaylist {
    if playlist
        .saved_songs
        .iter()
        .all(|s| s.set_video_id.is_some())
    {
        return playlist;
    }
    let Ok(fresh) = yt.playlist_set_ids(playlist.id.trim_start_matches("yt_")) else {
        return playlist;
    };
    let mut fresh: VecDeque<(String, String)> = fresh.into();
    for song in playlist
        .saved_songs
        .iter_mut()
        .filter(|s| s.set_video_id.is_none())
    {
        if let Some(i) = fresh.iter().position(|(v, _)| *v == song.id) {
            song.set_video_id = fresh.remove(i).map(|(_, set)| set);
        }
    }
    playlist
}

/// Moves a song one place up or down in the open playlist ("Ordenar canciones").
pub fn move_song(app: &mut App, ui: &AppWindow, index: usize, up: bool) {
    let Some(original) = saved(app) else { return };
    if !can_edit(app, &original) {
        return;
    }
    let len = original.saved_songs.len();
    let to = if up {
        index.checked_sub(1)
    } else {
        Some(index + 1)
    };
    let Some(to) = to.filter(|t| *t < len && index < len) else {
        return;
    };
    let mut reordered = original.clone();
    let song = reordered.saved_songs.remove(index);
    reordered.saved_songs.insert(to, song);
    // Right away; undone if YouTube Music refuses.
    save_update(app, ui, reordered);
    if !is_youtube(&original) {
        return;
    }
    let yt = app.yt.clone();
    thread::spawn(move || {
        let with_ids = with_set_ids(&yt, original);
        let mut songs = with_ids.saved_songs.clone();
        let song = songs.remove(index);
        songs.insert(to, song);
        let moved = songs[to].set_video_id.clone();
        let successor = songs.get(to + 1).and_then(|s| s.set_video_id.clone());
        let ok = moved.is_some_and(|m| {
            yt.move_in_playlist(
                with_ids.id.trim_start_matches("yt_"),
                &m,
                successor.as_deref(),
            )
            .inspect_err(|e| log::warn!("move in playlist: {e}"))
            .is_ok()
        });
        later(move |app, ui| {
            if ok {
                save_update(
                    app,
                    ui,
                    UserPlaylist {
                        saved_songs: songs,
                        ..with_ids
                    },
                );
            } else {
                save_update(app, ui, with_ids);
                show_toast(ui, "No se pudo cambiar el orden en YouTube Music".into());
            }
        });
    });
}

/// Removes a song from the open playlist (on YouTube Music too for the account's playlists).
pub fn remove_song(app: &mut App, ui: &AppWindow, song: &Song) {
    let Some(playlist) = saved(app) else { return };
    if !can_remove(app, &playlist) {
        return;
    }
    if !is_youtube(&playlist) {
        let mut updated = playlist.clone();
        updated.saved_songs.retain(|s| s.id != song.video_id);
        save_update(app, ui, updated);
        show_toast(ui, format!("Canción quitada de \"{}\"", playlist.title));
        return;
    }
    let yt = app.yt.clone();
    let song = song.clone();
    thread::spawn(move || {
        let (ok, latest) = if playlist.id == "yt_LM" {
            // "Me gusta" is not a normal playlist: removing a song takes the like away.
            (yt.like_song(&song.video_id, false).is_ok(), playlist)
        } else {
            let with_ids = with_set_ids(&yt, playlist);
            let set = with_ids
                .saved_songs
                .iter()
                .find(|s| s.id == song.video_id)
                .and_then(|s| s.set_video_id.clone());
            let ok = set.is_some_and(|set| {
                yt.remove_from_playlist(with_ids.id.trim_start_matches("yt_"), &song.video_id, &set)
                    .inspect_err(|e| log::warn!("remove from playlist: {e}"))
                    .is_ok()
            });
            (ok, with_ids)
        };
        later(move |app, ui| {
            if ok {
                let mut updated = latest.clone();
                updated.saved_songs.retain(|s| s.id != song.video_id);
                save_update(app, ui, updated);
                show_toast(
                    ui,
                    format!("\"{}\" quitada de \"{}\"", song.title, latest.title),
                );
            } else {
                show_toast(
                    ui,
                    format!("YouTube Music no permitió quitar \"{}\"", song.title),
                );
            }
        });
    });
}

/// "Descargar playlist": downloads the missing songs one by one; clicking again cancels.
fn download_all(app: &mut App, ui: &AppWindow) {
    let Some(key) = shown_id(app) else { return };
    let title = ui.get_detail().title.to_string();
    download_songs(app, ui, key, title, detail_songs(app));
}

/// The download button on a Biblioteca playlist card (Kotlin's `PlaylistCard`).
pub fn download_saved(app: &mut App, ui: &AppWindow, id: &str) {
    let Some(p) = app.playlists.as_ref().and_then(|l| l.get(id)).cloned() else {
        return;
    };
    let songs = p.saved_songs.iter().map(crate::saved_to_song).collect();
    download_songs(app, ui, p.id.clone(), p.title.clone(), songs);
}

/// 0 nothing, 1 downloading, 2 every song on this PC: the card's download button.
pub fn card_download_state(app: &App, p: &UserPlaylist) -> i32 {
    if app
        .playlist_download
        .as_ref()
        .is_some_and(|d| d.key == p.id)
    {
        1
    } else if !p.saved_songs.is_empty()
        && p.saved_songs
            .iter()
            .all(|s| crate::offline::is_downloaded(app, &s.id))
    {
        2
    } else {
        0
    }
}

fn download_songs(app: &mut App, ui: &AppWindow, key: String, title: String, songs: Vec<Song>) {
    if app.playlist_download.as_ref().is_some_and(|d| d.key == key) {
        app.playlist_download = None;
        show_toast(ui, "Descarga de lista cancelada".into());
        show_header(app, ui);
        crate::refresh_playlist_cards(app, ui);
        return;
    }
    let pending: VecDeque<Song> = songs
        .into_iter()
        .filter(|s| {
            !s.unavailable
                && !store::is_local(&s.video_id)
                && !crate::offline::is_downloaded(app, &s.video_id)
        })
        .collect();
    if pending.is_empty() {
        show_toast(
            ui,
            format!("Todas las canciones de «{title}» ya están descargadas"),
        );
        return;
    }
    let total = pending.len();
    show_toast(
        ui,
        format!("Descargando lista «{title}» ({total} pendientes)..."),
    );
    app.playlist_download = Some(PlaylistDownload {
        key,
        title,
        pending,
        total,
        ok: 0,
        failed: 0,
    });
    crate::refresh_playlist_cards(app, ui);
    next_download(app, ui);
}

fn next_download(app: &mut App, ui: &AppWindow) {
    let Some(d) = app.playlist_download.as_mut() else {
        return;
    };
    let Some(song) = d.pending.pop_front() else {
        let d = app.playlist_download.take().expect("checked above");
        show_toast(
            ui,
            if d.failed == 0 {
                format!(
                    "¡Lista «{}» descargada con éxito! ({} canciones)",
                    d.title, d.ok
                )
            } else {
                format!(
                    "Descarga de «{}»: {} exitosas, {} omitidas",
                    d.title, d.ok, d.failed
                )
            },
        );
        show_header(app, ui);
        crate::refresh_playlist_cards(app, ui);
        return;
    };
    let n = d.ok + d.failed + 1;
    let key = d.key.clone();
    show_toast(ui, format!("Descargando ({n}/{}): {}", d.total, song.title));
    show_header(app, ui);
    crate::offline::start(
        app,
        ui,
        song,
        Some(Box::new(move |app: &mut App, ui: &AppWindow, ok| {
            let Some(d) = app.playlist_download.as_mut().filter(|d| d.key == key) else {
                return;
            };
            if ok {
                d.ok += 1;
            } else {
                d.failed += 1;
            }
            next_download(app, ui);
        })),
    );
}

/// Whether the song menu offers "Quitar de esta playlist" for the open card.
pub fn can_remove_shown(app: &App) -> bool {
    saved(app).is_some_and(|p| can_remove(app, &p))
}
