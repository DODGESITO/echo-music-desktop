//! Songs that play without internet: downloads (YouTube songs saved as `.m4a`) and music
//! files on this PC. Ports of the Kotlin `DesktopDownloadManager`, `DownloadStore` and
//! `LocalMusicLibrary`, with the same files.

use crate::{App, AppWindow, art, later, show_library, show_toast};
use audio::{StreamBuffer, StreamRequest};
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::tag::{Accessor, ItemKey};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, UNIX_EPOCH};
use store::{DownloadedSong, LocalTrack, is_local, local_id};
use ytmusic::Song;

/// Files the player can open.
const AUDIO_EXTENSIONS: [&str; 11] = [
    "mp3", "m4a", "aac", "mp4", "flac", "ogg", "oga", "wav", "aif", "aiff", "alac",
];

/// The file to play for `id` instead of the network, if there is one.
pub fn file_for(app: &App, id: &str) -> Option<PathBuf> {
    if is_local(id) {
        app.local.as_ref()?.path_for(id)
    } else {
        app.downloads.as_ref()?.path_for(id)
    }
}

pub fn is_downloaded(app: &App, id: &str) -> bool {
    app.downloads.as_ref().is_some_and(|d| d.is_downloaded(id))
}

// ---- Downloads ----

/// Called when a download ends, with whether it worked.
pub type Done = Box<dyn FnOnce(&mut App, &AppWindow, bool) + Send>;

/// Saves a song for listening without internet.
pub fn download(app: &mut App, ui: &AppWindow, song: Song) {
    if is_local(&song.video_id) || is_downloaded(app, &song.video_id) {
        show_toast(ui, "Esta canción ya está en tu PC.".into());
        return;
    }
    if app.downloading.contains(&song.video_id) {
        show_toast(ui, "Ya se está descargando.".into());
        return;
    }
    show_toast(ui, format!("Descargando «{}»…", song.title));
    start(app, ui, song, None);
}

/// Downloads a song; `done` (when given) is told the result instead of showing a message.
pub fn start(app: &mut App, ui: &AppWindow, song: Song, done: Option<Done>) {
    let Some(target) = app.downloads.as_ref().map(|d| d.target(&song.video_id)) else {
        show_toast(ui, "No se pudo leer la lista de descargas.".into());
        if let Some(done) = done {
            done(app, ui, false);
        }
        return;
    };
    if !app.downloading.insert(song.video_id.clone()) {
        if let Some(done) = done {
            done(app, ui, false);
        }
        return;
    }
    crate::marks::refresh(app, ui);
    let (yt, agent) = (app.yt.clone(), app.agent.clone());
    thread::spawn(move || {
        let result = (|| -> Result<u64, String> {
            let stream = yt
                .resolve_audio(&song.video_id, Default::default(), |_, _| {})
                .map_err(|e| e.to_string())?;
            if let Some(folder) = target.parent() {
                std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
            }
            let buffer = StreamBuffer::start(
                agent,
                StreamRequest {
                    url: stream.url,
                    headers: stream.headers,
                    content_length: stream.content_length,
                    duration: stream.duration,
                    start_at: None,
                },
            );
            buffer.save_to(&target).map_err(|e| e.to_string())
        })();
        later(move |app, ui| {
            app.downloading.remove(&song.video_id);
            let size = match result {
                Ok(size) => size,
                Err(error) => {
                    log::warn!("download {}: {error}", song.video_id);
                    match done {
                        Some(done) => done(app, ui, false),
                        None => show_toast(ui, format!("No se pudo descargar «{}».", song.title)),
                    }
                    crate::marks::refresh(app, ui);
                    return;
                }
            };
            let record = DownloadedSong {
                id: song.video_id.clone(),
                title: song.title.clone(),
                artist: song.artists_text(),
                thumbnail: song.thumbnail.clone().unwrap_or_default(),
                duration: song.duration.map(|d| d.as_secs()),
                file_path: target.to_string_lossy().into_owned(),
                file_size_bytes: size,
                downloaded_at: store::now_millis(),
                other: Default::default(),
            };
            if let Some(downloads) = app.downloads.as_mut()
                && let Err(e) = downloads.add(record)
            {
                log::warn!("downloads: {e}");
            }
            refresh_tab(app, ui);
            match done {
                Some(done) => done(app, ui, true),
                None => show_toast(ui, format!("Descargada: «{}».", song.title)),
            }
        });
    });
}

pub fn remove_download(app: &mut App, ui: &AppWindow, id: &str) {
    let Some(downloads) = app.downloads.as_mut() else {
        return;
    };
    match downloads.remove(id) {
        Ok(()) => show_toast(ui, "Descarga eliminada.".into()),
        Err(e) => show_toast(ui, format!("No se pudo borrar el archivo: {e}")),
    }
    refresh_tab(app, ui);
}

