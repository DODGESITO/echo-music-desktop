//! Canvas files: the animated cover of a song, from a Spotify Canvas URL (looked up by the app
//! with your account) or Apple Music's motion artwork. Kept in `canvas_cache` (≈150 MB, oldest
//! removed first). Port of the Kotlin `CanvasService` and `AppleMusicCanvasProvider`.

use crate::remux;
use base64::Engine;
use serde_json::Value;
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use ytmusic::Song;

const CACHE_LIMIT: u64 = 150 * 1024 * 1024;
const MAX_SIDE: u32 = 768;
const AMP: &str = "https://amp-api.music.apple.com/v1/catalog/us";
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
/// Used when the live token cannot be read from Apple's web player.
const FALLBACK_TOKEN: &str = "eyJ0eXAiOiJKV1QiLCJhbGciOiJFUzI1NiIsImtpZCI6IldlYlBsYXlLaWQifQ.eyJpc3MiOiJBTVBXZWJQbGF5IiwiaWF0IjoxNzkzOTAwNzA4LCJleHAiOjE3OTk5NDg3MDgsInJvb3RfaHR0cHNfb3JpZ2luIjpbImFwcGxlLmNvbSJdfQ.7L-PYJHjO8PpFdhKS-OSkf_snyFvg5cq-JDERUs_N_UcUX9Vk0kf1WLatgDeEvhB_Arg1b5Tl-99G1v6hUwH0A";

/// Songs without a Canvas, this session.
static MISSING: Mutex<Option<HashSet<String>>> = Mutex::new(None);
static TOKEN: Mutex<Option<(String, u64)>> = Mutex::new(None);

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// A playable Canvas file for `song`, or `None` when it has none.
pub fn file_for(
    agent: &ureq::Agent,
    cache: &Path,
    spotify_url: Option<String>,
    song: &Song,
) -> Option<PathBuf> {
    let safe: String = song
        .video_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let file = cache.join(format!("{safe}.mp4"));
    if file.metadata().is_ok_and(|m| m.len() > 0) {
        let _ = std::fs::File::options()
            .append(true)
            .open(&file)
            .and_then(|f| f.set_modified(SystemTime::now()));
        return Some(file);
    }
    if MISSING
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|m| m.contains(&song.video_id))
    {
        return None;
    }
    let artist = song.artists.join(", ");
    let url = spotify_url.or_else(|| apple_url(agent, &song.title, &artist, song.album.as_deref()));
    let bytes = url.and_then(|u| match download(agent, &u) {
        Ok(b) => Some(b),
        Err(e) => {
            log::warn!("canvas {u}: {e}");
            None
        }
    });
    let Some(bytes) = bytes else {
        MISSING
            .lock()
            .unwrap()
            .get_or_insert_with(HashSet::new)
            .insert(song.video_id.clone());
        return None;
    };
    let _ = std::fs::create_dir_all(cache);
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, bytes).ok()?;
    std::fs::rename(&tmp, &file).ok()?;
    trim(cache);
    Some(file)
}

fn get(agent: &ureq::Agent, url: &str, headers: &[(&str, &str)]) -> Result<Vec<u8>, String> {
    let mut request = agent.get(url).header("User-Agent", UA);
    for (k, v) in headers {
        request = request.header(*k, *v);
    }
    let mut response = request.call().map_err(|e| e.to_string())?;
    let mut body = Vec::new();
    response
        .body_mut()
        .with_config()
        .limit(64 * 1024 * 1024)
        .reader()
        .read_to_end(&mut body)
        .map_err(|e| e.to_string())?;
    Ok(body)
}

fn resolve(base: &str, path: &str) -> String {
    if path.starts_with("http") {
        return path.to_string();
    }
    let dir = base.split('?').next().unwrap_or(base);
    match dir.rfind('/') {
        Some(i) => format!("{}/{}", &dir[..i], path),
        None => path.to_string(),
    }
}

