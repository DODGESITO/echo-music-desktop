//! Downloaded songs: `downloads.json` (the list) and the folder with the `.m4a` files, named
//! by video id. Same files as the Kotlin `DownloadStore`; the folder can be changed there
//! (`storage_config.json` holds its path as plain text).

use crate::files::{read_json, write_json};
use crate::now_millis;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadedSong {
    pub id: String,
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub thumbnail: String,
    /// Seconds.
    #[serde(default)]
    pub duration: Option<u64>,
    pub file_path: String,
    #[serde(default)]
    pub file_size_bytes: u64,
    #[serde(default = "now_millis")]
    pub downloaded_at: i64,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

#[derive(Default, Serialize, Deserialize)]
struct Index {
    #[serde(default)]
    songs: Vec<DownloadedSong>,
    #[serde(flatten)]
    other: Map<String, Value>,
}

pub struct Downloads {
    index_path: PathBuf,
    folder: PathBuf,
    index: Index,
}

impl Downloads {
    pub fn load(dir: &Path) -> io::Result<Self> {
        let folder = std::fs::read_to_string(dir.join("storage_config.json"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| dir.join("downloads"));
        let index_path = dir.join("downloads.json");
        let index = read_json(&index_path)?.unwrap_or_default();
        Ok(Downloads {
            index_path,
            folder,
            index,
        })
    }

    /// Where new downloads go.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The folder used when the user never chose one.
    pub fn default_folder(&self) -> PathBuf {
        self.config_dir().join("downloads")
    }

    fn config_dir(&self) -> &Path {
        self.index_path.parent().unwrap_or(Path::new("."))
    }

    /// "Carpeta de Descargas": new downloads go to `folder` (`None` = back to the default).
    /// Songs already downloaded stay where they are and keep playing.
    pub fn set_folder(&mut self, folder: Option<PathBuf>) -> io::Result<()> {
        let config = self.config_dir().join("storage_config.json");
        let folder = match folder {
            Some(f) => {
                std::fs::create_dir_all(&f)?;
                std::fs::write(&config, f.to_string_lossy().as_bytes())?;
                f
            }
            None => {
                if config.exists() {
                    std::fs::remove_file(&config)?;
                }
                self.default_folder()
            }
        };
        self.folder = folder;
        Ok(())
    }

    /// The file for `id` in the download folder (it may not exist yet).
    pub fn target(&self, id: &str) -> PathBuf {
        self.folder.join(format!("{id}.m4a"))
    }

    /// The file of a downloaded song, if it is still there.
    pub fn path_for(&self, id: &str) -> Option<PathBuf> {
        let here = self.target(id);
        if here.is_file() {
            return Some(here);
        }
        let song = self.index.songs.iter().find(|s| s.id == id)?;
        let path = PathBuf::from(&song.file_path);
        path.is_file().then_some(path)
    }

    pub fn is_downloaded(&self, id: &str) -> bool {
        self.path_for(id).is_some()
    }

    /// Downloaded songs whose file is still there, newest first.
    pub fn songs(&self) -> Vec<DownloadedSong> {
        self.index
            .songs
            .iter()
            .filter(|s| self.path_for(&s.id).is_some())
            .cloned()
            .collect()
    }

    pub fn total_bytes(&self) -> u64 {
        self.songs().iter().map(|s| s.file_size_bytes).sum()
    }

    pub fn add(&mut self, song: DownloadedSong) -> io::Result<()> {
        self.index.songs.retain(|s| s.id != song.id);
        self.index.songs.insert(0, song);
        write_json(&self.index_path, &self.index)
    }

    /// Deletes the file and forgets the song.
    pub fn remove(&mut self, id: &str) -> io::Result<()> {
        if let Some(path) = self.path_for(id) {
            std::fs::remove_file(path)?;
        }
        self.index.songs.retain(|s| s.id != id);
        write_json(&self.index_path, &self.index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_kotlin_list_and_finds_files() {
        let dir = std::env::temp_dir().join(format!("echo-dl-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("downloads")).unwrap();
        std::fs::write(dir.join("downloads").join("abc.m4a"), b"x").unwrap();
        std::fs::write(
            dir.join("downloads.json"),
            r#"{"songs":[{"id":"abc","title":"T","artist":"A","thumbnail":"","duration":200,"filePath":"C:/gone/abc.m4a","fileSizeBytes":1,"downloadedAt":5,"extra":true},
                        {"id":"gone","title":"G","artist":"A","filePath":"C:/gone/gone.m4a"}]}"#,
        )
        .unwrap();
        let mut downloads = Downloads::load(&dir).unwrap();
        assert!(downloads.is_downloaded("abc"));
        assert!(!downloads.is_downloaded("gone"));
        assert_eq!(downloads.songs().len(), 1);
        downloads.remove("abc").unwrap();
        assert!(!dir.join("downloads").join("abc.m4a").exists());
        let text = std::fs::read_to_string(dir.join("downloads.json")).unwrap();
        assert!(text.contains("gone") && !text.contains("\"abc\""));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn changes_and_restores_the_folder() {
        let dir = std::env::temp_dir().join(format!("echo-dl-folder-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut downloads = Downloads::load(&dir).unwrap();
        assert_eq!(downloads.folder(), dir.join("downloads"));
        let other = dir.join("music");
        downloads.set_folder(Some(other.clone())).unwrap();
        assert_eq!(Downloads::load(&dir).unwrap().folder(), other);
        downloads.set_folder(None).unwrap();
        assert_eq!(
            Downloads::load(&dir).unwrap().folder(),
            dir.join("downloads")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
