//! Blocked artists and "No me gusta" songs: `blocked.json`, same file as the Kotlin
//! `ContentBlockStore`.

use crate::files::{read_json, write_json};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlockedArtist {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DislikedSong {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub artist: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Data {
    #[serde(default)]
    artists: Vec<BlockedArtist>,
    #[serde(default)]
    songs: Vec<DislikedSong>,
    #[serde(flatten)]
    other: Map<String, Value>,
}

pub struct ContentBlocks {
    path: PathBuf,
    data: Data,
}

impl ContentBlocks {
    pub fn load(dir: &Path) -> io::Result<Self> {
        let path = dir.join("blocked.json");
        let data = read_json(&path)?.unwrap_or_default();
        Ok(ContentBlocks { path, data })
    }

    pub fn artists(&self) -> &[BlockedArtist] {
        &self.data.artists
    }

    pub fn songs(&self) -> &[DislikedSong] {
        &self.data.songs
    }

    pub fn is_song_disliked(&self, id: &str) -> bool {
        self.data.songs.iter().any(|s| s.id == id)
    }

    /// Matched by channel id when both have one, else by name.
    pub fn is_artist_blocked(&self, id: Option<&str>, name: &str) -> bool {
        self.data
            .artists
            .iter()
            .any(|a| match (a.id.as_deref(), id) {
                (Some(a_id), Some(id)) if !a_id.is_empty() => a_id == id,
                _ => a.name.eq_ignore_ascii_case(name),
            })
    }

    /// Returns false if it was already blocked.
    pub fn block_artist(&mut self, id: Option<String>, name: String) -> io::Result<bool> {
        if name.trim().is_empty() || self.is_artist_blocked(id.as_deref(), &name) {
            return Ok(false);
        }
        self.data.artists.push(BlockedArtist { id, name });
        self.save().map(|_| true)
    }

    pub fn unblock_artist(&mut self, index: usize) -> io::Result<Option<BlockedArtist>> {
        if index >= self.data.artists.len() {
            return Ok(None);
        }
        let artist = self.data.artists.remove(index);
        self.save().map(|_| Some(artist))
    }

    /// Returns false if it was already there.
    pub fn dislike(&mut self, song: DislikedSong) -> io::Result<bool> {
        if self.is_song_disliked(&song.id) {
            return Ok(false);
        }
        self.data.songs.push(song);
        self.save().map(|_| true)
    }

    pub fn undislike(&mut self, index: usize) -> io::Result<Option<DislikedSong>> {
        if index >= self.data.songs.len() {
            return Ok(None);
        }
        let song = self.data.songs.remove(index);
        self.save().map(|_| Some(song))
    }

    fn save(&self) -> io::Result<()> {
        write_json(&self.path, &self.data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_by_id_or_name_and_keeps_the_kotlin_file() {
        let dir = std::env::temp_dir().join(format!("echo-blocks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("blocked.json"),
            r#"{"artists":[{"id":"UC1","name":"Uno"},{"id":null,"name":"Dos"}],"songs":[{"id":"v1","title":"T","artist":"A"}]}"#,
        )
        .unwrap();
        let mut blocks = ContentBlocks::load(&dir).unwrap();
        assert!(blocks.is_artist_blocked(Some("UC1"), "Otro nombre"));
        assert!(!blocks.is_artist_blocked(Some("UC9"), "Uno"));
        assert!(blocks.is_artist_blocked(Some("UC2"), "dos"));
        assert!(blocks.is_song_disliked("v1"));
        assert!(!blocks.block_artist(None, "Dos".into()).unwrap());
        assert!(
            blocks
                .block_artist(Some("UC3".into()), "Tres".into())
                .unwrap()
        );
        let again = ContentBlocks::load(&dir).unwrap();
        assert_eq!(again.artists().len(), 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
