//! Lyrics text formats, port of the Kotlin `LyricsService.parseLyrics`:
//!
//! * Standard LRC: `[mm:ss.xx]text` (several timestamps per line allowed)
//! * Rich sync: `[mm:ss.xx]<mm:ss.xxx>word <mm:ss.xxx>word`
//! * Echo word lines: `[mm:ss.xx]text` followed by `<word:start:end|word:start:end>` (seconds)
//! * Markers: `{agent:v1}` for duets, `{bg}` for background vocals
//! * Anything without timestamps: plain lyrics

use crate::model::{LyricLine, LyricWord, Lyrics, Provider};

const METADATA_TAGS: [&str; 11] = [
    "ti", "ar", "al", "by", "offset", "re", "ve", "length", "au", "la", "id",
];

pub fn parse(raw: &str, provider: Provider) -> Lyrics {
    let text = decode_entities(&unescape(raw));
    let lines: Vec<&str> = text
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.trim().is_empty() && !is_metadata(l.trim()))
        .collect();
    let rich = lines.iter().any(|l| {
        let l = l.trim();
        leading_time(l).is_some_and(|(_, rest)| first_word_time(rest).is_some())
    });
    let mut synced = if rich {
        parse_rich(&lines)
    } else {
        parse_standard(&lines)
    };
    if !synced.is_empty() {
        synced.sort_by_key(|l| l.time_ms);
        return Lyrics {
            synced: true,
            lines: synced,
            provider,
        };
    }
    let plain = lines
        .iter()
        .map(|l| l.trim())
        .filter(|l| !(l.starts_with('<') && l.ends_with('>')))
        .map(LyricLine::plain)
        .collect();
    Lyrics {
        synced: false,
        lines: plain,
        provider,
    }
}

/// Undoes JSON-style escaping some providers leave in the text.
fn unescape(raw: &str) -> String {
    let t = raw.trim();
    let t = t.strip_prefix('"').unwrap_or(t);
    let t = t.strip_suffix('"').unwrap_or(t);
    t.replace("\\\\", "\\")
        .replace("\\n", "\n")
        .replace("\\r", "\r")
        .replace("\\t", "\t")
}

fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest[..rest.len().min(12)].find(';');
        let decoded = end.and_then(|end| {
            let name = &rest[1..end];
            let ch = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ => {
                    let code =
                        if let Some(hex) = name.strip_prefix("#x").or(name.strip_prefix("#X")) {
                            u32::from_str_radix(hex, 16).ok()
                        } else {
                            name.strip_prefix('#').and_then(|d| d.parse().ok())
                        };
                    code.and_then(char::from_u32)
                }
            };
            ch.map(|c| (c, end))
        });
        match decoded {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn is_metadata(line: &str) -> bool {
    let Some(inner) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) else {
        return false;
    };
    inner
        .split_once(':')
        .is_some_and(|(tag, _)| METADATA_TAGS.iter().any(|t| t.eq_ignore_ascii_case(tag)))
}

/// Parses `mm:ss`, `mm:ss.x`, `mm:ss.xx` or `mm:ss.xxx` (1-2 digit minutes).
fn parse_clock(s: &str, need_fraction: bool) -> Option<i64> {
    let (min, rest) = s.split_once(':')?;
    let (sec, frac) = match rest.split_once('.') {
        Some((sec, frac)) => (sec, frac),
        None if need_fraction => return None,
        None => (rest, ""),
    };
    let digits = |t: &str, lo: usize, hi: usize| {
        (lo..=hi).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_digit())
    };
    if !digits(min, 1, 2)
        || !digits(sec, 2, 2)
        || !digits(frac, if need_fraction { 2 } else { 0 }, 3)
    {
        return None;
    }
    let millis = match frac.len() {
        0 => 0,
        1 => frac.parse::<i64>().ok()? * 100,
        2 => frac.parse::<i64>().ok()? * 10,
        _ => frac.parse::<i64>().ok()?,
    };
    Some(min.parse::<i64>().ok()? * 60_000 + sec.parse::<i64>().ok()? * 1000 + millis)
}

/// `[mm:ss.xx]` at the start of `line` (fraction required, as in rich sync).
fn leading_time(line: &str) -> Option<(i64, &str)> {
    let inner_end = line.strip_prefix('[')?.find(']')? + 1;
    let ms = parse_clock(&line[1..inner_end], true)?;
    Some((ms, &line[inner_end + 1..]))
}

/// First `<mm:ss.xx>` tag in `content`.
fn first_word_time(content: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(at) = content[from..].find('<') {
        let start = from + at;
        if let Some(len) = content[start + 1..].find('>')
            && parse_clock(&content[start + 1..start + 1 + len], true).is_some()
        {
            return Some(start);
        }
        from = start + 1;
    }
    None
}

/// Strips `{agent:x}` and a leading `{bg}`.
fn markers(content: &str) -> (String, Option<String>, bool) {
    let mut text = content.to_string();
    let mut agent = None;
    if let Some(at) = text.find("{agent:")
        && let Some(len) = text[at..].find('}')
    {
        agent = Some(text[at + 7..at + len].to_string()).filter(|a| !a.is_empty());
        text.replace_range(at..at + len + 1, "");
    }
    let background = text.starts_with("{bg}");
    if background {
        text.replace_range(..4, "");
    }
    (text, agent, background)
}

