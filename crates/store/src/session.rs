//! `playback_session.json`: the queue and position when the app closed (Kotlin `PlaybackSessionStore`).

use crate::files::{read_json, write_json};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::Path;

/// Songs kept around the current one, so huge radio queues stay small on disk.
const MAX_QUEUE: usize = 500;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionArtist {
    pub name: String,
    #[serde(default)]
    pub id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSong {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub artists: Vec<SessionArtist>,
    #[serde(default)]
    pub album_name: Option<String>,
    #[serde(default)]
    pub album_id: Option<String>,
    #[serde(default)]
    pub thumbnail: String,
    /// Seconds.
    #[serde(default)]
    pub duration: Option<i64>,
    #[serde(default)]
    pub explicit: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackSession {
    #[serde(default)]
    pub queue: Vec<SessionSong>,
    #[serde(default = "minus_one")]
    pub current_index: i64,
    #[serde(default)]
    pub position_ms: i64,
    #[serde(default = "crate::now_millis")]
    pub saved_at: i64,
}

fn minus_one() -> i64 {
    -1
}

/// The saved session, if there is one with a valid current song.
pub fn load_session(dir: &Path) -> Option<PlaybackSession> {
    let session: PlaybackSession = read_json(&dir.join("playback_session.json")).ok()??;
    let valid =
        session.current_index >= 0 && (session.current_index as usize) < session.queue.len();
    valid.then_some(session)
}

/// Saves the queue (a window of [`MAX_QUEUE`] songs around `current`) and position.
/// An empty queue deletes the file, as the Kotlin app does.
pub fn save_session(
    dir: &Path,
    queue: &[SessionSong],
    current: usize,
    position_ms: i64,
) -> io::Result<()> {
    let path = dir.join("playback_session.json");
    if queue.is_empty() || current >= queue.len() {
        return match fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let start = current.saturating_sub(MAX_QUEUE / 2);
    let end = (start + MAX_QUEUE).min(queue.len());
    let session = PlaybackSession {
        queue: queue[start..end].to_vec(),
        current_index: (current - start) as i64,
        position_ms: position_ms.max(0),
        saved_at: crate::now_millis(),
    };
    write_json(&path, &session)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::temp_dir;

    fn song(i: usize) -> SessionSong {
        SessionSong {
            id: format!("v{i}"),
            title: format!("T{i}"),
            artists: vec![SessionArtist {
                name: "A".into(),
                id: Some("UC".into()),
            }],
            album_name: None,
            album_id: None,
            thumbnail: String::new(),
            duration: Some(100),
            explicit: false,
        }
    }

    #[test]
    fn reads_kotlin_session() {
        let dir = temp_dir("session-kotlin");
        std::fs::write(
            dir.join("playback_session.json"),
            r#"{"queue":[{"id":"a","title":"A","artists":[{"name":"X","id":null}],"albumName":null,"albumId":null,"thumbnail":"t","duration":120,"explicit":false}],"currentIndex":0,"positionMs":61000,"savedAt":1}"#,
        )
        .unwrap();
        let s = load_session(&dir).unwrap();
        assert_eq!(s.queue[0].artists[0].name, "X");
        assert_eq!(s.position_ms, 61000);
    }

    #[test]
    fn keeps_a_window_around_current() {
        let dir = temp_dir("session-window");
        let queue: Vec<SessionSong> = (0..1200).map(song).collect();
        save_session(&dir, &queue, 600, 5000).unwrap();
        let s = load_session(&dir).unwrap();
        assert_eq!(s.queue.len(), MAX_QUEUE);
        assert_eq!(s.queue[s.current_index as usize].id, "v600");
        save_session(&dir, &[], 0, 0).unwrap();
        assert!(load_session(&dir).is_none());
    }
}
