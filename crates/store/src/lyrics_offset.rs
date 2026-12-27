//! Lyrics moved by the user because they came early or late, per song (`lyrics_offsets.json`).

use crate::files::{read_json, write_json};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

/// Farthest the lyrics can be moved.
const LIMIT_MS: i64 = 30_000;

#[derive(Default)]
pub struct LyricsOffsets {
    path: PathBuf,
    offsets: BTreeMap<String, i64>,
}

impl LyricsOffsets {
    pub fn load(dir: &Path) -> io::Result<Self> {
        let path = dir.join("lyrics_offsets.json");
        let offsets = read_json(&path)?.unwrap_or_default();
        Ok(LyricsOffsets { path, offsets })
    }

    /// Milliseconds the song's lyrics are ahead (positive: each line shows sooner).
    pub fn get(&self, song_id: &str) -> i64 {
        self.offsets.get(song_id).copied().unwrap_or(0)
    }

    pub fn set(&mut self, song_id: &str, ms: i64) -> io::Result<()> {
        let ms = ms.clamp(-LIMIT_MS, LIMIT_MS);
        if ms == 0 {
            self.offsets.remove(song_id);
        } else {
            self.offsets.insert(song_id.to_string(), ms);
        }
        write_json(&self.path, &self.offsets)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_are_remembered_per_song() {
        let dir = crate::files::temp_dir("lyrics-offset");
        let mut offsets = LyricsOffsets::load(&dir).unwrap();
        assert_eq!(offsets.get("a"), 0);
        offsets.set("a", 500).unwrap();
        offsets.set("b", -1500).unwrap();
        offsets.set("b", 0).unwrap();
        offsets.set("c", 99_999).unwrap();
        let again = LyricsOffsets::load(&dir).unwrap();
        assert_eq!(
            [again.get("a"), again.get("b"), again.get("c")],
            [500, 0, LIMIT_MS]
        );
    }
}
