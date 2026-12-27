//! The "⋯" menu of every song row and the "add to playlist" window. Port of the Kotlin song
//! menu and `AddToPlaylistModal` (new playlists are local, like there).

use crate::{
    App, AppWindow, Icons, MenuEntry, Target, View, later, load_detail, open_view, play_songs,
    show_library, show_queue, show_toast, song_to_saved,
};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::thread;
use ytmusic::Song;

/// The song the open menu (or the playlist window) is about.
pub struct MenuTarget {
    index: usize,
    song: Song,
}

fn song_at(app: &App, key: &str, index: usize) -> Option<Song> {
    if key == "queue" {
        app.queue.songs().get(index).cloned()
    } else {
        app.lists.get(key)?.get(index).cloned()
    }
}

pub fn open(app: &mut App, ui: &AppWindow, key: &str, index: usize, x: f32, y: f32) {
    let Some(song) = song_at(app, key, index) else {
        return;
    };
    let icons = ui.global::<Icons>();
    let entry = |label: &str, icon: SharedString, action: &str| MenuEntry {
        label: label.into(),
        icon,
        action: action.into(),
    };
    let mut items = Vec::new();
    if !song.unavailable {
        items.push(entry("Reproducir a continuación", icons.get_next(), "next"));
        items.push(entry("Añadir a la cola", icons.get_queue(), "queue"));
        items.push(entry("Iniciar radio", icons.get_radio(), "radio"));
    }
    items.push(entry(
        "Añadir a una playlist…",
        icons.get_library(),
        "playlist",
    ));
    let liked = app
        .library
        .as_ref()
        .is_some_and(|l| l.is_favorite(&song.video_id));
    items.push(if liked {
        entry("Quitar de favoritos", icons.get_favorite(), "like")
    } else {
        entry("Añadir a favoritos", icons.get_favorite_border(), "like")
    });
    if crate::offline::is_downloaded(app, &song.video_id) {
        items.push(entry("Quitar la descarga", icons.get_close(), "undownload"));
    } else if !song.unavailable && !store::is_local(&song.video_id) {
        items.push(entry("Descargar", icons.get_download(), "download"));
    }
    if song.album_id.is_some() {
        items.push(entry("Ir al álbum", icons.get_album(), "album"));
    }
    if song.artist_id.is_some() {
        items.push(entry("Ir al artista", icons.get_person(), "artist"));
    }
    if !store::is_local(&song.video_id) {
        items.push(entry("No me gusta", icons.get_close(), "dislike"));
    }
    if let Some(artist) = song.artists.first()
        && artist != "Artista desconocido"
    {
        items.push(entry(
            &format!("Bloquear a {artist}"),
            icons.get_close(),
            "block-artist",
        ));
    }
    if key == "queue" && app.queue.index() != Some(index) {
        items.push(entry(
            "Quitar de la cola",
            icons.get_close(),
            "remove-queue",
        ));
    }
    if key == "detail" && crate::playlist_edit::can_remove_shown(app) {
        items.push(entry(
            "Quitar de esta playlist",
            icons.get_close(),
            "remove-playlist",
        ));
    }
    ui.set_menu_title(song.title.as_str().into());
    ui.set_menu_items(ModelRc::new(VecModel::from(items)));
    ui.set_menu_x(x);
    ui.set_menu_y(y);
    ui.set_menu_open(true);
    app.menu = Some(MenuTarget { index, song });
}

/// A song row's own buttons (radio, add to playlist, download, like, artist, remove), like the
/// Kotlin `SongListItem` and `PlaylistSongRow`.
pub fn row_action(app: &mut App, ui: &AppWindow, key: &str, index: usize, action: &str) {
    if matches!(action, "up" | "down") {
        crate::playlist_edit::move_song(app, ui, index, action == "up");
        return;
    }
    let Some(song) = song_at(app, key, index) else {
        return;
    };
    let action = match action {
        "remove" => "remove-playlist",
        other => other,
    };
    app.menu = Some(MenuTarget { index, song });
    self::action(app, ui, action);
}

