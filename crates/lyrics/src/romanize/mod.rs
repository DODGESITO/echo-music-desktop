//! Latin-letter line under Japanese, Korean, Chinese, Cyrillic, Hindi and Punjabi lyrics.
//! Port of the Kotlin `LyricsTransformService.romanize` and the phone app's `LyricsUtils`.
//!
//! Japanese uses the IPADIC dictionary (built into the program) for kanji readings. It takes
//! some memory, so it is loaded only when a Japanese line first needs it.

mod radicals;
mod tables;

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

type Table = HashMap<&'static str, &'static str>;

fn table(
    cell: &'static OnceLock<Table>,
    pairs: &'static [(&'static str, &'static str)],
) -> &'static Table {
    cell.get_or_init(|| pairs.iter().copied().collect())
}

macro_rules! lookup {
    ($name:ident, $pairs:expr) => {
        fn $name() -> &'static Table {
            static CELL: OnceLock<Table> = OnceLock::new();
            table(&CELL, $pairs)
        }
    };
}

lookup!(kana, tables::KANA);
lookup!(devanagari, tables::DEVANAGARI);
lookup!(gurmukhi, tables::GURMUKHI);
lookup!(cyrillic, tables::CYRILLIC);
lookup!(russian, tables::RUSSIAN);
lookup!(ukrainian, tables::UKRAINIAN);
lookup!(serbian, tables::SERBIAN);
lookup!(bulgarian, tables::BULGARIAN);
lookup!(belarusian, tables::BELARUSIAN);
lookup!(kyrgyz, tables::KYRGYZ);
lookup!(macedonian, tables::MACEDONIAN);
lookup!(hangul_cho, tables::HANGUL_CHO);
lookup!(hangul_jung, tables::HANGUL_JUNG);
lookup!(hangul_jong, tables::HANGUL_JONG);

fn is_kana(c: char) -> bool {
    ('\u{3040}'..='\u{30FF}').contains(&c)
}

fn is_han(c: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&c)
}

fn is_cyrillic(c: char) -> bool {
    ('\u{0400}'..='\u{04FF}').contains(&c)
}

pub fn is_japanese(t: &str) -> bool {
    t.chars().any(|c| is_kana(c) || is_han(c))
}

pub fn is_korean(t: &str) -> bool {
    t.chars().any(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c))
}

/// Han characters with (almost) no kana around them.
pub fn is_chinese(t: &str) -> bool {
    let total = t.chars().count();
    let han = t.chars().filter(|c| is_han(*c)).count();
    let kana = t.chars().filter(|c| is_kana(*c)).count();
    han > 0 && (kana as f64 / total as f64) < 0.1
}

pub fn is_hindi(t: &str) -> bool {
    t.chars().any(|c| ('\u{0900}'..='\u{097F}').contains(&c))
}

pub fn is_punjabi(t: &str) -> bool {
    t.chars().any(|c| ('\u{0A00}'..='\u{0A7F}').contains(&c))
}

fn has_cyrillic(t: &str) -> bool {
    t.chars().any(is_cyrillic)
}

/// True when at least one line could get a romanized line.
pub fn needed(lines: &[String]) -> bool {
    lines.iter().any(|l| {
        is_japanese(l)
            || is_korean(l)
            || is_chinese(l)
            || is_hindi(l)
            || is_punjabi(l)
            || has_cyrillic(l)
    })
}

/// One entry per line: the Latin-letter version, or `None` for lines already in Latin letters.
pub fn romanize(lines: &[String]) -> Vec<Option<String>> {
    let normalized: Vec<String> = lines.iter().map(|l| normalize_radicals(l)).collect();
    let lines = normalized.as_slice();
    let whole = lines.join("\n");
    // Like the phone's default "whole song" mode: decide the Cyrillic language once per song.
    let cyrillic_song = cyrillic_language(&whole).is_some();
    lines
        .iter()
        .map(|line| {
            let out = if is_japanese(line) && !is_chinese(line) {
                japanese(line)
            } else if is_korean(line) {
                Some(korean(line))
            } else if cyrillic_song && has_cyrillic(line) {
                cyrillic_line(line)
            } else if is_chinese(line) {
                Some(chinese(line))
            } else if is_hindi(line) {
                Some(by_table(line, devanagari()))
            } else if is_punjabi(line) {
                Some(punjabi(line))
            } else {
                None
            };
            out.map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty() && s != line.trim())
        })
        .collect()
}

