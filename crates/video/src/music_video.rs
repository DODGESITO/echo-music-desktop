//! Video mode: finds the song's official music video and keeps it in a small cache
//! (`%TEMP%\\echomusic-video`, last 6), as a plain MP4 Windows can seek in.

use crate::download;
use crate::remux;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use ytmusic::{Song, YtMusic};

const KEEP_FILES: usize = 6;
const MAX_HEIGHT: u64 = 480;

/// Song id → video id ("" = it has none), for this session.
static KNOWN: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

fn dir() -> PathBuf {
    let dir = std::env::temp_dir().join("echomusic-video");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn file_for(video_id: &str) -> PathBuf {
    dir().join(format!("{video_id}.mp4"))
}

fn known(song_id: &str) -> Option<String> {
    KNOWN.lock().unwrap().as_ref()?.get(song_id).cloned()
}

fn remember(song_id: &str, video_id: &str) {
    KNOWN
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(song_id.to_string(), video_id.to_string());
}

/// Why there is no video, to tell the user.
pub enum NoVideo {
    NotFound,
    Failed(String),
}

/// The video file of `song`, downloading it if needed. Progress goes 0..1.
pub fn prepare(
    yt: &YtMusic,
    agent: &ureq::Agent,
    song: &Song,
    progress: impl Fn(f32) + Sync,
) -> Result<PathBuf, NoVideo> {
    let candidates = match known(&song.video_id) {
        Some(id) if id.is_empty() => return Err(NoVideo::NotFound),
        Some(id) => vec![id],
        None if song.video => vec![song.video_id.clone()],
        None => official_video_ids(yt, &song.title, &song.artists.join(", ")),
    };
    let mut error = None;
    for id in candidates.iter().take(3) {
        match get(yt, agent, id, &progress) {
            Ok(path) => {
                remember(&song.video_id, id);
                return Ok(path);
            }
            Err(e) => {
                log::warn!("video {id}: {e}");
                error = Some(e);
            }
        }
    }
    match error {
        Some(e) => Err(NoVideo::Failed(e)),
        None => {
            remember(&song.video_id, "");
            Err(NoVideo::NotFound)
        }
    }
}

fn get(
    yt: &YtMusic,
    agent: &ureq::Agent,
    video_id: &str,
    progress: &(impl Fn(f32) + Sync),
) -> Result<PathBuf, String> {
    let file = file_for(video_id);
    if file.metadata().is_ok_and(|m| m.len() > 0) {
        return Ok(file);
    }
    let stream = yt
        .video_stream(video_id, MAX_HEIGHT)
        .map_err(|e| e.to_string())?;
    let raw = dir().join(format!("{video_id}.download"));
    download::to_file(agent, &stream.url, &stream.headers, &raw, progress)?;
    let data = std::fs::read(&raw).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&raw);
    let data = if remux::is_fragmented(&data) {
        remux::remux(&data)?
    } else {
        data
    };
    std::fs::write(&file, data).map_err(|e| e.to_string())?;
    trim_cache();
    Ok(file)
}

fn trim_cache() {
    let Ok(entries) = std::fs::read_dir(dir()) else {
        return;
    };
    let mut files: Vec<_> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "mp4"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    for (_, path) in files.into_iter().skip(KEEP_FILES) {
        let _ = std::fs::remove_file(path);
    }
}

// ---- official video search (same rules as the phone and Kotlin apps) ----

const NEGATIVE: &[&str] = &[
    "mashup",
    "mash up",
    "mash-up",
    "remix",
    "dj",
    "chillout",
    "slowed",
    "reverb",
    "speed up",
    "sped up",
    "nightcore",
    "bass boosted",
    "lofi",
    "lo-fi",
    "8d audio",
    "8d",
    "status",
    "short",
    "shorts",
    "tiktok",
    "reels",
    "cover",
    "reaction",
    "review",
    "bts",
    "behind the scenes",
    "making of",
    "teaser",
    "trailer",
    "promo",
    "karaoke",
    "instrumental",
    "lyrics",
    "lyric video",
    "lyrics video",
    "full audio",
    "audio only",
    "jukebox",
    "live performance",
    "concert",
    "unplugged",
    "acoustic",
    "dance cover",
    "choreography",
    "fan edit",
    "edit",
    "whatsapp status",
    "scene",
    "scenes",
    "dialogue",
    "movie scene",
    "episode",
    "audio",
    "visualizer",
    "visualiser",
    "visual",
    "official art track",
    "topic",
    "static",
    "testo",
    "letra",
    "paroles",
    "en vivo",
];

