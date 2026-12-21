//! `playlists.json`: the user's playlists (Kotlin `PlaylistStore`).

use crate::files::{read_json, write_json};
use crate::library::SavedSong;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserPlaylist {
    pub id: String,
    pub title: String,
    #[serde(default = "default_author")]
    pub author: String,
    #[serde(default)]
    pub thumbnail_url: Option<String>,
    /// YOUTUBE_MUSIC, SPOTIFY, LOCAL or PODCAST.
    #[serde(default = "default_source")]
    pub source_type: String,
    #[serde(default)]
    pub saved_songs: Vec<SavedSong>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn default_author() -> String {
    "Echo Music".into()
}

fn default_source() -> String {
    "LOCAL".into()
}

impl UserPlaylist {
    /// Cover to show: the playlist's own, or the first song's.
    pub fn cover(&self) -> Option<&str> {
        self.thumbnail_url
            .as_deref()
            .filter(|u| !u.is_empty())
            .or_else(|| {
                self.saved_songs
                    .iter()
                    .map(|s| s.thumbnail.as_str())
                    .find(|t| !t.is_empty())
            })
    }
}

pub struct Playlists {
    path: PathBuf,
    list: Vec<UserPlaylist>,
}

impl Playlists {
    pub fn load(dir: &Path) -> io::Result<Self> {
        let path = dir.join("playlists.json");
        let list = read_json(&path)?.unwrap_or_default();
        Ok(Playlists { path, list })
    }

    pub fn list(&self) -> &[UserPlaylist] {
        &self.list
    }

    pub fn get(&self, id: &str) -> Option<&UserPlaylist> {
        self.list.iter().find(|p| p.id == id)
    }

    /// Adds a song at the end of a playlist, unless it is already there. Returns true if added.
    pub fn add_song(&mut self, playlist_id: &str, song: SavedSong) -> io::Result<bool> {
        let Some(playlist) = self.list.iter_mut().find(|p| p.id == playlist_id) else {
            return Ok(false);
        };
        if playlist.saved_songs.iter().any(|s| s.id == song.id) {
            return Ok(false);
        }
        playlist.saved_songs.push(song);
        write_json(&self.path, &self.list)?;
        Ok(true)
    }

    /// Removes a song from a playlist. Returns true if it was there.
    pub fn remove_song(&mut self, playlist_id: &str, song_id: &str) -> io::Result<bool> {
        let Some(playlist) = self.list.iter_mut().find(|p| p.id == playlist_id) else {
            return Ok(false);
        };
        let before = playlist.saved_songs.len();
        playlist.saved_songs.retain(|s| s.id != song_id);
        if playlist.saved_songs.len() == before {
            return Ok(false);
        }
        write_json(&self.path, &self.list)?;
        Ok(true)
    }

    /// Creates an empty local playlist at the top of the list and returns its id.
    pub fn create(&mut self, title: &str, author: &str) -> io::Result<String> {
        let id = format!("local_{}", crate::now_millis());
        let title = title.trim();
        self.list.insert(
            0,
            UserPlaylist {
                id: id.clone(),
                title: if title.is_empty() {
                    "Nueva playlist".into()
                } else {
                    title.to_string()
                },
                author: author.to_string(),
                thumbnail_url: None,
                source_type: default_source(),
                saved_songs: Vec::new(),
                extra: Map::new(),
            },
        );
        write_json(&self.path, &self.list)?;
        Ok(id)
    }

    /// Replaces the playlist with the same id (keeping fields this version doesn't know) or
    /// adds it at the top, like the Kotlin `PlaylistStore.savePlaylist`.
    pub fn save_playlist(&mut self, mut playlist: UserPlaylist) -> io::Result<()> {
        match self.list.iter_mut().find(|p| p.id == playlist.id) {
            Some(existing) => {
                let mut extra = std::mem::take(&mut existing.extra);
                extra.extend(std::mem::take(&mut playlist.extra));
                playlist.extra = extra;
                *existing = playlist;
            }
            None => self.list.insert(0, playlist),
        }
        write_json(&self.path, &self.list)
    }

    /// Deletes a playlist. Returns true if it was there.
    pub fn delete(&mut self, id: &str) -> io::Result<bool> {
        let before = self.list.len();
        self.list.retain(|p| p.id != id);
        if self.list.len() == before {
            return Ok(false);
        }
        write_json(&self.path, &self.list)?;
        Ok(true)
    }

    /// Saves several playlists with one write (used by the YouTube sync).
    pub fn save_all(&mut self, playlists: Vec<UserPlaylist>) -> io::Result<()> {
        for mut playlist in playlists {
            match self.list.iter_mut().find(|p| p.id == playlist.id) {
                Some(existing) => {
                    let mut extra = std::mem::take(&mut existing.extra);
                    extra.extend(std::mem::take(&mut playlist.extra));
                    playlist.extra = extra;
                    *existing = playlist;
                }
                None => self.list.push(playlist),
            }
        }
        write_json(&self.path, &self.list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::temp_dir;

    #[test]
    fn deletes_a_playlist() {
        let dir = temp_dir("playlists-delete");
        let mut store = Playlists::load(&dir).unwrap();
        let id = store.create("Mi lista", "Yo").unwrap();
        assert!(store.delete(&id).unwrap());
        assert!(!store.delete(&id).unwrap());
        assert!(Playlists::load(&dir).unwrap().get(&id).is_none());
    }

    #[test]
    fn reads_kotlin_playlists_and_adds_songs() {
        let dir = temp_dir("playlists");
        std::fs::write(
            dir.join("playlists.json"),
            r#"[ { "id": "local_1", "title": "Mi lista", "author": "Echo Music", "thumbnailUrl": null,
                   "sourceType": "LOCAL", "savedSongs": [ { "id": "a", "title": "A", "artist": "X", "thumbnail": "t", "timestamp": 1 } ],
                   "pinned": true },
                 { "id": "yt", "title": "De YouTube", "sourceType": "YOUTUBE_MUSIC" } ]"#,
        )
        .unwrap();
        let mut p = Playlists::load(&dir).unwrap();
        assert_eq!(p.list().len(), 2);
        assert_eq!(p.get("yt").unwrap().author, "Echo Music");
        assert_eq!(p.get("local_1").unwrap().cover(), Some("t"));
        assert!(
            p.add_song("local_1", SavedSong::new("b", "B", &[], None, None))
                .unwrap()
        );
        assert!(
            !p.add_song("local_1", SavedSong::new("b", "B", &[], None, None))
                .unwrap()
        );
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("playlists.json")).unwrap())
                .unwrap();
        assert_eq!(written[0]["pinned"], true);
        assert_eq!(written[0]["savedSongs"][1]["id"], "b");
        let id = p.create("Nueva", "Ana").unwrap();
        assert_eq!(Playlists::load(&dir).unwrap().list()[0].id, id);
        let mut yt = p.get("yt").unwrap().clone();
        yt.title = "Renombrada".into();
        yt.extra.clear();
        p.save_playlist(yt).unwrap();
        let reloaded = Playlists::load(&dir).unwrap();
        assert_eq!(reloaded.get("yt").unwrap().title, "Renombrada");
        assert_eq!(reloaded.get("local_1").unwrap().extra["pinned"], true);
    }
}