/// "⽇" (Kangxi radical) → "日": they look the same but only the second is in dictionaries.
fn normalize_radicals(text: &str) -> String {
    if !text.chars().any(|c| ('\u{2E80}'..='\u{2FDF}').contains(&c)) {
        return text.to_string();
    }
    text.chars()
        .map(|c| {
            radicals::RADICALS
                .binary_search_by_key(&(c as u32), |(from, _)| *from)
                .ok()
                .and_then(|i| char::from_u32(radicals::RADICALS[i].1))
                .unwrap_or(c)
        })
        .collect()
}

/// Longest match first (two characters, then one), like the Kotlin loops.
fn by_table(text: &str, map: &Table) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if i + 1 < chars.len() {
            let two: String = chars[i..i + 2].iter().collect();
            if let Some(m) = map.get(two.as_str()) {
                out.push_str(m);
                i += 2;
                continue;
            }
        }
        let one = chars[i].to_string();
        out.push_str(map.get(one.as_str()).copied().unwrap_or(&one));
        i += 1;
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Japanese

fn kana_to_romaji(katakana: &str, next: Option<&str>) -> String {
    let chars: Vec<char> = katakana.chars().collect();
    let map = kana();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if i + 1 < chars.len() {
            let two: String = chars[i..i + 2].iter().collect();
            if let Some(m) = map.get(two.as_str()) {
                out.push_str(m);
                i += 2;
                continue;
            }
        }
        if chars[i] == 'ッ' {
            // Small tsu doubles the next consonant (inside this word or the next one).
            let following = chars
                .get(i + 1)
                .copied()
                .or_else(|| next.and_then(|n| n.chars().next()));
            if let Some(c) = following {
                let s = c.to_string();
                let first = map
                    .get(s.as_str())
                    .and_then(|r| r.chars().next())
                    .unwrap_or(c);
                out.extend(first.to_lowercase());
            }
            i += 1;
            continue;
        }
        if let Some(vowel) = small_vowel(chars[i]) {
            // "フェ" → "fe", "ティ" → "ti", "ウィ" → "wi": the small vowel replaces the last one.
            if out == "u"
                || out.ends_with(" u")
                || (out.ends_with('u') && i > 0 && chars[i - 1] == 'ウ')
            {
                out.pop();
                out.push('w');
            } else if out.ends_with(['a', 'i', 'u', 'e', 'o']) {
                out.pop();
            }
            out.push(vowel);
            i += 1;
            continue;
        }
        let one = chars[i].to_string();
        out.push_str(map.get(one.as_str()).copied().unwrap_or(&one));
        i += 1;
    }
    out.to_lowercase()
}

fn small_vowel(c: char) -> Option<char> {
    match c {
        'ァ' | 'ぁ' => Some('a'),
        'ィ' | 'ぃ' => Some('i'),
        'ゥ' | 'ぅ' => Some('u'),
        'ェ' | 'ぇ' => Some('e'),
        'ォ' | 'ぉ' => Some('o'),
        _ => None,
    }
}

fn hiragana_to_katakana(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\u{3041}'..='\u{3096}' => char::from_u32(c as u32 + 0x60).unwrap_or(c),
            _ => c,
        })
        .collect()
}

type Segmenter = lindera::segmenter::Segmenter;

/// Loaded on first use (the dictionary is large); `None` if it could not be read.
fn segmenter() -> Option<&'static Mutex<Segmenter>> {
    static CELL: OnceLock<Option<Mutex<Segmenter>>> = OnceLock::new();
    CELL.get_or_init(|| {
        let dictionary = lindera::dictionary::load_dictionary("embedded://ipadic")
            .map_err(|e| log::warn!("japanese dictionary: {e}"))
            .ok()?;
        Some(Mutex::new(Segmenter::new(
            lindera::mode::Mode::Normal,
            dictionary,
            None,
        )))
    })
    .as_ref()
}

fn japanese(line: &str) -> Option<String> {
    let segmenter = segmenter()?.lock().ok()?;
    let mut tokens = segmenter.segment(Cow::Borrowed(line)).ok()?;
    // IPADIC details: part of speech ×6, base form, reading (katakana), pronunciation.
    let readings: Vec<String> = tokens
        .iter_mut()
        .filter_map(|t| {
            let surface = t.surface.as_ref().to_string();
            if surface.trim().is_empty() {
                return None;
            }
            let details = t.details();
            let reading = details
                .get(7)
                .filter(|r| !r.is_empty() && **r != "*")
                .map(|r| r.to_string());
            Some(reading.unwrap_or_else(|| hiragana_to_katakana(&surface)))
        })
        .collect();
    let words: Vec<String> = readings
        .iter()
        .enumerate()
        .map(|(i, r)| kana_to_romaji(r, readings.get(i + 1).map(String::as_str)))
        .filter(|w| !w.is_empty())
        .collect();
    Some(tidy_punctuation(&words.join(" ")))
}