/// Removes "(…)", "[…]" and anything after " - ", "|" or "/".
pub fn clean_title(title: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in title.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            '-' | '|' | '/' if depth == 0 => break,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn keywords(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(' ')
        .map(|w| {
            w.chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
        })
        .filter(|w| w.chars().count() > 2)
        .collect()
}

/// Official video candidates, best first.
fn official_video_ids(yt: &YtMusic, title: &str, artist: &str) -> Vec<String> {
    let clean = clean_title(title);
    let main_artist = clean_title(artist.split([',', '&', '/', ';']).next().unwrap_or(artist));
    let queries = [
        format!("\"{clean}\" {main_artist} official music video"),
        format!("\"{clean}\" {main_artist} official video"),
        format!("{clean} {main_artist} video oficial"),
        format!("{clean} {main_artist}"),
    ];
    for query in queries {
        let Ok(items) = yt.search_videos(&query) else {
            continue;
        };
        let ranked = rank(&clean, &main_artist, &items);
        if !ranked.is_empty() {
            return ranked;
        }
    }
    Vec::new()
}

pub fn rank(clean: &str, artist: &str, items: &[(Song, bool)]) -> Vec<String> {
    let title_words = keywords(clean);
    let artist_words = keywords(artist);
    let lower = clean.to_lowercase();
    let mut scored: Vec<(String, i32)> = items
        .iter()
        .filter_map(|(item, official)| {
            let t = item.title.to_lowercase();
            let has = |word: &str| contains_word(&t, word);
            if NEGATIVE.iter().any(|n| has(n) && !contains_word(&lower, n)) {
                return None;
            }
            let exact = t.contains(&lower);
            let matched = title_words
                .iter()
                .filter(|w| t.contains(w.as_str()))
                .count();
            let title_ok = exact
                || title_words.is_empty()
                || if title_words.len() <= 2 {
                    matched == title_words.len()
                } else {
                    matched as f32 / title_words.len() as f32 >= 0.75
                };
            if !title_ok {
                return None;
            }
            let artists: Vec<String> = item.artists.iter().map(|a| a.to_lowercase()).collect();
            let by_artist = artist_words.is_empty()
                || artists
                    .iter()
                    .any(|a| artist_words.iter().any(|w| a.contains(w.as_str())));
            if !official && !by_artist {
                return None;
            }
            let mut score = if exact { 50 } else { matched as i32 * 15 };
            if *official {
                score += 100;
            }
            if by_artist {
                score += 40;
            }
            score += if [
                "official music video",
                "official video",
                "official mv",
                "video oficial",
                "videoclip oficial",
            ]
            .iter()
            .any(|k| t.contains(k))
            {
                40
            } else if t.contains("music video") || t.contains(" mv") || t.contains("videoclip") {
                20
            } else {
                0
            };
            (score >= 80 && !item.video_id.is_empty()).then(|| (item.video_id.clone(), score))
        })
        .collect();
    scored.sort_by_key(|s| std::cmp::Reverse(s.1));
    let mut seen = Vec::new();
    for (id, _) in scored {
        if !seen.contains(&id) {
            seen.push(id);
        }
    }
    seen
}

/// Like Kotlin's `contains`, but "dj" must not match inside "djavan" and "8d" not inside "18d".
fn contains_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + word.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, title: &str, artist: &str) -> Song {
        Song {
            video_id: id.into(),
            title: title.into(),
            artists: vec![artist.into()],
            ..Default::default()
        }
    }

    #[test]
    fn titles_are_cleaned() {
        assert_eq!(
            clean_title("Despacito (feat. Daddy Yankee) - Remix"),
            "Despacito"
        );
        assert_eq!(clean_title("Tusa [Official Video]"), "Tusa");
    }

    #[test]
    fn official_videos_win_and_covers_are_left_out() {
        let items = vec![
            (item("cover", "Despacito (Cover)", "Someone"), false),
            (item("lyrics", "Despacito - Letra", "Luis Fonsi"), false),
            (
                item(
                    "omv",
                    "Luis Fonsi - Despacito ft. Daddy Yankee",
                    "Luis Fonsi",
                ),
                true,
            ),
            (
                item("ugc", "Despacito official video 4K", "Random channel"),
                false,
            ),
        ];
        assert_eq!(rank("Despacito", "Luis Fonsi", &items), vec!["omv"]);
    }
}