/// The Canvas as a plain MP4 (HLS: the best H.264 variant up to 768 px, then remuxed).
fn download(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>, String> {
    if !url.split('?').next().unwrap_or(url).ends_with(".m3u8") {
        let raw = get(agent, url, &[])?;
        return if remux::is_fragmented(&raw) {
            remux::remux(&raw)
        } else {
            Ok(raw)
        };
    }
    let master = String::from_utf8_lossy(&get(agent, url, &[])?).into_owned();
    let lines: Vec<&str> = master.lines().collect();
    let mut best: Option<(u32, &str)> = None;
    for (i, line) in lines.iter().enumerate() {
        if line.starts_with("#EXT-X-STREAM-INF") && line.contains("avc1") {
            let side = line
                .split("RESOLUTION=")
                .nth(1)
                .and_then(|r| r.split('x').next())
                .and_then(|w| w.parse().ok())
                .unwrap_or(0);
            if side <= MAX_SIDE
                && best.is_none_or(|b| side > b.0)
                && let Some(next) = lines.get(i + 1)
            {
                best = Some((side, next.trim()));
            }
        }
    }
    let variant = resolve(url, best.ok_or("sin variante H.264")?.1);
    let media = String::from_utf8_lossy(&get(agent, &variant, &[])?).into_owned();
    // Every segment is a byte range of one fragmented MP4 named in EXT-X-MAP.
    let map = media
        .split("#EXT-X-MAP:URI=\"")
        .nth(1)
        .and_then(|r| r.split('"').next())
        .ok_or("sin EXT-X-MAP")?;
    remux::remux(&get(agent, &resolve(&variant, map), &[])?)
}

fn trim(cache: &Path) {
    let Ok(entries) = std::fs::read_dir(cache) else {
        return;
    };
    let mut files: Vec<_> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "mp4"))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    files.sort();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    for (_, len, path) in files {
        if total <= CACHE_LIMIT {
            break;
        }
        total -= len;
        let _ = std::fs::remove_file(path);
    }
}

// ---- Apple Music motion artwork ----

fn token(agent: &ureq::Agent) -> String {
    if let Some((t, exp)) = TOKEN.lock().unwrap().clone()
        && exp > now_secs() + 300
    {
        return t;
    }
    let fresh = live_token(agent).unwrap_or((FALLBACK_TOKEN.to_string(), now_secs() + 86_400));
    *TOKEN.lock().unwrap() = Some(fresh.clone());
    fresh.0
}