fn parse_rich(lines: &[&str]) -> Vec<LyricLine> {
    let starts: Vec<Option<i64>> = lines
        .iter()
        .map(|l| leading_time(l.trim()).map(|t| t.0))
        .collect();
    let mut out = Vec::new();
    for (i, raw) in lines.iter().enumerate() {
        let Some((line_ms, content)) = leading_time(raw.trim()) else {
            continue;
        };
        if content.trim().is_empty() {
            continue;
        }
        let (content, agent, background) = markers(content.trim_start());
        // Split on `<time>` tags: each tag starts a word that runs until the next tag.
        let mut tags: Vec<(i64, usize, usize)> = Vec::new(); // (ms, tag start, text start)
        let mut from = 0;
        while let Some(at) = content[from..].find('<') {
            let start = from + at;
            match content[start + 1..].find('>') {
                Some(len) => match parse_clock(&content[start + 1..start + 1 + len], true) {
                    Some(ms) => {
                        tags.push((ms, start, start + len + 2));
                        from = start + len + 2;
                    }
                    None => from = start + 1,
                },
                None => break,
            }
        }
        let mut plain = String::new();
        let mut cursor = 0;
        for &(_, tag_start, text_start) in &tags {
            plain.push_str(&content[cursor..tag_start]);
            cursor = text_start;
        }
        plain.push_str(&content[cursor..]);
        let mut words = Vec::new();
        for (k, &(ms, _, text_start)) in tags.iter().enumerate() {
            let text_end = tags.get(k + 1).map_or(content.len(), |t| t.1);
            let word = content[text_start..text_end].trim();
            let end = match tags.get(k + 1) {
                Some(next) => next.0,
                None => starts.get(i + 1).copied().flatten().unwrap_or(ms + 500),
            };
            if !word.is_empty() {
                words.push(LyricWord {
                    text: word.to_string(),
                    start_ms: ms,
                    end_ms: end,
                });
            }
        }
        let plain = collapse_spaces(&plain);
        if !plain.is_empty() {
            out.push(LyricLine {
                time_ms: line_ms,
                text: plain,
                words,
                background,
                agent,
            });
        }
    }
    out
}

fn collapse_spaces(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_standard(lines: &[&str]) -> Vec<LyricLine> {
    let mut out = Vec::new();
    for (i, raw) in lines.iter().enumerate() {
        let line = raw.trim();
        if line.starts_with('<') && line.ends_with('>') {
            continue;
        }
        let words = lines
            .get(i + 1)
            .map(|n| n.trim())
            .filter(|n| n.starts_with('<') && n.ends_with('>'))
            .map(|n| parse_word_line(&n[1..n.len() - 1]))
            .unwrap_or_default();
        // One or more `[mm:ss(.xx)]` stamps, then the text.
        let mut times = Vec::new();
        let mut rest = line;
        while let Some(after) = rest.strip_prefix('[') {
            let Some(end) = after.find(']') else { break };
            let Some(ms) = parse_clock(&after[..end], false) else {
                break;
            };
            times.push(ms);
            rest = after[end + 1..]
                .strip_prefix(' ')
                .unwrap_or(&after[end + 1..]);
        }
        if times.is_empty() {
            continue;
        }
        let (text, agent, background) = markers(rest);
        let text = text.trim().to_string();
        for ms in times {
            out.push(LyricLine {
                time_ms: ms,
                text: text.clone(),
                words: words.clone(),
                background,
                agent: agent.clone(),
            });
        }
    }
    out
}

/// `word:start:end|word:start:end`, times in seconds; words may contain ':'.
fn parse_word_line(data: &str) -> Vec<LyricWord> {
    data.split('|')
        .filter_map(|part| {
            let (rest, end) = part.rsplit_once(':')?;
            let (word, start) = rest.rsplit_once(':')?;
            let start: f64 = start.trim().parse().ok()?;
            let end: f64 = end.trim().parse().ok()?;
            let word = word.trim();
            (!word.is_empty()).then(|| LyricWord {
                text: word.to_string(),
                start_ms: (start * 1000.0) as i64,
                end_ms: (end * 1000.0) as i64,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_lrc_with_repeats_and_metadata() {
        let l = parse(
            "[ar:Someone]\n[00:12.50][01:02.00]Hola &amp; adiós\n[00:05]Intro",
            Provider::Lrclib,
        );
        assert!(l.synced);
        let got: Vec<(i64, &str)> = l
            .lines
            .iter()
            .map(|x| (x.time_ms, x.text.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (5000, "Intro"),
                (12500, "Hola & adiós"),
                (62000, "Hola & adiós")
            ]
        );
        assert_eq!(l.line_at(13000), Some(1));
        assert_eq!(l.line_at(1000), None);
    }

    #[test]
    fn rich_sync_words() {
        let l = parse(
            "[00:01.00]{agent:v2}<00:01.00>Hey <00:01.50>you\n[00:03.00]<00:03.00>next",
            Provider::YoulyPlus,
        );
        let first = &l.lines[0];
        assert_eq!(first.text, "Hey you");
        assert_eq!(first.agent.as_deref(), Some("v2"));
        assert_eq!(
            first.words[1],
            LyricWord {
                text: "you".into(),
                start_ms: 1500,
                end_ms: 3000
            }
        );
    }

    #[test]
    fn echo_word_lines_and_background() {
        let l = parse(
            "[00:10.00]{agent:v1}Hi there\n<Hi:10.0:10.4|there:10.4:11.0>\n[00:11.00]{bg}ooh",
            Provider::BetterLyrics,
        );
        assert_eq!(l.lines.len(), 2);
        assert_eq!(l.lines[0].words.len(), 2);
        assert_eq!(l.lines[0].words[1].start_ms, 10400);
        assert!(l.lines[1].background);
        assert_eq!(l.lines[1].text, "ooh");
    }

    #[test]
    fn plain_text() {
        let l = parse("Line one\nLine two", Provider::YouTube);
        assert!(!l.synced);
        assert_eq!(l.lines.len(), 2);
        assert_eq!(l.line_at(5000), None);
    }
}
