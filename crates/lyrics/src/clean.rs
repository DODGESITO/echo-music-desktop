//! Cleans YouTube titles and artists for lyrics searches ("Song (Official Video)" → "Song").
//! A smaller port of the Kotlin `MetadataCleaner`.

pub struct Clean {
    pub title: String,
    pub artist: String,
    pub primary_artist: String,
}

const JUNK_WORDS: [&str; 19] = [
    "official music video",
    "official video",
    "official audio",
    "music video",
    "lyric video",
    "lyrics video",
    "official visualizer",
    "visualizer",
    "video",
    "audio",
    "mv",
    "pv",
    "hd",
    "hq",
    "4k",
    "1080p",
    "720p",
    "60fps",
    "uhd",
];
const VERSION_WORDS: [&str; 24] = [
    "remix",
    "flip",
    "bootleg",
    "vip",
    "re-edit",
    "club mix",
    "dub",
    "live",
    "session",
    "unplugged",
    "in concert",
    "acoustic",
    "orchestral",
    "symphonic",
    "remaster",
    "remastered",
    "deluxe",
    "anniversary",
    "instrumental",
    "karaoke",
    "cover",
    "edit",
    "extended",
    "slowed",
];
const ARTIST_SEPARATORS: [&str; 10] = [
    " & ",
    ", ",
    " feat. ",
    " feat ",
    " ft. ",
    " ft ",
    " featuring ",
    " and ",
    " x ",
    " X ",
];

pub fn clean(title: &str, artist: &str) -> Clean {
    let mut title = sanitize(title);
    let mut artist = sanitize(artist);
    if let Some((left, right)) = title.split_once(" - ")
        && !right.trim().is_empty()
        && !is_junk_or_version(right)
        && (artist.is_empty()
            || contains_ci(left, &artist)
            || contains_ci(&artist, left)
            || contains_ci(&artist, "topic")
            || contains_ci(&artist, "vevo"))
    {
        artist = left.trim().to_string();
        title = right.trim().to_string();
    }
    let title = normalize(&strip_tags(&title));
    let artist = scrub_channel(&artist);
    let primary_artist = split_artists(&artist)
        .into_iter()
        .next()
        .unwrap_or_default();
    Clean {
        title,
        artist: if artist.is_empty() {
            primary_artist.clone()
        } else {
            artist
        },
        primary_artist,
    }
}

fn sanitize(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace(['‘', '’', '´', '`'], "'")
        .replace(['“', '”'], "\"")
        .chars()
        // Emoji and other symbols.
        .filter(|c| !matches!(*c as u32, 0x2600..=0x27BF | 0x1F000..=0x1FAFF | 0xFE0F))
        .collect::<String>()
        .trim()
        .to_string()
}

fn contains_ci(hay: &str, needle: &str) -> bool {
    !needle.is_empty() && hay.to_lowercase().contains(&needle.to_lowercase())
}

