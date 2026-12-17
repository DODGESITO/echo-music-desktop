//! AI playlists (port of the Kotlin `recommend/AiPlaylists.kt`), with the user's own AI key (the
//! one for lyrics translation): the AI suggests "title – artist" pairs and each one is looked up
//! on YouTube Music. Three ways: from an idea, from your taste, and changing a playlist.

use crate::{
    App, AppWindow, Target, View, later, load_detail, open_view, saved_to_song, song_to_saved,
};
use lyrics::translate::{self, Service};
use serde_json::{Value, json};
use std::sync::Arc;
use std::thread;
use ytmusic::{Song, YtMusic};

const CREATE: i32 = 0;
const TASTE: i32 = 1;
const MODIFY: i32 = 2;
const TASTE_TITLE: &str = "De tus gustos · Echo Music";

struct Idea {
    title: String,
    artist: String,
}

fn ideas(list: &Value) -> Vec<Idea> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| {
            let title = o["title"].as_str()?.trim().to_string();
            let artist = o["artist"].as_str().unwrap_or_default().trim().to_string();
            (!title.is_empty()).then_some(Idea { title, artist })
        })
        .collect()
}

/// Each idea → the first song found on YouTube Music.
fn resolve(yt: &YtMusic, ideas: &[Idea], log: &dyn Fn(String)) -> Result<Vec<Song>, String> {
    let mut found: Vec<Song> = Vec::new();
    for (i, idea) in ideas.iter().enumerate() {
        log(format!(
            "Buscando {}/{}: {} - {}",
            i + 1,
            ideas.len(),
            idea.title,
            idea.artist
        ));
        if let Ok(songs) = yt.search_songs(&format!("{} {}", idea.title, idea.artist))
            && let Some(song) = songs.into_iter().find(|s| !s.unavailable)
            && !found.iter().any(|f| f.video_id == song.video_id)
        {
            found.push(song);
        }
    }
    if found.is_empty() {
        return Err("No se encontró ninguna de las canciones sugeridas.".into());
    }
    Ok(found)
}

fn read(answer: &str) -> Result<Value, String> {
    translate::parse_json(answer).ok_or_else(|| {
        "La IA respondió algo que no se pudo leer. Prueba otra vez u otro modelo.".into()
    })
}

/// What a finished task changes in the app.
enum Outcome {
    Created {
        title: String,
        songs: Vec<Song>,
    },
    Taste(Vec<Song>),
    Modified {
        id: String,
        remove: Vec<usize>,
        add: Vec<Song>,
    },
}

/// The "Crear" button of the AI window.
pub fn start(app: &mut App, ui: &AppWindow, mode: i32, text: String, count: i32) {
    if ui.get_ai_running() {
        return;
    }
    let settings = app.prefs.translation();
    let service = Service::from_id(&settings.provider);
    ui.set_ai_error("".into());
    ui.set_ai_log("".into());
    let text = text.trim().to_string();
    if mode == CREATE && text.is_empty() {
        ui.set_ai_error("Escribe qué quieres escuchar.".into());
        return;
    }
    if mode == MODIFY && text.is_empty() {
        ui.set_ai_error(
            "Escribe qué cambiar (por ejemplo: quita las tristes y añade éxitos de los 90).".into(),
        );
        return;
    }
    // The songs the AI works from.
    let (playlist_id, current): (String, Vec<Song>) = match (&app.view, mode) {
        (View::Detail(Target::Saved(id)), MODIFY) => (
            id.clone(),
            app.playlists
                .as_ref()
                .and_then(|p| p.get(id))
                .map(|p| p.saved_songs.iter().map(saved_to_song).collect())
                .unwrap_or_default(),
        ),
        (_, MODIFY) => return,
        _ => (String::new(), Vec::new()),
    };
    let taste: Vec<Song> = if mode == TASTE {
        let mut taste: Vec<Song> = app
            .stats
            .as_ref()
            .map(|s| s.summary(crate::scrobble::date_days_ago).top_songs)
            .unwrap_or_default()
            .into_iter()
            .take(20)
            .map(|(r, _)| Song {
                video_id: r.song_id,
                title: r.title,
                artists: vec![r.artist],
                ..Song::default()
            })
            .collect();
        if let Some(library) = &app.library {
            for s in library.favorites().iter().take(20) {
                if !taste.iter().any(|t| t.video_id == s.id) {
                    taste.push(saved_to_song(s));
                }
            }
        }
        if taste.is_empty() {
            ui.set_ai_error(
                "Todavía no hay suficiente historial. Escucha y marca algunas canciones con Me gusta.".into(),
            );
            return;
        }
        taste
    } else {
        Vec::new()
    };
    ui.set_ai_running(true);
    ui.set_ai_log("Preparando…".into());
    let yt = app.yt.clone();
    thread::spawn(move || {
        let log = |line: String| later(move |_, ui| ui.set_ai_log(line.into()));
        let s = translate::Settings {
            service,
            api_key: &settings.api_key,
            language: &settings.language,
            model: &settings.model,
            base_url: &settings.base_url,
        };
        let result = run(
            &yt,
            &s,
            mode,
            &text,
            count,
            &playlist_id,
            &current,
            &taste,
            &log,
        );
        later(move |app, ui| {
            ui.set_ai_running(false);
            match result {
                Ok(outcome) => finish(app, ui, outcome),
                Err(e) => {
                    ui.set_ai_log("".into());
                    ui.set_ai_error(e.into());
                }
            }
        });
    });
}

