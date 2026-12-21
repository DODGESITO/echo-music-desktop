//! `recognition_history.json`: songs found with Echo Find (Kotlin `RecognitionHistoryStore`),
//! newest first, up to 200.

use crate::files::{read_json, write_json};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::io;
use std::path::{Path, PathBuf};

const MAX: usize = 200;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecognizedSong {
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub youtube_video_id: Option<String>,
    /// Unix milliseconds.
    #[serde(default)]
    pub recognized_at: i64,
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    songs: Vec<RecognizedSong>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

pub struct RecognitionHistory {
    path: PathBuf,
    file: File,
}

impl RecognitionHistory {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("recognition_history.json");
        let file = read_json(&path)
            .map_err(|e| log::warn!("recognition history: {e}"))
            .ok()
            .flatten()
            .unwrap_or_default();
        RecognitionHistory { path, file }
    }

    pub fn list(&self) -> &[RecognizedSong] {
        &self.file.songs
    }

    /// Adds a song at the top (moving it if it was already there).
    pub fn add(&mut self, song: RecognizedSong) -> io::Result<()> {
        let same = |s: &RecognizedSong| {
            s.title.eq_ignore_ascii_case(&song.title) && s.artist.eq_ignore_ascii_case(&song.artist)
        };
        self.file.songs.retain(|s| !same(s));
        self.file.songs.insert(0, song);
        self.file.songs.truncate(MAX);
        write_json(&self.path, &self.file)
    }

    /// "Historial de Echo Find" → Borrar.
    pub fn clear(&mut self) -> io::Result<()> {
        self.file.songs.clear();
        write_json(&self.path, &self.file)
    }

    pub fn remove(&mut self, index: usize) -> io::Result<()> {
        if index < self.file.songs.len() {
            self.file.songs.remove(index);
        }
        write_json(&self.path, &self.file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::temp_dir;

    fn song(title: &str, at: i64) -> RecognizedSong {
        RecognizedSong {
            title: title.into(),
            artist: "A".into(),
            album: None,
            cover_url: None,
            youtube_video_id: None,
            recognized_at: at,
        }
    }

    #[test]
    fn newest_first_without_repeats() {
        let dir = temp_dir("recognition");
        let mut h = RecognitionHistory::load(&dir);
        h.add(song("Uno", 1)).unwrap();
        h.add(song("Dos", 2)).unwrap();
        h.add(song("uno", 3)).unwrap();
        let h = RecognitionHistory::load(&dir);
        let titles: Vec<&str> = h.list().iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["uno", "Dos"]);
        let mut h = h;
        h.remove(0).unwrap();
        assert_eq!(RecognitionHistory::load(&dir).list().len(), 1);
    }
}
