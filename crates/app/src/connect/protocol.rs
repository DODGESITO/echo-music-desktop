//! Echo Connect wire format, shared with Echo Music for Android (LanSyncManager), the official
//! Echo Music Desktop and the Kotlin version of this app. Field names must match exactly.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::Duration;
use ytmusic::Song;

pub const PREFERRED_PORT: u16 = 45871;
pub const PHONE_PORT: u16 = 45870;
pub const SERVICE_TYPE: &str = "_echomusic._tcp.local.";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TrackDto {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    pub duration_sec: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    pub is_podcast: bool,
}

impl TrackDto {
    pub fn of(song: &Song) -> Self {
        TrackDto {
            video_id: song.video_id.clone(),
            title: song.title.clone(),
            artist: song.artists_text(),
            album: song.album.clone(),
            duration_sec: song.duration.map_or(0, |d| d.as_secs()),
            thumbnail: song.thumbnail.clone().filter(|t| !t.is_empty()),
            is_podcast: false,
        }
    }

    pub fn song(&self) -> Song {
        Song {
            video_id: self.video_id.clone(),
            title: if self.title.trim().is_empty() {
                self.video_id.clone()
            } else {
                self.title.clone()
            },
            artists: if self.artist.trim().is_empty() {
                vec!["Artista desconocido".into()]
            } else {
                self.artist.split(", ").map(String::from).collect()
            },
            album: self.album.clone().filter(|a| !a.is_empty()),
            duration: Some(Duration::from_secs(self.duration_sec)).filter(|d| !d.is_zero()),
            thumbnail: self.thumbnail.clone().filter(|t| !t.is_empty()),
            ..Song::default()
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EpisodeDto {
    pub video_id: String,
    pub position_ms: i64,
    pub duration_ms: i64,
    pub finished: bool,
    pub updated_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PeerStateDto {
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
    pub playing: bool,
    pub volume: f64,
    pub position_ms: i64,
    pub duration_ms: i64,
    pub shuffle: bool,
    /// off, all, one
    pub repeat: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current: Option<TrackDto>,
    pub queue: Vec<TrackDto>,
    pub index: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub episodes: Vec<EpisodeDto>,
    pub updated_at: i64,
}

impl Default for PeerStateDto {
    fn default() -> Self {
        PeerStateDto {
            device_id: String::new(),
            device_name: String::new(),
            platform: "desktop".into(),
            playing: false,
            volume: 1.0,
            position_ms: 0,
            duration_ms: 0,
            shuffle: false,
            repeat: "off".into(),
            current: None,
            queue: Vec::new(),
            index: 0,
            source: None,
            episodes: Vec::new(),
            updated_at: 0,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ControlCommand {
    /// play, pause, toggle, next, previous, seek, volume, play_index, queue_add, shuffle, repeat
    pub action: String,
    pub position_ms: i64,
    pub volume: f64,
    pub index: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shuffle: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repeat: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub controller_peer_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<TrackDto>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HandoffPayload {
    pub items: Vec<TrackDto>,
    pub index: i64,
    pub position_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub play_immediately: bool,
    pub episodes: Vec<EpisodeDto>,
}

impl Default for HandoffPayload {
    fn default() -> Self {
        HandoffPayload {
            items: Vec::new(),
            index: 0,
            position_ms: 0,
            source: None,
            play_immediately: true,
            episodes: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PairStartPayload {
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub port: u16,
    pub expires_at_ms: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PairVerifyRequest {
    pub device_id: String,
    pub device_name: String,
    pub code: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PairVerifyResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pair_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UnpairPayload {
    pub device_id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AccountSyncDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cookie: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel_handle: Option<String>,
    pub updated_at_ms: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlaylistSyncDto {
    pub sync_id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    pub is_spotify: bool,
    pub updated_at_ms: i64,
    pub tracks: Vec<TrackDto>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SyncBundle {
    pub sender_id: String,
    pub sender_name: String,
    pub sent_at_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub google_account: Option<AccountSyncDto>,
    pub local_playlists: Vec<PlaylistSyncDto>,
    pub spotify_playlists: Vec<PlaylistSyncDto>,
    pub episodes: Vec<EpisodeDto>,
}

/// A device found on the network (mDNS) or that asked to pair.
#[derive(Clone, Debug, PartialEq)]
pub struct Peer {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub host: String,
    pub port: u16,
}

impl Peer {
    pub fn base_url(&self) -> String {
        if self.host.contains(':') {
            format!("http://[{}]:{}", self.host, self.port)
        } else {
            format!("http://{}:{}", self.host, self.port)
        }
    }

    pub fn is_phone(&self) -> bool {
        self.platform.eq_ignore_ascii_case("android")
    }
}

/// Songs of a playlist without repeats (by video id, or title + artist when there is none).
pub fn dedupe_tracks(tracks: &[TrackDto]) -> Vec<TrackDto> {
    let mut seen = HashSet::new();
    tracks
        .iter()
        .filter(|t| {
            let key = if t.video_id.is_empty() {
                format!(
                    "{}|{}",
                    t.title.trim().to_lowercase(),
                    t.artist.trim().to_lowercase()
                )
            } else {
                t.video_id.clone()
            };
            key != "|" && !key.is_empty() && seen.insert(key)
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_android_messages_with_missing_and_unknown_fields() {
        let state: PeerStateDto = serde_json::from_str(
            r#"{"deviceId":"p","platform":"android","playing":true,"current":{"videoId":"v","title":"T","artist":"A, B","durationSec":200},"queue":[],"futureField":1}"#,
        )
        .unwrap();
        assert!(state.playing);
        assert_eq!(state.repeat, "off");
        let song = state.current.unwrap().song();
        assert_eq!(song.artists, ["A", "B"]);
        assert_eq!(song.duration, Some(Duration::from_secs(200)));
        let handoff: HandoffPayload = serde_json::from_str("{}").unwrap();
        assert!(handoff.play_immediately);
    }

    #[test]
    fn writes_the_field_names_android_expects() {
        let text = serde_json::to_string(&ControlCommand {
            action: "pause".into(),
            controller_peer_id: Some("pc".into()),
            ..ControlCommand::default()
        })
        .unwrap();
        assert!(text.contains("\"controllerPeerId\":\"pc\"") && text.contains("\"positionMs\":0"));
    }

    #[test]
    fn dedupes_by_id_or_title_and_artist() {
        let t = |id: &str, title: &str| TrackDto {
            video_id: id.into(),
            title: title.into(),
            ..TrackDto::default()
        };
        let list = dedupe_tracks(&[
            t("a", "x"),
            t("a", "y"),
            t("", "Song"),
            t("", "song"),
            t("", ""),
        ]);
        assert_eq!(list.len(), 2);
    }
}