pub fn action(app: &mut App, ui: &AppWindow, action: &str) {
    if let Some(sleep) = action.strip_prefix("sleep:") {
        crate::sound::sleep_action(app, ui, sleep);
        return;
    }
    match action {
        "glow" => {
            app.ambient_glow = !app.ambient_glow;
            ui.set_pb_glow(app.ambient_glow);
            return;
        }
        "lib-new-empty" => {
            app.menu = None;
            app.picker_batch.clear();
            ui.set_picker_song(SharedString::new());
            ui.set_picker_names(ModelRc::default());
            ui.set_picker_open(true);
            return;
        }
        "lib-ai" | "lib-taste" => {
            ui.set_ai_mode(if action == "lib-ai" { 0 } else { 1 });
            return;
        }
        "lib-spotify" => {
            app.menu = None;
            crate::spotify_view::open_import(app, ui);
            return;
        }
        "eq" => {
            app.menu = None;
            crate::sound::show_equalizer(app, ui);
            return;
        }
        "sleep-menu" => {
            let (x, y) = (ui.get_menu_x(), ui.get_menu_y());
            crate::sound::open_sleep_menu(app, ui, x, y);
            return;
        }
        _ => {}
    }
    let Some(target) = app.menu.take() else {
        return;
    };
    let song = target.song.clone();
    match action {
        "next" | "queue" if app.queue.current().is_none() => {
            play_songs(app, ui, vec![song], 0, false);
        }
        "next" => {
            app.queue.insert_next(song);
            show_queue(app, ui);
            show_toast(ui, "Sonará a continuación.".into());
        }
        "queue" => {
            let added = app.queue.append([song]);
            show_queue(app, ui);
            show_toast(
                ui,
                if added > 0 {
                    "Añadida a la cola."
                } else {
                    "Ya está en la cola."
                }
                .into(),
            );
        }
        "radio" => play_songs(app, ui, vec![song], 0, true),
        "download" => crate::offline::download(app, ui, song),
        "dislike" => crate::blocks::dislike(app, ui, &song),
        "block-artist" => {
            if let Some(name) = song.artists.first().cloned() {
                crate::blocks::block_artist(app, ui, song.artist_id.clone(), name);
            }
        }
        "undownload" => crate::offline::remove_download(app, ui, &song.video_id),
        "like" => toggle_favorite(app, ui, &song),
        "album" => {
            if let Some(id) = song.album_id {
                open_view(app, ui, View::Detail(Target::Album(id)), true);
            }
        }
        "artist" => {
            if let Some(id) = song.artist_id {
                open_view(app, ui, View::Detail(Target::Artist(id)), true);
            }
        }
        "remove-queue" => {
            if app.queue.remove(target.index) {
                show_queue(app, ui);
            }
        }
        "remove-playlist" => remove_from_playlist(app, ui, &song),
        "playlist" => {
            open_picker(app, ui, &song);
            app.menu = Some(target);
        }
        _ => {}
    }
}

fn toggle_favorite(app: &mut App, ui: &AppWindow, song: &Song) {
    let Some(library) = app.library.as_mut() else {
        show_toast(
            ui,
            "No se pudo leer tu biblioteca, así que no se guardan cambios.".into(),
        );
        return;
    };
    match library.toggle_favorite(song_to_saved(song)) {
        Ok(liked) => {
            if app
                .queue
                .current()
                .is_some_and(|s| s.video_id == song.video_id)
            {
                ui.set_liked(liked);
            }
            show_toast(
                ui,
                if liked {
                    "Añadida a favoritos."
                } else {
                    "Quitada de favoritos."
                }
                .into(),
            );
            show_library(app, ui);
        }
        Err(e) => {
            log::warn!("favorites: {e}");
            show_toast(ui, "No se pudo guardar el cambio.".into());
        }
    }
}

fn remove_from_playlist(app: &mut App, ui: &AppWindow, song: &Song) {
    crate::playlist_edit::remove_song(app, ui, song);
}