/// True when `word` appears in `text` as a whole word (case-insensitive).
fn has_word(text: &str, word: &str) -> bool {
    let text = text.to_lowercase();
    let mut from = 0;
    while let Some(at) = text[from..].find(word) {
        let start = from + at;
        let end = start + word.len();
        let before = text[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let after = text[end..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric());
        if before && after {
            return true;
        }
        from = start + word.len().max(1);
    }
    false
}

fn is_junk(text: &str) -> bool {
    JUNK_WORDS.iter().any(|w| has_word(text, w))
        || ["official", "lyrics", "lyric"]
            .iter()
            .any(|w| has_word(text, w))
}

fn is_version(text: &str) -> bool {
    VERSION_WORDS.iter().any(|w| has_word(text, w))
}

/// True when the right side of "A - B" is only a tag ("Official Video", "(Live)"), not a title.
fn is_junk_or_version(text: &str) -> bool {
    let t = text.trim();
    let lower = t.to_lowercase();
    t.starts_with(['(', '[', '【', '「'])
        || normalize(&strip_tags(t)).is_empty()
        || JUNK_WORDS.contains(&lower.as_str())
        || VERSION_WORDS.contains(&lower.as_str())
}

/// Drops `(feat. X)`, `[Official Video]`, `(Remastered 2011)`, `| extra`, `#tags` and inline feats.
fn strip_tags(title: &str) -> String {
    let mut t = title.to_string();
    for sep in [" | ", " // ", "|"] {
        if let Some(at) = t.find(sep)
            && is_junk(&t[at..])
        {
            t.truncate(at);
        }
    }
    t = t
        .split_whitespace()
        .filter(|w| !(w.starts_with('#') && w.len() > 1))
        .collect::<Vec<_>>()
        .join(" ");
    let pairs = [('(', ')'), ('[', ']'), ('【', '】'), ('「', '」')];
    let mut out = String::new();
    let mut rest = t.as_str();
    'outer: while !rest.is_empty() {
        for (open, close) in pairs {
            if rest.starts_with(open)
                && let Some(len) = rest[open.len_utf8()..].find(close)
            {
                let inner = &rest[open.len_utf8()..open.len_utf8() + len];
                let lower = inner.trim().to_lowercase();
                let drop = lower.starts_with("feat")
                    || lower.starts_with("ft.")
                    || lower.starts_with("ft ")
                    || is_junk(inner)
                    || is_version(inner);
                if drop {
                    out.push(' ');
                    rest = &rest[open.len_utf8() + len + close.len_utf8()..];
                    continue 'outer;
                }
            }
        }
        let c = rest.chars().next().unwrap();
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    // Inline " feat. X" up to the end.
    let lower = out.to_lowercase();
    for key in [" feat. ", " feat ", " ft. ", " ft ", " featuring "] {
        if let Some(at) = lower.find(key) {
            out.truncate(at);
            break;
        }
    }
    // " - Official Video" style tails.
    if let Some(at) = out.rfind(" - ")
        && is_junk(&out[at..])
    {
        out.truncate(at);
    }
    out
}

fn normalize(t: &str) -> String {
    t.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches(['-', '–', '—', '|', '/'])
        .trim()
        .to_string()
}

fn strip_suffix_ci<'a>(s: &'a str, suffix: &str) -> Option<&'a str> {
    let at = s.len().checked_sub(suffix.len())?;
    (s.is_char_boundary(at) && s[at..].eq_ignore_ascii_case(suffix)).then(|| &s[..at])
}

fn scrub_channel(artist: &str) -> String {
    let mut a = artist.trim();
    for suffix in [" - Topic", "- Topic", " Records", " Official"] {
        if let Some(rest) = strip_suffix_ci(a, suffix) {
            a = rest;
            break;
        }
    }
    if let Some(rest) = strip_suffix_ci(a, "VEVO").filter(|r| !r.is_empty()) {
        return split_camel_case(rest.trim());
    }
    a.trim().to_string()
}

/// "DaddyYankee" → "Daddy Yankee" (VEVO channel names).
fn split_camel_case(text: &str) -> String {
    if text.contains(' ') {
        return text.to_string();
    }
    let mut out = String::new();
    let mut prev_lower = false;
    for c in text.chars() {
        if c.is_uppercase() && prev_lower {
            out.push(' ');
        }
        prev_lower = c.is_lowercase();
        out.push(c);
    }
    out
}

pub fn split_artists(artists: &str) -> Vec<String> {
    let mut tokens = vec![artists.to_string()];
    for sep in ARTIST_SEPARATORS {
        tokens = tokens
            .iter()
            .flat_map(|t| t.split(sep).map(str::to_string).collect::<Vec<_>>())
            .collect();
    }
    tokens
        .into_iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_video_junk_and_feats() {
        let c = clean(
            "Daddy Yankee - Gasolina (Official Video) [HD]",
            "DaddyYankeeVEVO",
        );
        assert_eq!(
            (c.title.as_str(), c.artist.as_str()),
            ("Gasolina", "Daddy Yankee")
        );
        let c = clean(
            "Despacito (feat. Daddy Yankee)",
            "Luis Fonsi & Daddy Yankee",
        );
        assert_eq!(c.title, "Despacito");
        assert_eq!(c.primary_artist, "Luis Fonsi");
        let c = clean("Bohemian Rhapsody (Remastered 2011)", "Queen - Topic");
        assert_eq!(
            (c.title.as_str(), c.artist.as_str()),
            ("Bohemian Rhapsody", "Queen")
        );
        // Real parentheses stay.
        assert_eq!(clean("Hoy (Ya me voy)", "Gloria").title, "Hoy (Ya me voy)");
    }
}
