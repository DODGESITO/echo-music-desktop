//! Music files on this PC: `local_library.json` keeps what was read from each file (title,
//! artist, album, cover) so later scans only read files that changed. Same file and song ids
//! as the Kotlin `LocalMusicLibrary`.

use crate::files::{read_json, write_json};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

/// Song ids of local files start with this.
pub const LOCAL_PREFIX: &str = "local:";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalTrack {
    pub path: String,
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub duration_sec: u64,
    #[serde(default)]
    pub track_number: Option<u32>,
    #[serde(default)]
    pub artwork_path: Option<String>,
    /// File time (ms since 1970) and size when it was read: a change means read it again.
    #[serde(default)]
    pub last_modified: i64,
    #[serde(default)]
    pub size: u64,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

impl LocalTrack {
    pub fn id(&self) -> String {
        id_for(Path::new(&self.path))
    }
}

/// "local:" and the first 20 hex digits of the SHA-1 of the lowercase absolute path, as the
/// Kotlin app does it.
pub fn id_for(path: &Path) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let digest = Sha1::digest(absolute.to_string_lossy().to_lowercase().as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("{LOCAL_PREFIX}{}", &hex[..20])
}

pub fn is_local(id: &str) -> bool {
    id.starts_with(LOCAL_PREFIX)
}

#[derive(Default, Serialize, Deserialize)]
struct Index {
    #[serde(default)]
    tracks: Vec<LocalTrack>,
    #[serde(flatten)]
    other: Map<String, Value>,
}

pub struct LocalLibrary {
    path: PathBuf,
    /// Where covers taken from the files are saved.
    pub artwork_dir: PathBuf,
    by_id: HashMap<String, LocalTrack>,
}

impl LocalLibrary {
    pub fn load(dir: &Path) -> io::Result<Self> {
        let path = dir.join("local_library.json");
        let index: Index = read_json(&path)?.unwrap_or_default();
        Ok(LocalLibrary {
            path,
            artwork_dir: dir.join("local_artwork"),
            by_id: index.tracks.into_iter().map(|t| (t.id(), t)).collect(),
        })
    }

    /// Sorted by artist, album, track number and title.
    pub fn tracks(&self) -> Vec<LocalTrack> {
        let mut tracks: Vec<LocalTrack> = self.by_id.values().cloned().collect();
        tracks.sort_by_cached_key(|t| {
            (
                t.artist.to_lowercase(),
                t.album.to_lowercase(),
                t.track_number.unwrap_or(0),
                t.title.to_lowercase(),
            )
        });
        tracks
    }

    /// What was read before from the file at `path`.
    pub fn known(&self, path: &Path) -> Option<&LocalTrack> {
        self.by_id.get(&id_for(path))
    }

    /// The file of a local song, if it is still there.
    pub fn path_for(&self, id: &str) -> Option<PathBuf> {
        let path = PathBuf::from(&self.by_id.get(id)?.path);
        path.is_file().then_some(path)
    }

    /// Replaces the list with a new scan.
    pub fn replace(&mut self, tracks: Vec<LocalTrack>) -> io::Result<()> {
        self.by_id = tracks.into_iter().map(|t| (t.id(), t)).collect();
        self.save()
    }

    /// Changes one song (call [`LocalLibrary::save`] afterwards).
    pub fn get_mut(&mut self, id: &str) -> Option<&mut LocalTrack> {
        self.by_id.get_mut(id)
    }

    pub fn save(&self) -> io::Result<()> {
        let index = Index {
            tracks: self.tracks(),
            other: Map::new(),
        };
        write_json(&self.path, &index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_ignore_case_like_kotlin() {
        let a = id_for(Path::new("C:/Música/Canción.mp3"));
        let b = id_for(Path::new("c:/música/CANCIÓN.mp3"));
        assert_eq!(a, b);
        assert!(a.starts_with("local:") && a.len() == 26);
    }
}