#[allow(clippy::too_many_arguments)]
fn run(
    yt: &Arc<YtMusic>,
    s: &translate::Settings,
    mode: i32,
    text: &str,
    count: i32,
    playlist_id: &str,
    current: &[Song],
    taste: &[Song],
    log: &dyn Fn(String),
) -> Result<Outcome, String> {
    match mode {
        CREATE => {
            let count = count.clamp(5, 50);
            let system = format!(
                "You are a highly accurate music curator and historian. The user will ask for an AI playlist.\n\
You must output ONLY a valid JSON object with a creative playlist name (in the same language as the user's request) and a list of exactly {count} songs.\n\n\
CRITICAL RULES:\n1. YOU MUST VERIFY THE RELEASE YEAR, MOVIE, AND ARTIST for EVERY SINGLE TRACK.\n\
2. Include songs that EXACTLY match the user's prompt.\n\
3. You MUST output ONLY raw JSON. Do NOT include markdown formatting (like ```json), explanations, or conversational text.\n\n\
Example format:\n{{\n  \"name\": \"Creative Playlist Name\",\n  \"songs\": [\n    {{\"title\": \"Song Name\", \"artist\": \"Artist Name\"}}\n  ]\n}}"
            );
            log("Pidiendo ideas a la IA…".into());
            let answer = translate::ask(
                s,
                Some(&system),
                &format!("Mood: {text}\nDesired playlist length: {count}"),
            )?;
            log("Leyendo la respuesta…".into());
            let value = read(&answer)?;
            let title = value["name"]
                .as_str()
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .unwrap_or("Playlist con IA")
                .to_string();
            let list = ideas(&value["songs"]);
            if list.is_empty() {
                return Err("La IA no devolvió canciones.".into());
            }
            Ok(Outcome::Created {
                title,
                songs: resolve(yt, &list, log)?,
            })
        }
        TASTE => {
            log("Analizando lo que escuchas…".into());
            let list: Vec<String> = taste
                .iter()
                .take(30)
                .map(|s| format!("{} by {}", s.title, s.artists_text()))
                .collect();
            let prompt = format!(
                "Based on the following list of songs the user likes:\n{}\n\nPlease recommend 20 similar but different songs.\n\
CRITICAL RULES:\n1. You MUST output ONLY a valid JSON array of objects.\n2. Do NOT include any markdown formatting (like ```json).\n\
3. Do NOT include any conversational text or explanations. Just the raw JSON array.\n\n\
Example format:\n[\n  {{\"title\": \"Song Name\", \"artist\": \"Artist Name\"}}\n]",
                list.join("\n")
            );
            log("Pidiendo recomendaciones a la IA…".into());
            let answer = translate::ask(s, None, &prompt)?;
            log("Leyendo la respuesta…".into());
            let songs: Vec<Song> = resolve(yt, &ideas(&read(&answer)?), log)?
                .into_iter()
                .filter(|s| !taste.iter().any(|t| t.video_id == s.video_id))
                .collect();
            Ok(Outcome::Taste(songs))
        }
        _ => {
            let system = "You are a highly accurate and strict music historian. The user wants to modify an existing playlist based on a specific prompt.\n\
The current playlist is given as a JSON array of objects with \"id\", \"title\" and \"artist\".\n\
You must output ONLY a valid JSON object containing exactly two arrays: \"remove_ids\" (list of ids to remove) and \"additions\" (list of objects with \"title\" and \"artist\").\n\n\
CRITICAL RULES:\n1. YOU MUST VERIFY THE RELEASE YEAR, MOVIE, AND ARTIST for EVERY SINGLE TRACK you add or remove.\n\
2. Only remove songs that match the user's removal instruction.\n\
3. For additions, ONLY include songs that match the user's addition instruction.\n\
4. You MUST output ONLY raw JSON. Do NOT include any markdown formatting (like ```json), explanations, or conversational text.\n\n\
Example format:\n{\n  \"remove_ids\": [3, 7],\n  \"additions\": [{\"title\": \"Song Name\", \"artist\": \"Artist Name\"}]\n}";
            let playlist: Vec<Value> = current
                .iter()
                .enumerate()
                .map(|(i, s)| json!({ "id": i, "title": s.title, "artist": s.artists_text() }))
                .collect();
            log("Pidiendo los cambios a la IA…".into());
            let answer = translate::ask(
                s,
                Some(system),
                &format!("Playlist: {}\nInstruction: {text}", Value::from(playlist)),
            )?;
            log("Leyendo la respuesta…".into());
            let value = read(&answer)?;
            let mut remove: Vec<usize> = value["remove_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_u64().map(|n| n as usize))
                .filter(|i| *i < current.len())
                .collect();
            remove.sort_unstable();
            remove.dedup();
            let list = ideas(&value["additions"]);
            let add = if list.is_empty() {
                Vec::new()
            } else {
                resolve(yt, &list, log)?
            };
            let add = add
                .into_iter()
                .filter(|s| {
                    !current
                        .iter()
                        .enumerate()
                        .any(|(i, c)| c.video_id == s.video_id && !remove.contains(&i))
                })
                .collect();
            Ok(Outcome::Modified {
                id: playlist_id.to_string(),
                remove,
                add,
            })
        }
    }
}

fn finish(app: &mut App, ui: &AppWindow, outcome: Outcome) {
    let Some(playlists) = app.playlists.as_mut() else {
        ui.set_ai_error("No se pudieron guardar las playlists.".into());
        return;
    };
    let author = "Echo Music";
    let result = match outcome {
        Outcome::Created { title, songs } => {
            let count = songs.len();
            save_new(playlists, &title, author, songs, None).map(|id| {
                (
                    id,
                    format!("Lista \"{title}\" creada con {count} canciones."),
                )
            })
        }
        Outcome::Taste(songs) => {
            let count = songs.len();
            let existing = playlists
                .list()
                .iter()
                .find(|p| p.title == TASTE_TITLE && p.source_type == "LOCAL")
                .map(|p| p.id.clone());
            save_new(playlists, TASTE_TITLE, author, songs, existing)
                .map(|id| (id, format!("{count} canciones nuevas según tus gustos.")))
        }
        Outcome::Modified { id, remove, add } => {
            let Some(mut playlist) = playlists.get(&id).cloned() else {
                ui.set_ai_error("La playlist ya no existe.".into());
                return;
            };
            let removed = remove.len();
            let added = add.len();
            playlist.saved_songs = playlist
                .saved_songs
                .into_iter()
                .enumerate()
                .filter(|(i, _)| !remove.contains(i))
                .map(|(_, s)| s)
                .chain(add.iter().map(song_to_saved))
                .collect();
            playlists
                .save_playlist(playlist)
                .map(|_| (id, format!("Quitadas {removed}, añadidas {added}.")))
        }
    };
    match result {
        Ok((id, message)) => {
            ui.set_ai_mode(-1);
            ui.set_ai_log("".into());
            crate::show_toast(ui, message);
            let view = View::Detail(Target::Saved(id));
            if app.view == view {
                if let View::Detail(target) = view {
                    load_detail(app, ui, target);
                }
            } else {
                open_view(app, ui, view, true);
            }
        }
        Err(e) => ui.set_ai_error(format!("No se pudo guardar la playlist: {e}").into()),
    }
}

/// Creates (or, with `existing`, fills) a playlist of this PC with `songs`.
fn save_new(
    playlists: &mut store::Playlists,
    title: &str,
    author: &str,
    songs: Vec<Song>,
    existing: Option<String>,
) -> std::io::Result<String> {
    let id = match existing {
        Some(id) => id,
        None => playlists.create(title, author)?,
    };
    if let Some(mut playlist) = playlists.get(&id).cloned() {
        playlist.thumbnail_url = songs.first().and_then(|s| s.thumbnail.clone());
        playlist.saved_songs = songs.iter().map(song_to_saved).collect();
        playlists.save_playlist(playlist)?;
    }
    Ok(id)
}
