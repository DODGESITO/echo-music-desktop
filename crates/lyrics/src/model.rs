/// One word (or syllable group) of a word-synced line. Times in milliseconds.
#[derive(Clone, Debug, PartialEq)]
pub struct LyricWord {
    pub text: String,
    pub start_ms: i64,
    pub end_ms: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LyricLine {
    /// Start of the line, or -1 for unsynced lyrics.
    pub time_ms: i64,
    pub text: String,
    pub words: Vec<LyricWord>,
    /// Background vocals / ad-libs (shown smaller).
    pub background: bool,
    /// Singer id for duets ("v1", "v2"), when the provider gives it.
    pub agent: Option<String>,
}

impl LyricLine {
    pub(crate) fn plain(text: &str) -> Self {
        LyricLine {
            time_ms: -1,
            text: text.to_string(),
            words: Vec::new(),
            background: false,
            agent: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lyrics {
    pub synced: bool,
    pub lines: Vec<LyricLine>,
    pub provider: Provider,
}

impl Lyrics {
    pub fn has_word_sync(&self) -> bool {
        self.lines.iter().any(|l| !l.words.is_empty())
    }

    /// Index of the line sung at `position_ms` (the last line that has started).
    pub fn line_at(&self, position_ms: i64) -> Option<usize> {
        if !self.synced {
            return None;
        }
        let started = self.lines.partition_point(|l| l.time_ms <= position_ms);
        started.checked_sub(1)
    }
}

/// Lyrics sources, in the same default priority as the phone app.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Provider {
    YoulyPlus,
    Paxsenix,
    BetterLyrics,
    SimpMusic,
    Lrclib,
    KuGou,
    YouTube,
}

impl Provider {
    pub const ALL: [Provider; 7] = [
        Provider::YoulyPlus,
        Provider::Paxsenix,
        Provider::BetterLyrics,
        Provider::SimpMusic,
        Provider::Lrclib,
        Provider::KuGou,
        Provider::YouTube,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Provider::YoulyPlus => "YouLy+",
            Provider::Paxsenix => "Paxsenix",
            Provider::BetterLyrics => "BetterLyrics",
            Provider::SimpMusic => "SimpMusic",
            Provider::Lrclib => "LRCLIB",
            Provider::KuGou => "KuGou",
            Provider::YouTube => "YouTube Music",
        }
    }
}

/// The song to look up.
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    /// Song length in seconds, or 0 when unknown.
    pub duration_secs: u32,
}

impl Request {
    pub(crate) fn cache_key(&self) -> String {
        if self.video_id.is_empty() {
            format!("{}|{}", self.title, self.artist)
        } else {
            self.video_id.clone()
        }
    }
}