/// The web player's token, read from its script.
fn live_token(agent: &ureq::Agent) -> Option<(String, u64)> {
    let html = get(
        agent,
        "https://music.apple.com/us/browse",
        &[("Accept", "text/html")],
    )
    .ok()?;
    let html = String::from_utf8_lossy(&html);
    let start = html.find("/assets/index")?;
    let end = html[start..].find(['"', '\'', ' '])? + start;
    let script = get(
        agent,
        &format!("https://music.apple.com{}", &html[start..end]),
        &[],
    )
    .ok()?;
    let script = String::from_utf8_lossy(&script);
    let mut best: Option<(String, u64)> = None;
    for (i, _) in script.match_indices("eyJ") {
        let candidate: String = script[i..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            .collect();
        let parts: Vec<&str> = candidate.split('.').collect();
        if parts.len() != 3 {
            continue;
        }
        let Ok(payload) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(parts[1]) else {
            continue;
        };
        let Ok(v) = serde_json::from_slice::<Value>(&payload) else {
            continue;
        };
        let exp = v["exp"].as_u64().unwrap_or(0);
        if v["iss"] == "AMPWebPlay"
            && exp > now_secs() + 300
            && best.as_ref().is_none_or(|b| exp > b.1)
        {
            best = Some((candidate, exp));
        }
    }
    best
}

fn amp(agent: &ureq::Agent, path: &str, query: &[(&str, &str)]) -> Option<Value> {
    let auth = format!("Bearer {}", token(agent));
    let mut request = agent
        .get(&format!("{AMP}{path}"))
        .header("Authorization", &auth)
        .header("Origin", "https://music.apple.com")
        .header("Referer", "https://music.apple.com/")
        .header("User-Agent", UA);
    for (k, v) in query {
        request = request.query(*k, *v);
    }
    match request.call() {
        Ok(mut r) => serde_json::from_str(&r.body_mut().read_to_string().ok()?).ok(),
        Err(ureq::Error::StatusCode(401)) => {
            *TOKEN.lock().unwrap() = None;
            None
        }
        Err(e) => {
            log::info!("Apple Music {path}: {e}");
            None
        }
    }
}

fn blacklisted(text: &str) -> bool {
    let t = text.to_lowercase();
    [
        "playlist",
        "set list",
        "essentials",
        "dj mix",
        "mixed",
        "apple music",
        "today's hits",
        "session",
    ]
    .iter()
    .any(|w| t.contains(w))
}

fn editorial_url(ev: &Value) -> Option<String> {
    let pick = |asset: &Value| {
        ["video", "videoUrl", "hlsUrl", "url"]
            .iter()
            .find_map(|k| asset[*k].as_str().filter(|s| !s.is_empty()))
            .map(str::to_string)
    };
    [
        "motionSquareVideo1x1",
        "motionDetailSquare",
        "motionTallVideo3x4",
        "motionDetailTall",
        "motionDetailRaw",
        "motionDetailStatic",
    ]
    .iter()
    .find_map(|k| pick(&ev[*k]))
    .or_else(|| ev.as_object()?.values().find_map(pick))
}

/// Looks for the album's (then the song's) motion artwork.
fn apple_url(
    agent: &ureq::Agent,
    title: &str,
    artist: &str,
    album: Option<&str>,
) -> Option<String> {
    let song = title
        .split(" (")
        .next()
        .and_then(|t| t.split(" [").next())
        .and_then(|t| t.split(" - ").next())
        .unwrap_or(title)
        .trim();
    let main_artist = artist
        .split([',', '&'])
        .next()
        .and_then(|a| a.split(" feat").next())
        .and_then(|a| a.split(" ft.").next())
        .unwrap_or(artist)
        .trim();
    if let Some(album) = album.filter(|a| !a.is_empty())
        && let Some(url) = search(agent, album, main_artist, Some(album), "albums")
    {
        return Some(url);
    }
    search(agent, song, main_artist, album, "songs")
}

fn search(
    agent: &ureq::Agent,
    term: &str,
    artist: &str,
    album: Option<&str>,
    kind: &str,
) -> Option<String> {
    let lower = |s: &str| s.to_lowercase();
    let mut query = if lower(term).contains(&lower(artist)) {
        term.to_string()
    } else {
        format!("{artist} {term}")
    };
    if let Some(a) = album.filter(|a| !a.is_empty() && !lower(&query).contains(&lower(a))) {
        query = format!("{query} {a}");
    }
    let found = amp(
        agent,
        "/search",
        &[
            ("term", &query),
            ("types", kind),
            ("limit", "10"),
            ("extend", "editorialVideo"),
            ("include", "albums"),
        ],
    )?;
    let items = found["results"][kind]["data"].as_array()?.clone();
    let mut scored: Vec<(i32, Value)> = items
        .into_iter()
        .filter_map(|item| {
            let a = &item["attributes"];
            let name = a["name"].as_str().unwrap_or("");
            let their_artist = a["artistName"].as_str().unwrap_or("");
            let collection = a["collectionName"].as_str().unwrap_or("");
            if blacklisted(name) || blacklisted(collection) {
                return None;
            }
            let (ta, ma) = (lower(their_artist), lower(artist));
            if !(ta.contains(&ma) || ma.contains(&ta)) {
                return None;
            }
            let mut score = if ta == ma { 10 } else { 5 };
            let (n, t) = (lower(name), lower(term));
            score += if n == t {
                15
            } else if n.contains(&t) || t.contains(&n) {
                7
            } else {
                -10
            };
            for word in [
                "deluxe",
                "expanded",
                "remastered",
                "remix",
                "version",
                "edit",
                "mix",
                "bonus",
            ] {
                match (t.contains(word), n.contains(word)) {
                    (true, true) => score += 5,
                    (false, true) => score -= 3,
                    _ => {}
                }
            }
            if let Some(al) = album.filter(|a| !a.is_empty() && !collection.is_empty()) {
                let (c, al) = (lower(collection), lower(al));
                if c == al {
                    score += 20;
                } else if c.contains(&al) || al.contains(&c) {
                    score += 10;
                }
            }
            Some((score, item))
        })
        .collect();
    scored.sort_by_key(|s| std::cmp::Reverse(s.0));
    for (score, item) in scored {
        if score < 12 {
            continue;
        }
        if let Some(url) = editorial_url(&item["attributes"]["editorialVideo"]) {
            return Some(url);
        }
        let album_id = if item["type"] == "songs" {
            item["relationships"]["albums"]["data"][0]["id"]
                .as_str()
                .map(str::to_string)
                .or_else(|| {
                    let url = item["attributes"]["url"].as_str()?;
                    let id = url
                        .split("/album/")
                        .nth(1)?
                        .split('?')
                        .next()?
                        .rsplit('/')
                        .next()?;
                    id.chars()
                        .all(|c| c.is_ascii_digit())
                        .then(|| id.to_string())
                })
        } else {
            item["id"].as_str().map(str::to_string)
        };
        let Some(id) = album_id.filter(|id| !id.starts_with("pl.")) else {
            continue;
        };
        let Some(album) = amp(
            agent,
            &format!("/albums/{id}"),
            &[("extend", "editorialVideo"), ("platform", "web")],
        ) else {
            continue;
        };
        let attrs = &album["data"][0]["attributes"];
        if blacklisted(attrs["name"].as_str().unwrap_or("")) {
            continue;
        }
        if let Some(url) = editorial_url(&attrs["editorialVideo"]) {
            return Some(url);
        }
    }
    None
}