pub fn downloaded_songs(app: &App) -> Vec<Song> {
    app.downloads
        .as_ref()
        .map(|d| d.songs())
        .unwrap_or_default()
        .iter()
        .map(|s| Song {
            video_id: s.id.clone(),
            title: s.title.clone(),
            artists: s
                .artist
                .split(", ")
                .filter(|a| !a.is_empty())
                .map(String::from)
                .collect(),
            thumbnail: Some(s.thumbnail.clone()).filter(|t| !t.is_empty()),
            duration: s.duration.filter(|d| *d > 0).map(Duration::from_secs),
            ..Song::default()
        })
        .collect()
}

/// "12 canciones · 85 MB".
pub fn downloads_summary(app: &App) -> String {
    let Some(downloads) = app.downloads.as_ref() else {
        return String::new();
    };
    let count = downloads.songs().len();
    let mb = downloads.total_bytes() as f64 / (1024.0 * 1024.0);
    let size = if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{mb:.0} MB")
    };
    let pending = app.downloading.len();
    let mut text = format!("{} · {size}", crate::songs_count(count));
    if pending > 0 {
        text.push_str(&format!(" · descargando {pending}"));
    }
    text
}

// ---- Music on this PC ----

pub fn local_songs(app: &App) -> Vec<Song> {
    app.local
        .as_ref()
        .map(|l| l.tracks())
        .unwrap_or_default()
        .iter()
        .map(|t| Song {
            video_id: t.id(),
            title: t.title.clone(),
            artists: if t.artist.is_empty() {
                vec!["Artista desconocido".into()]
            } else {
                t.artist.split(", ").map(String::from).collect()
            },
            album: Some(t.album.clone()).filter(|a| !a.is_empty()),
            duration: Some(Duration::from_secs(t.duration_sec)).filter(|d| !d.is_zero()),
            thumbnail: t.artwork_path.as_deref().map(|p| {
                if p.starts_with("http") {
                    p.to_string()
                } else {
                    art::file_url(p)
                }
            }),
            ..Song::default()
        })
        .collect()
}

pub fn add_folder(app: &mut App, ui: &AppWindow, folder: PathBuf) {
    let folder = folder.to_string_lossy().into_owned();
    let mut folders = app.prefs.local_music_folders();
    if !folders.contains(&folder) {
        folders.push(folder);
        app.prefs.set_local_music_folders(&folders);
        app.prefs_dirty = true;
    }
    scan(app, ui);
}

/// "Quitar carpeta" on a folder chip.
pub fn remove_folder(app: &mut App, ui: &AppWindow, index: usize) {
    let mut folders = app.prefs.local_music_folders();
    if index >= folders.len() {
        return;
    }
    folders.remove(index);
    app.prefs.set_local_music_folders(&folders);
    app.prefs_dirty = true;
    scan(app, ui);
}

/// The user's Music folder, for "Usar mi carpeta Música" (like Kotlin: home\Music).
pub fn music_dir() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join("Music")).filter(|d| d.is_dir())
}

/// The folder chips, the scan counter and the song count of En este PC.
pub fn show_local(app: &App, ui: &AppWindow) {
    let names: Vec<slint::SharedString> = app
        .prefs
        .local_music_folders()
        .iter()
        .map(|f| {
            let path = Path::new(f);
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| f.clone())
                .into()
        })
        .collect();
    ui.set_local_folder_names(slint::ModelRc::new(slint::VecModel::from(names)));
    ui.set_local_music_dir(music_dir().is_some());
    ui.set_local_total(app.local.as_ref().map_or(0, |l| l.tracks().len()) as i32);
    if !app.scanning {
        ui.set_local_scan_count(-1);
    }
}

/// Kotlin's search box: title, artist or album containing the text.
pub fn filter_local(songs: Vec<Song>, query: &str) -> Vec<Song> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return songs;
    }
    songs
        .into_iter()
        .filter(|s| {
            s.title.to_lowercase().contains(&q)
                || s.artists.join(", ").to_lowercase().contains(&q)
                || s.album
                    .as_deref()
                    .is_some_and(|a| a.to_lowercase().contains(&q))
        })
        .collect()
}

/// "Aleatorio": the shown songs in a random order.
pub fn shuffle_play(app: &mut App, ui: &AppWindow) {
    let Some(mut songs) = app.lists.get("library").cloned() else {
        return;
    };
    if songs.is_empty() {
        return;
    }
    let mut seed = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0x9E37_79B9, |d| d.as_nanos() as u64)
        | 1;
    for i in (1..songs.len()).rev() {
        // xorshift64
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        songs.swap(i, (seed % (i as u64 + 1)) as usize);
    }
    app.lists.insert("local-shuffled".into(), songs);
    crate::play_list(app, ui, "local-shuffled", 0);
}

