//! One function per lyrics source. Each returns the raw lyrics text (LRC, rich sync, Echo word
//! lines or plain) or `None`. Ports of the Kotlin modules in `shared/`.

use crate::clean::clean;
use crate::model::Request;
use crate::ttml;
use base64::Engine;
use serde_json::Value;
use std::sync::{Mutex, mpsc};
use std::thread;

const LRCLIB_AGENT: &str = "EchoMusic Desktop (https://github.com/DODGESITO/echo-music-desktop)";

/// Percent-encodes a query value (spaces as %20, which every provider accepts).
pub(crate) fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub(crate) fn get_text(agent: &ureq::Agent, url: &str, headers: &[(&str, &str)]) -> Option<String> {
    let mut request = agent.get(url);
    for (k, v) in headers {
        request = request.header(*k, *v);
    }
    let mut response = request.call().ok()?;
    if !response.status().is_success() {
        return None;
    }
    response
        .body_mut()
        .with_config()
        .limit(8 * 1024 * 1024)
        .read_to_string()
        .ok()
}

fn get_json(agent: &ureq::Agent, url: &str, headers: &[(&str, &str)]) -> Option<Value> {
    serde_json::from_str(&get_text(agent, url, headers)?).ok()
}

fn non_empty(v: &Value) -> Option<String> {
    v.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

// ---------------------------------------------------------------------------------------------
// YouLy+ (LyricsPlus servers): asks every mirror at once, the first good answer wins.

const YOULY_SERVERS: [&str; 6] = [
    "https://lyricsplus.prjktla.my.id",
    "https://lyricsplus.atomix.one",
    "https://lyricsplus.binimum.org",
    "https://lyricsplus.prjktla.workers.dev",
    "https://lyricsplus-seven.vercel.app",
    "https://lyrics-plus-backend.vercel.app",
];

static YOULY_LAST_GOOD: Mutex<Option<&'static str>> = Mutex::new(None);

pub fn youly_plus(agent: &ureq::Agent, r: &Request) -> Option<String> {
    let mut query = format!(
        "title={}&artist={}&duration={}",
        enc(&r.title),
        enc(&r.artist),
        r.duration_secs
    );
    if let Some(album) = &r.album {
        query.push_str(&format!("&album={}", enc(album)));
    }
    if !r.video_id.is_empty() {
        query.push_str(&format!("&id={}", enc(&r.video_id)));
    }
    let mut servers: Vec<&'static str> = YOULY_SERVERS.to_vec();
    if let Some(good) = *YOULY_LAST_GOOD.lock().unwrap() {
        servers.retain(|s| *s != good);
        servers.insert(0, good);
    }
    let (tx, rx) = mpsc::channel();
    for server in servers.iter().copied() {
        let (tx, agent, url) = (
            tx.clone(),
            agent.clone(),
            format!("{server}/v2/lyrics/get?{query}"),
        );
        thread::spawn(move || {
            let lrc = get_json(&agent, &url, &[]).and_then(|v| youly_lrc(&v));
            let _ = tx.send((server, lrc));
        });
    }
    drop(tx);
    for (server, lrc) in rx {
        if let Some(lrc) = lrc {
            *YOULY_LAST_GOOD.lock().unwrap() = Some(server);
            return Some(lrc);
        }
    }
    None
}

fn youly_lrc(v: &Value) -> Option<String> {
    non_empty(&v["syncedLyrics"])
        .or_else(|| {
            v["lyrics"]
                .as_array()
                .and_then(|items| youly_items_to_lrc(items))
        })
        .or_else(|| non_empty(&v["plainLyrics"]))
}

fn stamp(ms: i64, open: char, close: char) -> String {
    format!(
        "{open}{:02}:{:02}.{:03}{close}",
        ms / 60_000,
        (ms / 1000) % 60,
        ms % 1000
    )
}

/// LyricsPlus items (millisecond times, optional syllables) to rich-sync LRC.
fn youly_items_to_lrc(items: &[Value]) -> Option<String> {
    if items.is_empty() {
        return None;
    }
    let lines: Vec<String> = items
        .iter()
        .map(|item| {
            let line_ms = item["time"].as_i64().unwrap_or(0);
            let syllables = item["syllabus"].as_array().filter(|s| !s.is_empty());
            let background = syllables
                .is_some_and(|s| s.iter().any(|x| x["isBackground"].as_bool() == Some(true)));
            let mut out = stamp(line_ms, '[', ']');
            if background {
                out.push_str("{bg}");
            }
            match syllables {
                Some(syllables) => {
                    let mut word = String::new();
                    let mut word_ms = 0;
                    let flush = |word: &mut String, word_ms: i64, out: &mut String| {
                        let w = word.trim();
                        if !w.is_empty() {
                            out.push_str(&stamp(word_ms, '<', '>'));
                            out.push_str(w);
                            out.push(' ');
                        }
                        word.clear();
                    };
                    for s in syllables {
                        let text = s["text"].as_str().unwrap_or_default();
                        if text.starts_with(' ') {
                            flush(&mut word, word_ms, &mut out);
                        }
                        if word.trim().is_empty() {
                            word_ms = s["time"].as_i64().unwrap_or(0);
                        }
                        word.push_str(text);
                        if text.ends_with(' ') {
                            flush(&mut word, word_ms, &mut out);
                        }
                    }
                    flush(&mut word, word_ms, &mut out);
                    out.trim_end().to_string()
                }
                None => out + item["text"].as_str().unwrap_or_default(),
            }
        })
        .collect();
    Some(lines.join("\n")).filter(|s| !s.trim().is_empty())
}

// ---------------------------------------------------------------------------------------------
// Paxsenix (Apple Music lyrics)

const PAXSENIX: &str = "https://lyrics.paxsenix.org";
const PAXSENIX_HEADERS: [(&str, &str); 1] = [("User-Agent", "echomusic/desktop")];

pub fn paxsenix(agent: &ureq::Agent, r: &Request) -> Option<String> {
    let c = clean(&r.title, &r.artist);
    let mut queries = vec![format!("{} {}", c.title, c.artist), c.title.clone()];
    if let Some(album) = r.album.as_ref().filter(|a| !a.trim().is_empty()) {
        queries.push(format!("{} {} {album}", c.title, c.artist));
    }
    let candidates = queries.iter().find_map(|q| {
        let results = get_json(
            agent,
            &format!("{PAXSENIX}/apple-music/search?q={}", enc(q)),
            &PAXSENIX_HEADERS,
        )?;
        let scored = score_paxsenix(results.as_array()?, r);
        (!scored.is_empty()).then_some(scored)
    })?;
    let ids: Vec<String> = candidates.into_iter().take(5).collect();
    let answers: Vec<Option<String>> = thread::scope(|scope| {
        let jobs: Vec<_> = ids
            .iter()
            .map(|id| scope.spawn(move || paxsenix_lyrics(agent, id)))
            .collect();
        jobs.into_iter().map(|j| j.join().ok().flatten()).collect()
    });
    let has_words = |l: &String| l.contains('<') && l.contains('>');
    answers
        .iter()
        .flatten()
        .find(|l| has_words(l))
        .or_else(|| answers.iter().flatten().next())
        .cloned()
}

/// Search results sorted best first (duration, title and artist match), ids only.
fn score_paxsenix(results: &[Value], r: &Request) -> Vec<String> {
    let c = clean(&r.title, &r.artist);
    let strip = |s: &str| {
        let mut out = String::new();
        let mut depth = 0;
        for ch in s.chars() {
            match ch {
                '(' | '[' => depth += 1,
                ')' | ']' if depth > 0 => depth -= 1,
                _ if depth == 0 => out.push(ch),
                _ => {}
            }
        }
        out.trim().to_lowercase()
    };
    let title = strip(&c.title);
    let artist = c.artist.to_lowercase();
    let want_mixed = r.title.to_lowercase().contains("mixed");
    let want_remix = r.title.to_lowercase().contains("remix");
    let mut scored: Vec<(f64, String)> = results
        .iter()
        .filter_map(|res| {
            let id = res["id"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| res["id"].as_i64().map(|n| n.to_string()))?;
            let name = res["trackName"]
                .as_str()
                .or(res["songName"].as_str())
                .unwrap_or_default();
            let res_artist = res["artistName"]
                .as_str()
                .unwrap_or_default()
                .to_lowercase();
            let mut score = 0.0;
            if let Some(d) = res["duration"].as_i64() {
                let diff = (d - i64::from(r.duration_secs) * 1000).abs();
                score += match diff {
                    0..=2000 => 100.0,
                    2001..=5000 => 50.0,
                    5001..=10000 => 10.0,
                    _ => -50.0,
                };
            }
            let name_clean = strip(name);
            if name_clean == title {
                score += 80.0;
            } else if !title.is_empty()
                && (name_clean.contains(&title) || title.contains(&name_clean))
            {
                score += 40.0;
            }
            let lower = name.to_lowercase();
            if lower.contains("mixed") && !want_mixed {
                score -= 60.0;
            }
            if lower.contains("remix") && !want_remix {
                score -= 40.0;
            }
            if !artist.is_empty() && res_artist.contains(&artist) {
                score += 50.0;
            } else if artist
                .split_whitespace()
                .filter(|w| w.len() > 2)
                .any(|w| res_artist.contains(w))
            {
                score += 25.0;
            }
            (score > 0.0).then_some((score, id))
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.into_iter().take(10).map(|(_, id)| id).collect()
}

fn paxsenix_lyrics(agent: &ureq::Agent, id: &str) -> Option<String> {
    let v = get_json(
        agent,
        &format!("{PAXSENIX}/apple-music/lyrics?id={}", enc(id)),
        &PAXSENIX_HEADERS,
    )?;
    if let Some(lrc) = non_empty(&v["ttmlContent"]).and_then(|t| ttml::to_lrc(&t)) {
        return Some(lrc);
    }
    if let Some(s) = non_empty(&v["elrcMultiPerson"])
        .or_else(|| non_empty(&v["elrc"]))
        .or_else(|| non_empty(&v["plain"]))
    {
        return Some(s);
    }
    let content = v["content"].as_array().filter(|c| !c.is_empty())?;
    let words_of =
        |line: &Value| -> Vec<Value> { line["text"].as_array().cloned().unwrap_or_default() };
    let joined = |words: &[Value]| {
        words
            .iter()
            .filter_map(|w| w["text"].as_str())
            .collect::<Vec<_>>()
            .join(" ")
    };
    if v["type"].as_str() != Some("Syllable") {
        let plain: Vec<String> = content
            .iter()
            .map(|l| joined(&words_of(l)))
            .filter(|t| !t.trim().is_empty())
            .collect();
        return Some(plain.join("\n")).filter(|s| !s.is_empty());
    }
    let mut out = String::new();
    for line in content {
        let words = words_of(line);
        let text = joined(&words);
        if text.trim().is_empty() {
            continue;
        }
        let ms = line["timestamp"].as_i64().unwrap_or(0);
        let marker = if line["background"].as_bool() == Some(true) {
            "{bg}"
        } else if line["oppositeTurn"].as_bool() == Some(true) {
            "{agent:v2}"
        } else {
            "{agent:v1}"
        };
        out.push_str(&format!(
            "[{:02}:{:02}.{:02}]{marker}{text}\n",
            ms / 60_000,
            (ms / 1000) % 60,
            (ms % 1000) / 10
        ));
        let data: Vec<String> = words
            .iter()
            .map(|w| {
                format!(
                    "{}:{}:{}",
                    w["text"].as_str().unwrap_or_default(),
                    w["timestamp"].as_f64().unwrap_or(0.0) / 1000.0,
                    w["endtime"].as_f64().unwrap_or(0.0) / 1000.0
                )
            })
            .collect();
        if !data.is_empty() {
            out.push_str(&format!("<{}>\n", data.join("|")));
        }
    }
    Some(out).filter(|s| !s.is_empty())
}

// ---------------------------------------------------------------------------------------------
// BetterLyrics (TTML)

pub fn better_lyrics(agent: &ureq::Agent, r: &Request) -> Option<String> {
    let mut url = format!(
        "https://lyrics-api.boidu.dev/getLyrics?s={}&a={}",
        enc(&r.title),
        enc(&r.artist)
    );
    if r.duration_secs > 0 {
        url.push_str(&format!("&d={}", r.duration_secs));
    }
    if let Some(album) = r.album.as_ref().filter(|a| !a.trim().is_empty()) {
        url.push_str(&format!("&al={}", enc(album)));
    }
    let v = get_json(agent, &url, &[])?;
    ttml::to_lrc(&non_empty(&v["ttml"])?)
}

// ---------------------------------------------------------------------------------------------
// SimpMusic (by YouTube video id)

pub fn simp_music(agent: &ureq::Agent, r: &Request) -> Option<String> {
    if r.video_id.is_empty() {
        return None;
    }
    let headers = [
        ("Accept", "application/json"),
        ("User-Agent", "SimpMusicLyrics/1.0"),
    ];
    let tracks = [
        "https://api-lyrics.simpmusic.org/v1/",
        "https://vivi-yt-music-server.onrender.com/v1/",
    ]
    .iter()
    .find_map(|base| get_json(agent, &format!("{base}{}", enc(&r.video_id)), &headers))?;
    if tracks["type"].as_str() != Some("success") {
        return None;
    }
    let duration = i64::from(r.duration_secs);
    let diff = |t: &Value| (t["durationSeconds"].as_i64().unwrap_or(0) - duration).abs();
    let best = tracks["data"]
        .as_array()?
        .iter()
        .filter(|t| duration <= 0 || diff(t) <= 10)
        .min_by_key(|t| if duration > 0 { diff(t) } else { 0 })?;
    non_empty(&best["richSyncLyrics"])
        .or_else(|| non_empty(&best["syncedLyrics"]))
        .or_else(|| non_empty(&best["plainLyric"]))
}

// ---------------------------------------------------------------------------------------------
// LRCLIB

pub fn lrclib(agent: &ureq::Agent, r: &Request) -> Option<String> {
    let c = clean(&r.title, &r.artist);
    let headers = [("User-Agent", LRCLIB_AGENT)];
    let search = |params: &[(&str, &str)]| -> Vec<Value> {
        let query: Vec<String> = params
            .iter()
            .map(|(k, v)| format!("{k}={}", enc(v)))
            .collect();
        get_json(
            agent,
            &format!("https://lrclib.net/api/search?{}", query.join("&")),
            &headers,
        )
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter(|t| {
            non_empty(&t["syncedLyrics"]).is_some() || non_empty(&t["plainLyrics"]).is_some()
        })
        .collect()
    };
    let album = r.album.clone().unwrap_or_default();
    let with_album = |mut p: Vec<(&'static str, String)>| {
        if !album.is_empty() {
            p.push(("album_name", album.clone()));
        }
        p
    };
    let attempts: Vec<Vec<(&str, String)>> = vec![
        with_album(vec![
            ("track_name", c.title.clone()),
            ("artist_name", c.primary_artist.clone()),
        ]),
        with_album(vec![
            ("track_name", c.title.clone()),
            ("artist_name", c.artist.clone()),
        ]),
        vec![("track_name", c.title.clone())],
        vec![("q", format!("{} {}", c.artist, c.title))],
        vec![("q", c.title.clone())],
        vec![
            ("track_name", r.title.trim().to_string()),
            ("artist_name", r.artist.trim().to_string()),
        ],
    ];
    let mut tracks = Vec::new();
    let mut tried: Vec<Vec<(&str, String)>> = Vec::new();
    for attempt in attempts {
        if tried.contains(&attempt) {
            continue;
        }
        let params: Vec<(&str, &str)> = attempt.iter().map(|(k, v)| (*k, v.as_str())).collect();
        tracks = search(&params);
        if !tracks.is_empty() {
            break;
        }
        tried.push(attempt);
    }
    let best = if r.duration_secs > 0 {
        let diff = |t: &Value| {
            (t["duration"].as_f64().unwrap_or(0.0) as i64 - i64::from(r.duration_secs)).abs()
        };
        tracks
            .iter()
            .filter(|t| non_empty(&t["syncedLyrics"]).is_some())
            .min_by_key(|t| diff(t))
            .filter(|t| diff(t) <= 5)
            .or_else(|| {
                tracks
                    .iter()
                    .min_by_key(|t| diff(t))
                    .filter(|t| diff(t) <= 5)
            })
    } else {
        let score = |t: &Value| {
            let ts = similarity(&c.title, t["trackName"].as_str().unwrap_or_default());
            let ar = similarity(&c.artist, t["artistName"].as_str().unwrap_or_default());
            (ts + ar) / 2.0
        };
        tracks
            .iter()
            .max_by(|a, b| {
                let bonus = |t: &Value| {
                    if non_empty(&t["syncedLyrics"]).is_some() {
                        0.1
                    } else {
                        0.0
                    }
                };
                (score(a) + bonus(a)).total_cmp(&(score(b) + bonus(b)))
            })
            .filter(|t| score(t) > 0.6)
    }?;
    non_empty(&best["syncedLyrics"]).or_else(|| non_empty(&best["plainLyrics"]))
}

fn similarity(a: &str, b: &str) -> f64 {
    let (a, b) = (a.trim().to_lowercase(), b.trim().to_lowercase());
    if a == b {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a.contains(&b) || b.contains(&a) {
        return 0.8;
    }
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (row[j + 1] + 1)
                .min(row[j] + 1)
                .min(prev + usize::from(ca != cb));
            prev = cur;
        }
    }
    1.0 - row[b.len()] as f64 / a.len().max(b.len()) as f64
}

// ---------------------------------------------------------------------------------------------
// KuGou

pub fn kugou(agent: &ureq::Agent, r: &Request) -> Option<String> {
    let title = kugou_title(&r.title);
    let artist = kugou_artist(&r.artist);
    let mut keyword = format!("{title} - {artist}");
    if let Some(album) = r.album.as_ref().filter(|a| !a.trim().is_empty()) {
        keyword.push(' ');
        keyword.push_str(album);
    }
    let duration = i64::from(r.duration_secs);
    let songs = get_json(
        agent,
        &format!(
            "https://mobileservice.kugou.com/api/v3/search/song?version=9108&plat=0&pagesize=8&showtype=0&keyword={}",
            enc(&keyword)
        ),
        &[],
    );
    let by_hash = songs
        .as_ref()
        .and_then(|s| s["data"]["info"].as_array())
        .and_then(|info| {
            info.iter()
                .filter(|s| {
                    duration <= 0 || (s["duration"].as_i64().unwrap_or(0) - duration).abs() <= 8
                })
                .filter_map(|s| s["hash"].as_str())
                .find_map(|hash| {
                    let found = get_json(
                        agent,
                        &format!(
                            "https://lyrics.kugou.com/search?ver=1&man=yes&client=pc&hash={}",
                            enc(hash)
                        ),
                        &[],
                    )?;
                    found["candidates"].as_array()?.first().cloned()
                })
        });
    let candidate = by_hash.or_else(|| {
        let mut url = format!(
            "https://lyrics.kugou.com/search?ver=1&man=yes&client=pc&keyword={}",
            enc(&keyword)
        );
        if duration > 0 {
            url.push_str(&format!("&duration={}", duration * 1000));
        }
        get_json(agent, &url, &[])?["candidates"]
            .as_array()?
            .first()
            .cloned()
    })?;
    let id = candidate["id"]
        .as_i64()
        .map(|n| n.to_string())
        .or_else(|| non_empty(&candidate["id"]))?;
    let key = non_empty(&candidate["accesskey"])?;
    let download = get_json(
        agent,
        &format!(
            "https://lyrics.kugou.com/download?fmt=lrc&charset=utf8&client=pc&ver=1&id={id}&accesskey={}",
            enc(&key)
        ),
        &[],
    )?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(non_empty(&download["content"])?)
        .ok()?;
    Some(kugou_normalize(&String::from_utf8_lossy(&bytes))).filter(|s| !s.is_empty())
}

fn remove_bracketed(s: &str, pairs: &[(char, char)]) -> String {
    // Like the Kotlin greedy regexes: from the first opener to the last closer.
    let mut out = s.to_string();
    for (open, close) in pairs {
        if let (Some(a), Some(b)) = (out.find(*open), out.rfind(*close))
            && a < b
        {
            out.replace_range(a..b + close.len_utf8(), "");
        }
    }
    out
}

fn kugou_title(t: &str) -> String {
    remove_bracketed(
        t,
        &[
            ('(', ')'),
            ('（', '）'),
            ('「', '」'),
            ('『', '』'),
            ('<', '>'),
            ('《', '》'),
            ('〈', '〉'),
            ('＜', '＞'),
        ],
    )
}

fn kugou_artist(a: &str) -> String {
    let a = a
        .replace(", ", "、")
        .replace(" & ", "、")
        .replace('.', "")
        .replace('和', "、");
    remove_bracketed(&a, &[('(', ')'), ('（', '）')])
}

/// Keeps timed lines and drops the credit lines ("作词：…") KuGou adds at the start and end.
fn kugou_normalize(text: &str) -> String {
    let accepted = |l: &str| {
        let b = l.as_bytes();
        b.len() >= 9
            && b[0] == b'['
            && b[1].is_ascii_digit()
            && b[2].is_ascii_digit()
            && b[3] == b':'
            && b[4].is_ascii_digit()
            && b[5].is_ascii_digit()
            && b[6] == b'.'
            && {
                let digits = b[7..].iter().take_while(|c| c.is_ascii_digit()).count();
                (2..=3).contains(&digits) && b.get(7 + digits) == Some(&b']')
            }
    };
    let banned = |l: &str| {
        l.find(']').is_some_and(|at| {
            at > 0 && {
                let rest = &l[at + 1..];
                rest.char_indices()
                    .any(|(i, c)| (c == ':' || c == '：') && i > 0 && i + c.len_utf8() < rest.len())
            }
        })
    };
    let lines: Vec<&str> = text
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| accepted(l))
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    let last = lines.len() - 1;
    let head = (0..=last.min(30))
        .rev()
        .find(|&i| banned(lines[i]))
        .map_or(0, |i| i + 1);
    let tail_start = lines.len() as i64 - 30;
    let tail = if tail_start < 0 {
        0
    } else {
        (0..=(tail_start as usize).min(last))
            .rev()
            .find(|&i| banned(lines[last - i]))
            .map_or(0, |i| i + 1)
    };
    let kept = &lines[head.min(lines.len())..];
    kept[..kept.len().saturating_sub(tail)].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn youly_syllables_become_rich_sync() {
        let items = json!([{ "time": 1000, "syllabus": [
            { "text": "Hel", "time": 1000 }, { "text": "lo ", "time": 1200 }, { "text": "you", "time": 1500 } ] },
            { "time": 3000, "text": "plain" }]);
        let lrc = youly_items_to_lrc(items.as_array().unwrap()).unwrap();
        assert_eq!(
            lrc,
            "[00:01.000]<00:01.000>Hello <00:01.500>you\n[00:03.000]plain"
        );
    }

    #[test]
    fn kugou_drops_credits() {
        let text = "[00:00.00]Song - Artist\n[00:01.00]作词：Someone\n[00:05.00]first line\n[00:09.00]second";
        assert_eq!(
            kugou_normalize(text),
            "[00:05.00]first line\n[00:09.00]second"
        );
    }

    #[test]
    fn similarity_and_encoding() {
        assert_eq!(similarity("Hello", "hello"), 1.0);
        assert!(similarity("Bohemian Rhapsody", "Bohemian Rapsody") > 0.9);
        assert_eq!(enc("a b&c/é"), "a%20b%26c%2F%C3%A9");
    }
}
