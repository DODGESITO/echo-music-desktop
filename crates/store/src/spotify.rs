//! `spotify.json`: the Spotify sign-in (Kotlin `SpotifyAccount`). The `sp_dc` and `sp_key`
//! cookies are encrypted on disk (see [`crate::secret`]) and never go into backups.

use crate::files::{read_json, write_json};
use crate::secret;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotifyAccount {
    pub sp_dc: String,
    #[serde(default)]
    pub sp_key: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
}

fn path(dir: &Path) -> PathBuf {
    dir.join("spotify.json")
}

/// The browser profile used to sign in to Spotify.
pub fn spotify_browser_profile(dir: &Path) -> PathBuf {
    dir.join("browser_spotify_profile")
}

/// The saved sign-in, if it can be read on this PC.
pub fn load_spotify(dir: &Path) -> Option<SpotifyAccount> {
    let stored: SpotifyAccount = read_json(&path(dir)).ok()??;
    let open = |value: &str| match secret::unprotect(value) {
        Ok(v) => Some(v),
        Err(e) => {
            log::warn!("spotify cookie can't be read: {e}");
            None
        }
    };
    let account = SpotifyAccount {
        sp_dc: open(&stored.sp_dc)?,
        sp_key: open(&stored.sp_key)?,
        ..stored
    };
    (!account.sp_dc.is_empty()).then_some(account)
}

pub fn save_spotify(dir: &Path, account: &SpotifyAccount) -> io::Result<()> {
    let lock = |v: &str| secret::protect(v).map_err(io::Error::other);
    write_json(
        &path(dir),
        &SpotifyAccount {
            sp_dc: lock(&account.sp_dc)?,
            sp_key: lock(&account.sp_key)?,
            ..account.clone()
        },
    )
}

/// Signs out: deletes the sign-in and its browser profile.
pub fn clear_spotify(dir: &Path) {
    for result in [
        std::fs::remove_file(path(dir)),
        std::fs::remove_dir_all(spotify_browser_profile(dir)),
    ] {
        if let Err(e) = result
            && e.kind() != io::ErrorKind::NotFound
        {
            log::warn!("spotify sign out: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::temp_dir;

    #[test]
    fn cookies_are_encrypted_on_disk() {
        let dir = temp_dir("spotify");
        let account = SpotifyAccount {
            sp_dc: "cookie-value".into(),
            sp_key: "key-value".into(),
            name: Some("Ana".into()),
            avatar_url: None,
        };
        save_spotify(&dir, &account).unwrap();
        let text = std::fs::read_to_string(dir.join("spotify.json")).unwrap();
        assert!(!text.contains("cookie-value") && !text.contains("key-value"));
        assert_eq!(load_spotify(&dir), Some(account));
        clear_spotify(&dir);
        assert_eq!(load_spotify(&dir), None);
    }
}
