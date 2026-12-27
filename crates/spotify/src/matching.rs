//! How a Spotify song is found on YouTube Music (Kotlin `SpotifyPlaybackResolver` and
//! `SpotifyMapper`): up to three searches, each result scored by title (45 %), artists (35 %) and
//! length (20 %).

/// A score this high is taken at once.
pub const SURE: f64 = 0.85;
/// After a search, the best so far is taken if it reaches this.
pub const GOOD: f64 = 0.55;
/// Below this, the song is left out.
pub const ENOUGH: f64 = 0.35;

pub struct Wanted {
    title: String,
    artists: Vec<String>,
    duration_ms: u64,
    norm_title: String,
    norm_artists: String,
}

impl Wanted {
    pub fn new(title: &str, artists: &[String], duration_ms: u64) -> Self {
        Wanted {
            title: title.trim().to_string(),
            artists: artists.to_vec(),
            duration_ms,
            norm_title: normalize(title),
            norm_artists: normalize(&artists.join(" ")),
        }
    }

    /// Searches to try in order: "artist title", "title artist", "title".
    pub fn queries(&self) -> Vec<String> {
        let first = self.artists.first().map(|a| a.trim()).unwrap_or("");
        let mut out: Vec<String> = Vec::new();
        for q in [
            format!("{first} {}", self.title),
            format!("{} {first}", self.title),
            self.title.clone(),
        ] {
            let q = q.trim().to_string();
            if !q.is_empty() && !out.contains(&q) {
                out.push(q);
            }
        }
        out
    }

    /// 0–1, or `None` when the title or the artist is too different to be the same song.
    pub fn score(&self, title: &str, artists: &str, duration_secs: Option<u64>) -> Option<f64> {
        let title = normalize(title);
        let artists = normalize(artists);
        if title_similarity(&self.norm_title, &title) < 0.25 || !self.artist_fits(&artists, &title)
        {
            return None;
        }
        let title_score = dice(&self.norm_title, &title);
        let artist_score = dice(&self.norm_artists, &artists);
        let length = match duration_secs {
            Some(secs) if self.duration_ms > 0 => match (self.duration_ms / 1000).abs_diff(secs) {
                0..=2 => 1.0,
                3..=5 => 0.8,
                6..=10 => 0.5,
                11..=30 => 0.2,
                _ => 0.0,
            },
            _ => 0.5,
        };
        Some(title_score * 0.45 + artist_score * 0.35 + length * 0.20)
    }

    /// Whether the result is by one of the wanted artists. Without this, a song with the same
    /// title and length by someone else scored 0.65 and was taken. A result without artists must
    /// name one in its title ("Artist - Song").
    fn artist_fits(&self, artists: &str, title: &str) -> bool {
        if self.norm_artists.is_empty() {
            return true;
        }
        std::iter::once(self.norm_artists.clone())
            .chain(self.artists.iter().map(|a| normalize(a)))
            .any(|wanted| {
                if artists.is_empty() {
                    artist_similarity(&wanted, title) >= 0.6
                } else {
                    artist_similarity(&wanted, artists) >= 0.25
                }
            })
    }
}

/// Like [`title_similarity`], but a name only counts as contained as whole words ("sia" is not in
/// "anastasia").
fn artist_similarity(a: &str, b: &str) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let (pa, pb) = (format!(" {a} "), format!(" {b} "));
    let sim = dice(a, b);
    if pa.contains(&pb) || pb.contains(&pa) {
        sim.max(0.6)
    } else {
        sim
    }
}

fn title_similarity(a: &str, b: &str) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let sim = dice(a, b);
    if a.contains(b) || b.contains(a) {
        sim.max(0.6)
    } else {
        sim
    }
}