// ---------------------------------------------------------------------------------------------
// Korean

fn korean(text: &str) -> String {
    let (cho, jung, jong) = (hangul_cho(), hangul_jung(), hangul_jong());
    let mut out = String::new();
    let mut prev_final: Option<String> = None;
    let push_final = |out: &mut String, f: &str| out.push_str(jong.get(f).copied().unwrap_or(f));
    for c in text.chars() {
        if ('\u{AC00}'..='\u{D7A3}').contains(&c) {
            let index = c as u32 - 0xAC00;
            let initial = char::from_u32(0x1100 + index / (21 * 28))
                .unwrap()
                .to_string();
            let medial = char::from_u32(0x1161 + (index % (21 * 28)) / 28)
                .unwrap()
                .to_string();
            let final_index = index % 28;
            if let Some(f) = prev_final.take() {
                // The final consonant changes with the next initial ("ᆨᄂ" → "ng").
                let both = format!("{f}{initial}");
                match jong.get(both.as_str()) {
                    Some(m) => out.push_str(m),
                    None => push_final(&mut out, &f),
                }
            }
            out.push_str(cho.get(initial.as_str()).copied().unwrap_or(&initial));
            out.push_str(jung.get(medial.as_str()).copied().unwrap_or(&medial));
            prev_final = (final_index != 0)
                .then(|| char::from_u32(0x11A7 + final_index).unwrap().to_string());
        } else {
            if let Some(f) = prev_final.take() {
                push_final(&mut out, &f);
            }
            out.push(c);
        }
    }
    if let Some(f) = prev_final {
        push_final(&mut out, &f);
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Chinese

fn chinese(text: &str) -> String {
    use pinyin::ToPinyin;
    let mut out = String::with_capacity(text.len() * 2);
    for c in text.chars() {
        match c.to_pinyin() {
            Some(p) if is_han(c) => {
                out.push_str(p.plain());
                out.push(' ');
            }
            _ => out.push(c),
        }
    }
    tidy_punctuation(&out)
}

/// No space before punctuation ("ni hao ," → "ni hao,").
fn tidy_punctuation(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if ",.!?;:，。！？；：、（）《》〈〉【】『』「」".contains(c) {
            while out.ends_with(char::is_whitespace) {
                out.pop();
            }
        }
        out.push(c);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---------------------------------------------------------------------------------------------
// Punjabi

fn punjabi(text: &str) -> String {
    let map = gurmukhi();
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\u{0A71}' {
            // Addak doubles the next consonant.
            if let Some(next) = chars.get(i + 1)
                && let Some(m) = map.get(next.to_string().as_str())
                && let Some(first) = m.chars().next()
            {
                out.push(first);
            }
            i += 1;
            continue;
        }
        if i + 1 < chars.len() {
            let two: String = chars[i..i + 2].iter().collect();
            if let Some(m) = map.get(two.as_str()) {
                out.push_str(m);
                i += 2;
                continue;
            }
        }
        let one = chars[i].to_string();
        out.push_str(map.get(one.as_str()).copied().unwrap_or(&one));
        i += 1;
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Cyrillic

#[derive(Clone, Copy, PartialEq, Debug)]
enum CyrillicLanguage {
    Russian,
    Ukrainian,
    Serbian,
    Bulgarian,
    Belarusian,
    Kyrgyz,
    Macedonian,
}

/// All Cyrillic letters of `text` belong to the language (and it has at least one).
fn uses_only(text: &str, letters: &[&str], specific: &[&str]) -> bool {
    let known = |c: char| {
        let s = c.to_string();
        letters.contains(&s.as_str()) || specific.contains(&s.as_str())
    };
    text.chars().any(known) && text.chars().all(|c| known(c) || !is_cyrillic(c))
}

fn cyrillic_language(text: &str) -> Option<CyrillicLanguage> {
    use CyrillicLanguage::*;
    let checks: [(CyrillicLanguage, &[&str], &[&str]); 7] = [
        (Russian, tables::RUSSIAN_LETTERS, &[]),
        (
            Ukrainian,
            tables::UKRAINIAN_LETTERS,
            tables::UKRAINIAN_SPECIFIC,
        ),
        (Serbian, tables::SERBIAN_LETTERS, tables::SERBIAN_SPECIFIC),
        (Bulgarian, tables::BULGARIAN_LETTERS, &[]),
        (
            Belarusian,
            tables::BELARUSIAN_LETTERS,
            tables::BELARUSIAN_SPECIFIC,
        ),
        (Kyrgyz, tables::KYRGYZ_LETTERS, tables::KYRGYZ_SPECIFIC),
        (
            Macedonian,
            tables::MACEDONIAN_LETTERS,
            tables::MACEDONIAN_SPECIFIC,
        ),
    ];
    checks
        .into_iter()
        .find(|(_, l, s)| uses_only(text, l, s))
        .map(|(lang, _, _)| lang)
}

fn cyrillic_line(text: &str) -> Option<String> {
    let cyr: Vec<char> = text.chars().filter(|c| is_cyrillic(*c)).collect();
    if cyr.is_empty() || (cyr.len() == 1 && matches!(cyr[0], 'е' | 'Е')) {
        return None;
    }
    let lang = cyrillic_language(text)?;
    let special = match lang {
        CyrillicLanguage::Russian => russian(),
        CyrillicLanguage::Ukrainian => ukrainian(),
        CyrillicLanguage::Serbian => serbian(),
        CyrillicLanguage::Bulgarian => bulgarian(),
        CyrillicLanguage::Belarusian => belarusian(),
        CyrillicLanguage::Kyrgyz => kyrgyz(),
        CyrillicLanguage::Macedonian => macedonian(),
    };
    let general = cyrillic();
    let mut out = String::with_capacity(text.len() * 2);
    // Words and separators (spaces and .,!?;) keep their place.
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if !word.is_empty() {
            out.push_str(&cyrillic_word(word, lang, special, general));
            word.clear();
        }
    };
    for c in text.chars() {
        if c.is_whitespace() || ".,!?;".contains(c) {
            flush(&mut word, &mut out);
            out.push(c);
        } else {
            word.push(c);
        }
    }
    flush(&mut word, &mut out);
    Some(out)
}

fn cyrillic_word(word: &str, lang: CyrillicLanguage, special: &Table, general: &Table) -> String {
    let chars: Vec<char> = word.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let s = c.to_string();
        if lang == CyrillicLanguage::Russian && i + 2 < chars.len() {
            // "-ого"/"-его" endings are said "-ovo"/"-evo".
            let three: String = chars[i..i + 3].iter().collect();
            if let Some(m) = special.get(three.as_str()) {
                out.push_str(m);
                i += 3;
                continue;
            }
        }
        let starts_word = i == 0;
        let after_consonant = i > 0
            && chars[i - 1].is_alphabetic()
            && !"АаЕеЄєИиІіЇїОоУуЮюЯяЫыЭэ".contains(chars[i - 1]);
        let mapped: Cow<str> = match lang {
            CyrillicLanguage::Russian | CyrillicLanguage::Belarusian
                if starts_word && matches!(c, 'е' | 'Е') =>
            {
                Cow::Borrowed(if c == 'е' { "ye" } else { "Ye" })
            }
            CyrillicLanguage::Ukrainian
                if after_consonant && matches!(c, 'Ю' | 'ю' | 'Я' | 'я') =>
            {
                Cow::Borrowed(match c {
                    'Ю' => "Iu",
                    'ю' => "iu",
                    'Я' => "Ia",
                    _ => "ia",
                })
            }
            CyrillicLanguage::Russian => {
                Cow::Borrowed(general.get(s.as_str()).copied().unwrap_or(&s))
            }
            _ => Cow::Borrowed(
                special
                    .get(s.as_str())
                    .or_else(|| general.get(s.as_str()))
                    .copied()
                    .unwrap_or(&s),
            ),
        };
        out.push_str(&mapped);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(line: &str) -> Option<String> {
        romanize(&[line.to_string()]).remove(0)
    }

    #[test]
    fn korean_and_latin() {
        assert_eq!(one("안녕하세요").as_deref(), Some("annyeonghaseyo"));
        assert_eq!(one("Hello"), None);
    }

    #[test]
    fn russian_and_chinese() {
        assert_eq!(one("Привет мир").as_deref(), Some("Privet mir"));
        assert_eq!(one("你好，世界").as_deref(), Some("ni hao，shi jie"));
    }

    #[test]
    fn japanese_with_kanji() {
        let r = one("東京に行った").unwrap();
        assert_eq!(r, "toukyou ni it ta");
        assert_eq!(one("カタカナ").as_deref(), Some("katakana"));
        assert_eq!(one("フェンス").as_deref(), Some("fensu"));
        // Kangxi radicals ⼀⾔ look like 一言.
        assert_eq!(
            one("その\u{2F00}\u{2F94}").as_deref(),
            Some("sono hitokoto")
        );
        assert!(radicals::RADICALS.windows(2).all(|w| w[0].0 < w[1].0));
    }
}
