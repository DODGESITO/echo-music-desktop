//! `library.json`: favorites and listening history (Kotlin `FavoritesStore`).

use crate::files::{read_json, write_json};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::io;
use std::path::{Path, PathBuf};

/// Songs kept in the history, newest first (same limit as the Kotlin app).
pub const HISTORY_LIMIT: usize = 50;

/// A song as stored in favorites, history and playlists.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedSong {
    pub id: String,
    pub title: String,
    /// All artists joined with ", ".
    pub artist: String,
    #[serde(default)]
    pub thumbnail: String,
    /// Seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<i64>,
    #[serde(default = "crate::now_millis")]
    pub timestamp: i64,
    /// Position id inside a YouTube playlist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_video_id: Option<String>,
    /// Fields written by other versions, kept as they were.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl SavedSong {
    pub fn new(
        id: &str,
        title: &str,
        artists: &[String],
        thumbnail: Option<&str>,
        duration_secs: Option<u64>,
    ) -> Self {
        let artist = artists.join(", ");
        SavedSong {
            id: id.to_string(),
            title: title.to_string(),
            artist: if artist.is_empty() {
                "Artista desconocido".into()
            } else {
                artist
            },
            thumbnail: thumbnail.unwrap_or_default().to_string(),
            duration: duration_secs.map(|d| d as i64),
            timestamp: crate::now_millis(),
            set_video_id: None,
            extra: Map::new(),
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct LibraryData {
    #[serde(default)]
    favorites: Vec<SavedSong>,
    #[serde(default)]
    history: Vec<SavedSong>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

/// Favorites and history. Every change is written to disk at once.
pub struct Library {
    path: PathBuf,
    data: LibraryData,
}

impl Library {
    pub fn load(dir: &Path) -> io::Result<Self> {
        let path = dir.join("library.json");
        let data = read_json(&path)?.unwrap_or_default();
        Ok(Library { path, data })
    }

    pub fn favorites(&self) -> &[SavedSong] {
        &self.data.favorites
    }

    pub fn history(&self) -> &[SavedSong] {
        &self.data.history
    }

    pub fn is_favorite(&self, id: &str) -> bool {
        self.data.favorites.iter().any(|s| s.id == id)
    }

    /// Adds the song at the top of the favorites, or removes it. Returns true if it is now a favorite.
    pub fn toggle_favorite(&mut self, song: SavedSong) -> io::Result<bool> {
        let now_favorite = if self.is_favorite(&song.id) {
            self.data.favorites.retain(|s| s.id != song.id);
            false
        } else {
            self.data.favorites.insert(0, song);
            true
        };
        self.save()?;
        Ok(now_favorite)
    }

    /// Puts the song at the top of the history (moving it if it was already there).
    pub fn add_history(&mut self, mut song: SavedSong) -> io::Result<()> {
        song.timestamp = crate::now_millis();
        self.data.history.retain(|s| s.id != song.id);
        self.data.history.insert(0, song);
        self.data.history.truncate(HISTORY_LIMIT);
        self.save()
    }

    /// Adds songs liked on YouTube that aren't favorites yet. `remote` comes newest first; new
    /// songs go on top in that order and saved ones keep their place. Returns how many were added.
    pub fn merge_synced_favorites(&mut self, remote: Vec<SavedSong>) -> io::Result<usize> {
        let mut known: std::collections::HashSet<String> =
            self.data.favorites.iter().map(|s| s.id.clone()).collect();
        let now = crate::now_millis();
        let added: Vec<SavedSong> = remote
            .into_iter()
            .filter(|s| known.insert(s.id.clone()))
            .enumerate()
            .map(|(i, mut s)| {
                s.timestamp = now - i as i64;
                s
            })
            .collect();
        let count = added.len();
        if count > 0 {
            let old = std::mem::take(&mut self.data.favorites);
            self.data.favorites = added.into_iter().chain(old).collect();
            self.save()?;
        }
        Ok(count)
    }

    pub fn clear_history(&mut self) -> io::Result<()> {
        self.data.history.clear();
        self.save()
    }

    fn save(&self) -> io::Result<()> {
        write_json(&self.path, &self.data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::temp_dir;

    /// Shape written by the Kotlin app 1.3.6, plus a field it may add later.
    const KOTLIN_LIBRARY: &str = r#"{
    "favorites": [
        { "id": "a1", "title": "Uno", "artist": "Artista", "thumbnail": "https://x/1", "duration": 200, "timestamp": 1700000000000 },
        { "id": "b2", "title": "Dos", "artist": "Otro", "thumbnail": "", "timestamp": 1700000000001, "setVideoId": "S2", "rating": 5 }
    ],
    "history": [],
    "futureField": { "keep": true }
}"#;

    #[test]
    fn reads_kotlin_file_and_keeps_unknown_fields() {
        let dir = temp_dir("library");
        std::fs::write(dir.join("library.json"), KOTLIN_LIBRARY).unwrap();
        let mut lib = Library::load(&dir).unwrap();
        assert_eq!(lib.favorites().len(), 2);
        assert_eq!(lib.favorites()[0].duration, Some(200));
        assert_eq!(lib.favorites()[1].set_video_id.as_deref(), Some("S2"));
        assert!(lib.is_favorite("b2"));

        let added = lib
            .toggle_favorite(SavedSong::new(
                "c3",
                "Tres",
                &["X".into(), "Y".into()],
                None,
                Some(90),
            ))
            .unwrap();
        assert!(added);
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("library.json")).unwrap())
                .unwrap();
        assert_eq!(written["futureField"]["keep"], true);
        assert_eq!(written["favorites"][0]["id"], "c3");
        assert_eq!(written["favorites"][0]["artist"], "X, Y");
        assert_eq!(written["favorites"][2]["rating"], 5);
        assert!(written["favorites"][2].get("duration").is_none());

        assert!(
            !lib.toggle_favorite(SavedSong::new("c3", "Tres", &[], None, None))
                .unwrap()
        );
        assert!(!lib.is_favorite("c3"));
    }

    #[test]
    fn merges_liked_songs_on_top() {
        let dir = temp_dir("merge");
        let mut lib = Library::load(&dir).unwrap();
        lib.toggle_favorite(SavedSong::new("old", "t", &[], None, None))
            .unwrap();
        let remote = ["n1", "old", "n2", "n1"].map(|id| SavedSong::new(id, "t", &[], None, None));
        assert_eq!(lib.merge_synced_favorites(remote.to_vec()).unwrap(), 2);
        let ids: Vec<&str> = lib.favorites().iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["n1", "n2", "old"]);
    }

    #[test]
    fn history_moves_repeats_to_top_and_is_capped() {
        let dir = temp_dir("history");
        let mut lib = Library::load(&dir).unwrap();
        for i in 0..60 {
            lib.add_history(SavedSong::new(&format!("s{i}"), "t", &[], None, None))
                .unwrap();
        }
        lib.add_history(SavedSong::new("s20", "t", &[], None, None))
            .unwrap();
        assert_eq!(lib.history().len(), HISTORY_LIMIT);
        assert_eq!(lib.history()[0].id, "s20");
        assert_eq!(lib.history().iter().filter(|s| s.id == "s20").count(), 1);
        let reloaded = Library::load(&dir).unwrap();
        assert_eq!(reloaded.history()[0].id, "s20");
    }
}
