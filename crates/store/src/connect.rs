//! Echo Connect settings: `echo_connect.json`, same file as the Kotlin `EchoConnectStore`.

use crate::files::{read_json, write_json};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ConnectSettings {
    /// Off until the user turns it on: it opens a port on the local network.
    pub enabled: bool,
    pub device_id: String,
    pub device_name: String,
    pub paired_peer_id: Option<String>,
    pub paired_peer_name: Option<String>,
    /// Last known address of the paired phone (only requests from it are trusted).
    pub paired_host: Option<String>,
    pub paired_port: u16,
    pub pair_token: Option<String>,
    /// Send this PC's YouTube Music session to the paired phone (off: it works like a password).
    pub share_account: bool,
    pub last_sync_at_ms: i64,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

impl ConnectSettings {
    pub fn is_paired(&self) -> bool {
        self.paired_peer_id
            .as_deref()
            .is_some_and(|id| !id.is_empty())
    }
}

pub struct ConnectStore {
    path: PathBuf,
}

impl ConnectStore {
    pub fn new(dir: &Path) -> Self {
        ConnectStore {
            path: dir.join("echo_connect.json"),
        }
    }

    /// The settings, with a new device id the first time.
    pub fn load(&self) -> ConnectSettings {
        let mut settings: ConnectSettings =
            read_json(&self.path).ok().flatten().unwrap_or_default();
        if settings.device_id.is_empty() {
            settings.device_id = new_device_id();
            let _ = self.save(&settings);
        }
        settings
    }

    pub fn save(&self, settings: &ConnectSettings) -> io::Result<()> {
        write_json(&self.path, settings)
    }
}

/// 16 hex digits, like the Kotlin app's shortened UUID.
fn new_device_id() -> String {
    use std::hash::{BuildHasher, RandomState};
    let a = RandomState::new().hash_one(crate::now_millis());
    let b = RandomState::new().hash_one(std::process::id());
    format!("{:08x}{:08x}", a as u32, b as u32)
}

/// The PC's name, as the phone shows it ("Dodge-pc").
pub fn default_device_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|n| !n.trim().is_empty())
        .map(|n| {
            let lower = n.to_lowercase();
            let mut chars = lower.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
                .unwrap_or_default()
        })
        .unwrap_or_else(|| "Echo Music PC".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_kotlin_file_and_makes_an_id() {
        let dir = std::env::temp_dir().join(format!("echo-connect-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = ConnectStore::new(&dir);
        let fresh = store.load();
        assert_eq!(fresh.device_id.len(), 16);
        assert!(!fresh.enabled && !fresh.is_paired());
        std::fs::write(
            dir.join("echo_connect.json"),
            r#"{"enabled":true,"deviceId":"abc","pairedPeerId":"p1","pairedHost":"192.168.1.5","pairedPort":45870,"shareAccount":false,"lastSyncAtMs":5}"#,
        )
        .unwrap();
        let saved = store.load();
        assert!(saved.enabled && saved.is_paired());
        assert_eq!(saved.paired_port, 45870);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