/// Playlists a song can be added to: local ones, and the user's YouTube Music ones when signed in.
fn editable(app: &App) -> Vec<&store::UserPlaylist> {
    let signed_in = app.account.is_some();
    app.playlists
        .as_ref()
        .map(|p| {
            p.list()
                .iter()
                .filter(|p| {
                    p.source_type == "LOCAL" || (signed_in && p.source_type == "YOUTUBE_MUSIC")
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The playlist window for one song (Music Flow's "Añadir").
pub fn add_to_playlist(app: &mut App, ui: &AppWindow, song: Song) {
    open_picker(app, ui, &song);
    app.menu = Some(MenuTarget { index: 0, song });
}

fn open_picker(app: &mut App, ui: &AppWindow, song: &Song) {
    app.picker_batch.clear();
    let playlists = editable(app);
    // Like the Kotlin window: cover, "source • N canciones" and a check if it is already there.
    let rows: Vec<crate::PickerRow> = playlists
        .iter()
        .map(|p| crate::PickerRow {
            title: p.title.as_str().into(),
            subtitle: format!(
                "{} • {}",
                crate::source_name(&p.source_type),
                crate::songs_count(p.saved_songs.len())
            )
            .into(),
            art_url: p
                .cover()
                .map(|u| crate::art::url(u, crate::art::ROW_PX))
                .unwrap_or_default()
                .into(),
            checked: p.saved_songs.iter().any(|s| s.id == song.video_id),
        })
        .collect();
    let ids = playlists.iter().map(|p| p.id.clone()).collect();
    app.picker_ids = ids;
    ui.set_picker_song(format!("{} • {}", song.title, song.artists.join(", ")).into());
    ui.set_picker_names(ModelRc::new(VecModel::from(rows)));
    ui.set_picker_open(true);
}

/// The playlist window for several songs at once (the queue).
fn open_picker_for(app: &mut App, ui: &AppWindow, songs: Vec<Song>) {
    let playlists = editable(app);
    let rows: Vec<crate::PickerRow> = playlists
        .iter()
        .map(|p| crate::PickerRow {
            title: p.title.as_str().into(),
            subtitle: format!(
                "{} • {}",
                crate::source_name(&p.source_type),
                crate::songs_count(p.saved_songs.len())
            )
            .into(),
            art_url: p
                .cover()
                .map(|u| crate::art::url(u, crate::art::ROW_PX))
                .unwrap_or_default()
                .into(),
            checked: false,
        })
        .collect();
    app.picker_ids = playlists.iter().map(|p| p.id.clone()).collect();
    ui.set_picker_song(
        format!("Cola de reproducción • {}", crate::songs_count(songs.len())).into(),
    );
    ui.set_picker_names(ModelRc::new(VecModel::from(rows)));
    app.picker_batch = songs;
    ui.set_picker_open(true);
}

/// Adds every song of the batch that isn't in playlist `id` yet.
fn add_batch(app: &mut App, ui: &AppWindow, id: &str, songs: Vec<Song>) {
    let Some(playlist) = app.playlists.as_ref().and_then(|p| p.get(id)).cloned() else {
        return;
    };
    let mut seen: std::collections::HashSet<String> =
        playlist.saved_songs.iter().map(|s| s.id.clone()).collect();
    let new: Vec<Song> = songs
        .into_iter()
        .filter(|s| seen.insert(s.video_id.clone()))
        .collect();
    if new.is_empty() {
        show_toast(ui, format!("Ya están todas en \"{}\".", playlist.title));
        return;
    }
    if playlist.source_type != "YOUTUBE_MUSIC" {
        save_batch(app, ui, id, &playlist.title, new);
        return;
    }
    show_toast(
        ui,
        format!(
            "Añadiendo {} a \"{}\"…",
            crate::songs_count(new.len()),
            playlist.title
        ),
    );
    let yt = app.yt.clone();
    let id = id.to_string();
    thread::spawn(move || {
        let added: Vec<Song> = new
            .into_iter()
            .filter(|s| {
                yt.add_to_playlist(id.trim_start_matches("yt_"), &s.video_id)
                    .map_err(|e| log::warn!("add to playlist: {e}"))
                    .is_ok()
            })
            .collect();
        later(move |app, ui| {
            if added.is_empty() {
                show_toast(
                    ui,
                    format!(
                        "YouTube Music no permitió editar \"{}\" (¿es una playlist de otra persona?).",
                        playlist.title
                    ),
                );
            } else {
                save_batch(app, ui, &id, &playlist.title, added);
            }
        });
    });
}

fn save_batch(app: &mut App, ui: &AppWindow, id: &str, title: &str, songs: Vec<Song>) {
    let Some(store) = app.playlists.as_mut() else {
        return;
    };
    let count = songs.len();
    for song in &songs {
        if let Err(e) = store.add_song(id, song_to_saved(song)) {
            log::warn!("playlist: {e}");
            show_toast(ui, "No se pudo guardar el cambio.".into());
            return;
        }
    }
    show_toast(
        ui,
        format!("{} añadidas a \"{title}\".", crate::songs_count(count)),
    );
    show_library(app, ui);
    if app.view == View::Detail(Target::Saved(id.to_string())) {
        load_detail(app, ui, Target::Saved(id.to_string()));
    }
}

pub fn pick(app: &mut App, ui: &AppWindow, index: usize) {
    let Some(id) = app.picker_ids.get(index).cloned() else {
        return;
    };
    if !app.picker_batch.is_empty() {
        let songs = std::mem::take(&mut app.picker_batch);
        ui.set_picker_open(false);
        add_batch(app, ui, &id, songs);
        return;
    }
    let Some(target) = app.menu.take() else {
        return;
    };
    ui.set_picker_open(false);
    add_to(app, ui, &id, target.song);
}

fn add_to(app: &mut App, ui: &AppWindow, id: &str, song: Song) {
    let Some(playlist) = app.playlists.as_ref().and_then(|p| p.get(id)).cloned() else {
        return;
    };
    if playlist.saved_songs.iter().any(|s| s.id == song.video_id) {
        show_toast(ui, format!("Ya está en \"{}\".", playlist.title));
        return;
    }
    if playlist.source_type != "YOUTUBE_MUSIC" {
        save_added(app, ui, id, &playlist.title, &song);
        return;
    }
    // YouTube Music playlists change on the account too, so the next sync keeps the song.
    show_toast(ui, format!("Añadiendo a \"{}\"…", playlist.title));
    let yt = app.yt.clone();
    let id = id.to_string();
    thread::spawn(move || {
        let result = yt.add_to_playlist(id.trim_start_matches("yt_"), &song.video_id);
        later(move |app, ui| match result {
            Ok(()) => save_added(app, ui, &id, &playlist.title, &song),
            Err(e) => {
                log::warn!("add to playlist: {e}");
                show_toast(
                    ui,
                    format!(
                        "YouTube Music no permitió editar \"{}\" (¿es una playlist de otra persona?).",
                        playlist.title
                    ),
                );
            }
        });
    });
}

fn save_added(app: &mut App, ui: &AppWindow, id: &str, title: &str, song: &Song) {
    let Some(store) = app.playlists.as_mut() else {
        return;
    };
    match store.add_song(id, song_to_saved(song)) {
        Ok(_) => {
            show_toast(ui, format!("\"{}\" añadida a \"{title}\".", song.title));
            show_library(app, ui);
            if app.view == View::Detail(Target::Saved(id.to_string())) {
                load_detail(app, ui, Target::Saved(id.to_string()));
            }
        }
        Err(e) => {
            log::warn!("playlist: {e}");
            show_toast(ui, "No se pudo guardar el cambio.".into());
        }
    }
}

pub fn create(app: &mut App, ui: &AppWindow, title: &str) {
    if title.trim().is_empty() {
        return;
    }
    // No song: "Playlist vacía" from Biblioteca.
    let target = app.menu.take();
    let author = app
        .account
        .as_ref()
        .map_or("Echo Music".to_string(), |a| a.name.clone());
    let Some(store) = app.playlists.as_mut() else {
        show_toast(
            ui,
            "No se pudieron leer tus playlists, así que no se guardan cambios.".into(),
        );
        return;
    };
    match store.create(title, &author) {
        Ok(id) => {
            ui.set_picker_open(false);
            if !app.picker_batch.is_empty() {
                let songs = std::mem::take(&mut app.picker_batch);
                show_toast(ui, format!("Playlist \"{}\" creada.", title.trim()));
                add_batch(app, ui, &id, songs);
                return;
            }
            let Some(target) = target else {
                show_toast(ui, format!("Playlist \"{}\" creada.", title.trim()));
                show_library(app, ui);
                return;
            };
            let song = target.song;
            if store.add_song(&id, song_to_saved(&song)).is_err() {
                show_toast(ui, "No se pudo guardar el cambio.".into());
            } else {
                show_toast(
                    ui,
                    format!(
                        "Playlist \"{}\" creada con \"{}\".",
                        title.trim(),
                        song.title
                    ),
                );
            }
            show_library(app, ui);
        }
        Err(e) => {
            log::warn!("playlist: {e}");
            show_toast(ui, "No se pudo crear la playlist.".into());
        }
    }
}

/// Actions of the expanded player and the player bar on the song playing ("playlist",
/// "download", "radio", "more", "sleep", "clear-queue", "remove-queue:N").
pub fn now_action(app: &mut App, ui: &AppWindow, action: &str, x: f32, y: f32) {
    if let Some(index) = action.strip_prefix("remove-queue:") {
        if let Ok(index) = index.parse::<usize>()
            && app.queue.remove(index)
        {
            show_queue(app, ui);
        }
        return;
    }
    match action {
        "sleep" => return crate::sound::open_sleep_menu(app, ui, x, y),
        "best-part" => return crate::jump_to_best_part(app, ui),
        "save-queue" => {
            // Kotlin's "Guardar cola en una playlist": the playlist window with the whole queue.
            let songs = app.queue.songs().to_vec();
            if songs.is_empty() {
                return;
            }
            app.menu = None;
            open_picker_for(app, ui, songs);
            return;
        }
        "clear-queue" => {
            // Like the Kotlin queue's trash button: only the song playing stays.
            if let Some(song) = app.queue.current().cloned() {
                app.queue.restore(vec![song], 0);
                show_queue(app, ui);
                show_toast(ui, "Cola vaciada.".into());
            }
            return;
        }
        _ => {}
    }
    let (Some(index), Some(song)) = (app.queue.index(), app.queue.current().cloned()) else {
        return;
    };
    app.menu = Some(MenuTarget { index, song });
    if action == "more" {
        let icons = ui.global::<Icons>();
        let entry = |label: &str, icon: SharedString, action: &str| MenuEntry {
            label: label.into(),
            icon,
            action: action.into(),
        };
        let items = vec![
            entry("Ecualizador", icons.get_equalizer(), "eq"),
            entry("Temporizador de apagado", icons.get_timer(), "sleep-menu"),
            entry(
                "No me gusta (no recomendar)",
                icons.get_thumb_down(),
                "dislike",
            ),
            entry(
                if app.ambient_glow {
                    "Quitar resplandor"
                } else {
                    "Resplandor de la portada"
                },
                icons.get_auto_awesome(),
                "glow",
            ),
        ];
        ui.set_menu_title("Más".into());
        ui.set_menu_items(ModelRc::new(VecModel::from(items)));
        ui.set_menu_x(x);
        ui.set_menu_y(y);
        ui.set_menu_open(true);
        return;
    }
    self::action(app, ui, action);
}

/// The "Nueva" menu of Biblioteca's playlists (Kotlin's new playlist dropdown).
pub fn library_action(_app: &mut App, ui: &AppWindow, action: &str, x: f32, y: f32) {
    if action != "new" {
        return;
    }
    let icons = ui.global::<Icons>();
    let entry = |label: &str, icon: SharedString, action: &str| MenuEntry {
        label: label.into(),
        icon,
        action: action.into(),
    };
    let items = vec![
        entry("Playlist vacía", icons.get_add(), "lib-new-empty"),
        entry("Crear con IA", icons.get_auto_awesome(), "lib-ai"),
        entry("De tus gustos (IA)", icons.get_auto_awesome(), "lib-taste"),
        entry(
            "Importar enlace de Spotify",
            icons.get_download(),
            "lib-spotify",
        ),
    ];
    ui.set_menu_title("Nueva".into());
    ui.set_menu_items(ModelRc::new(VecModel::from(items)));
    ui.set_menu_x(x);
    ui.set_menu_y(y);
    ui.set_menu_open(true);
}