/// Looks for music in the chosen folders again (only changed files are read again).
pub fn scan(app: &mut App, ui: &AppWindow) {
    scan_folders_now(app, ui, true);
}

/// On start, like the Kotlin app: finds new files without a message.
pub fn scan_on_start(app: &mut App, ui: &AppWindow) {
    if !app.prefs.local_music_folders().is_empty() {
        scan_folders_now(app, ui, false);
    }
}

fn scan_folders_now(app: &mut App, ui: &AppWindow, announce: bool) {
    if app.scanning {
        return;
    }
    if app.local.is_none() {
        return;
    }
    app.scanning = true;
    ui.set_local_scan_count(0);
    refresh_tab(app, ui);
    let Some(local) = app.local.as_ref() else {
        return;
    };
    let folders: Vec<PathBuf> = app
        .prefs
        .local_music_folders()
        .into_iter()
        .map(PathBuf::from)
        .collect();
    let known: HashMap<String, LocalTrack> =
        local.tracks().into_iter().map(|t| (t.id(), t)).collect();
    let artwork_dir = local.artwork_dir.clone();
    // Downloads are already in "Descargas".
    let skip = app.downloads.as_ref().map(|d| d.folder().to_path_buf());
    let songs = known_songs(app);
    thread::spawn(move || {
        let progress = |n: usize| later(move |_, ui| ui.set_local_scan_count(n as i32));
        let mut tracks = scan_folders(&folders, &known, &artwork_dir, skip.as_deref(), &progress);
        for track in &mut tracks {
            name_youtube_file(track, &songs);
        }
        later(move |app, ui| {
            app.scanning = false;
            ui.set_local_scan_count(-1);
            let count = tracks.len();
            if let Some(local) = app.local.as_mut()
                && let Err(e) = local.replace(tracks)
            {
                log::warn!("local library: {e}");
            }
            name_from_youtube(app);
            if announce && !app.prefs.local_music_folders().is_empty() {
                show_toast(
                    ui,
                    format!("Música en tu PC: {}.", crate::songs_count(count)),
                );
            }
            refresh_tab(app, ui);
        });
    });
}

/// Songs this app knows by video id (favorites, history, downloads): title, artist, cover.
fn known_songs(app: &App) -> HashMap<String, (String, String, String)> {
    let mut songs = HashMap::new();
    if let Some(library) = app.library.as_ref() {
        for s in library.history().iter().chain(library.favorites()) {
            songs.insert(
                s.id.clone(),
                (s.title.clone(), s.artist.clone(), s.thumbnail.clone()),
            );
        }
    }
    if let Some(downloads) = app.downloads.as_ref() {
        for s in downloads.songs() {
            songs.insert(s.id, (s.title, s.artist, s.thumbnail));
        }
    }
    songs
}

/// A file named "<video id>.m4a" whose song is still unknown.
fn is_unnamed_youtube_file(track: &LocalTrack) -> bool {
    let id = track.title.as_bytes();
    id.len() == 11
        && id
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
        && track.artist.is_empty()
}

/// Asks YouTube for the title, artist, album and cover of files named by video id (playlists
/// downloaded from YouTube Music). Once per file: the names are saved in `local_library.json`.
fn name_from_youtube(app: &mut App) {
    if app.naming_files {
        return;
    }
    let pending: Vec<(String, String)> = app
        .local
        .as_ref()
        .map(|l| l.tracks())
        .unwrap_or_default()
        .into_iter()
        .filter(is_unnamed_youtube_file)
        .map(|t| (t.id(), t.title))
        .collect();
    if pending.is_empty() {
        return;
    }
    app.naming_files = true;
    let yt = app.yt.clone();
    thread::spawn(move || {
        let total = pending.len();
        for (n, chunk) in pending.chunks(20).enumerate() {
            let mut found = Vec::new();
            for (local_id, video_id) in chunk {
                match yt.song(video_id) {
                    Ok(Some(song)) => found.push((local_id.clone(), song)),
                    Ok(None) => {}
                    Err(e) => log::warn!("name of {video_id}: {e}"),
                }
                thread::sleep(Duration::from_millis(250));
            }
            let last = (n + 1) * 20 >= total;
            later(move |app, ui| {
                if let Some(local) = app.local.as_mut() {
                    for (id, song) in found {
                        if let Some(track) = local.get_mut(&id) {
                            track.title = song.title.clone();
                            track.artist = song.artists_text();
                            track.album = song.album.clone().unwrap_or_default();
                            if let Some(cover) = song.thumbnail_sized(art::ROW_PX * 2) {
                                track.artwork_path = Some(cover);
                            }
                        }
                    }
                    if let Err(e) = local.save() {
                        log::warn!("local library: {e}");
                    }
                }
                if last {
                    app.naming_files = false;
                }
                refresh_tab(app, ui);
            });
        }
    });
}