/// Lowercase, without "(feat. …)", "(ft. …)", "[…]", "(… remaster …)", "(… remix …)" and
/// punctuation. Letters with accents are kept (Kotlin drops them, which hurts Spanish titles).
fn normalize(text: &str) -> String {
    let lower = text.to_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut rest = lower.as_str();
    while let Some(open) = rest.find(['(', '[']) {
        out.push_str(&rest[..open]);
        let bracket = rest.as_bytes()[open];
        let close = if bracket == b'(' { ')' } else { ']' };
        match rest[open + 1..].find(close) {
            Some(len) => {
                let inside = &rest[open + 1..open + 1 + len];
                let drop = bracket == b'['
                    || inside.starts_with("feat.")
                    || inside.starts_with("ft.")
                    || inside.contains("remaster")
                    || inside.contains("remix");
                if !drop {
                    out.push_str(inside);
                }
                rest = &rest[open + len + 2..];
            }
            None => {
                out.push_str(&rest[open + 1..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out.chars()
        .map(|c| {
            if c.is_alphanumeric() || c.is_whitespace() {
                c
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Dice coefficient of the sets of character pairs.
fn dice(a: &str, b: &str) -> f64 {
    if a == b {
        return 1.0;
    }
    let pairs = |s: &str| -> std::collections::HashSet<(char, char)> {
        let chars: Vec<char> = s.chars().collect();
        chars.windows(2).map(|w| (w[0], w[1])).collect()
    };
    let (pa, pb) = (pairs(a), pairs(b));
    if pa.is_empty() || pb.is_empty() {
        return 0.0;
    }
    let shared = pa.intersection(&pb).count();
    2.0 * shared as f64 / (pa.len() + pb.len()) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_titles() {
        assert_eq!(normalize("Despacito (feat. Daddy Yankee)"), "despacito");
        assert_eq!(
            normalize("Song [Live] - 2011 Remaster"),
            "song 2011 remaster"
        );
        assert_eq!(normalize("Canción (Remix)"), "canción");
        assert_eq!(
            normalize("Hola (Versión Acústica)"),
            "hola versión acústica"
        );
    }

    #[test]
    fn same_title_by_another_artist_is_rejected() {
        let w = Wanted::new("Hello", &["Adele".into()], 295_000);
        assert!(w.score("Hello", "Lionel Richie", Some(295)).is_none());
        assert!(w.score("Hello", "Adele", Some(295)).is_some());
        // No artists in the result: its title says who sings.
        assert!(w.score("Adele - Hello", "", Some(295)).is_some());
        assert!(w.score("Hello", "", Some(295)).is_none());
        // Accents and extra artists don't matter, but a name inside another word does.
        let w = Wanted::new("Halo", &["Beyoncé".into()], 261_000);
        assert!(w.score("Halo", "Beyonce", Some(261)).is_some());
        assert!(
            w.score("Halo", "DJ Uno, Beyoncé, Orquesta Sinfónica Nacional", None)
                .is_some()
        );
        assert_eq!(artist_similarity("sia", "sia y amigos del barrio"), 0.6);
        assert!(artist_similarity("sia", "anastasia") < 0.6);
        // Nothing known about the artist: only the title and length count.
        let w = Wanted::new("Halo", &[], 261_000);
        assert!(w.score("Halo", "Beyonce", Some(261)).is_some());
    }

    #[test]
    fn scores_the_right_song_highest() {
        let w = Wanted::new(
            "Despacito",
            &["Luis Fonsi".into(), "Daddy Yankee".into()],
            229_000,
        );
        let right = w
            .score("Despacito", "Luis Fonsi, Daddy Yankee", Some(229))
            .unwrap();
        assert!(right >= SURE, "{right}");
        // Only one of the two artists listed: still the song, but a weaker match.
        let partial = w.score("Despacito", "Daddy Yankee", Some(229)).unwrap();
        assert!((ENOUGH..right).contains(&partial), "{partial}");
        assert!(w.score("Otra canción", "Luis Fonsi", Some(229)).is_none());
        assert_eq!(
            w.queries(),
            vec!["Luis Fonsi Despacito", "Despacito Luis Fonsi", "Despacito"]
        );
    }
}