/// Files saved by other apps as "<video id>.m4a" with no tags: shows the YouTube cover and,
/// if the song is in the history or favorites, its title and artist.
fn name_youtube_file(track: &mut LocalTrack, songs: &HashMap<String, (String, String, String)>) {
    let id = track.title.as_str();
    if !is_unnamed_youtube_file(track) {
        return;
    }
    let id = id.to_string();
    match songs.get(&id) {
        Some((title, artist, thumbnail)) => {
            track.title = title.clone();
            track.artist = artist.clone();
            if track.artwork_path.is_none() && !thumbnail.is_empty() {
                track.artwork_path = Some(thumbnail.clone());
            }
        }
        None if track.artwork_path.is_none() => {
            track.artwork_path = Some(format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg"));
        }
        None => {}
    }
}

fn scan_folders(
    folders: &[PathBuf],
    known: &HashMap<String, LocalTrack>,
    artwork_dir: &Path,
    skip: Option<&Path>,
    progress: &dyn Fn(usize),
) -> Vec<LocalTrack> {
    let mut found: HashMap<String, LocalTrack> = HashMap::new();
    for folder in folders {
        let walker = walkdir::WalkDir::new(folder)
            .into_iter()
            .filter_entry(|entry| {
                let hidden = entry.file_name().to_string_lossy().starts_with('.');
                let skipped = skip.is_some_and(|s| entry.path() == s);
                entry.depth() == 0 || !(hidden || skipped)
            });
        for entry in walker.flatten() {
            let path = entry.path();
            let playable = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| AUDIO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()));
            if !entry.file_type().is_file() || !playable {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            let size = meta.len();
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as i64);
            let id = local_id(path);
            let track = match known.get(&id) {
                Some(old) if old.size == size && old.last_modified == modified => old.clone(),
                _ => read_track(path, size, modified, artwork_dir),
            };
            found.insert(id, track);
            if found.len().is_multiple_of(20) {
                progress(found.len());
            }
        }
    }
    found.into_values().collect()
}

/// Reads the tags; without them, uses "Artist - Title" from the file name.
fn read_track(path: &Path, size: u64, modified: i64, artwork_dir: &Path) -> LocalTrack {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (name_artist, name_title) = match stem.split_once(" - ") {
        Some((artist, title)) => (artist.trim().to_string(), title.trim().to_string()),
        None => (String::new(), stem.clone()),
    };
    let mut track = LocalTrack {
        path: path.to_string_lossy().into_owned(),
        title: name_title,
        artist: name_artist,
        album: String::new(),
        duration_sec: 0,
        track_number: None,
        artwork_path: None,
        last_modified: modified,
        size,
        other: Default::default(),
    };
    let Ok(file) = lofty::read_from_path(path) else {
        return track;
    };
    track.duration_sec = file.properties().duration().as_secs();
    if let Some(tag) = file.primary_tag().or_else(|| file.first_tag()) {
        let text = |value: Option<std::borrow::Cow<'_, str>>| {
            value
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        if let Some(title) = text(tag.title()) {
            track.title = title;
        }
        if let Some(artist) = text(tag.artist()).or_else(|| {
            tag.get_string(&ItemKey::AlbumArtist)
                .map(|a| a.trim().to_string())
                .filter(|a| !a.is_empty())
        }) {
            track.artist = artist;
        }
        track.album = text(tag.album()).unwrap_or_default();
        track.track_number = tag.track();
        if let Some(picture) = tag.pictures().first() {
            let name = format!(
                "{}.img",
                local_id(path).trim_start_matches(store::LOCAL_PREFIX)
            );
            let target = artwork_dir.join(name);
            let same =
                std::fs::metadata(&target).is_ok_and(|m| m.len() == picture.data().len() as u64);
            if same
                || (std::fs::create_dir_all(artwork_dir).is_ok()
                    && std::fs::write(&target, picture.data()).is_ok())
            {
                track.artwork_path = Some(target.to_string_lossy().into_owned());
            }
        }
    }
    track
}

/// Shows the Biblioteca tab again if it is one of these lists.
fn refresh_tab(app: &mut App, ui: &AppWindow) {
    if ui.get_page() == crate::Page::Library && matches!(ui.get_library_tab(), 3 | 4) {
        show_library(app, ui);
    }
}
