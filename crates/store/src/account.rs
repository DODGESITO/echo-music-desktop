//! `account.json`: the YouTube Music account (Kotlin `AccountStore`). The cookie is kept
//! encrypted on disk (see [`crate::secret`]) and in plain text only in memory.

use crate::files::{read_json, write_json};
use crate::secret;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::io;
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub name: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub channel_handle: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
    /// The `Cookie` header of music.youtube.com (plain text here, encrypted in the file).
    #[serde(default)]
    pub cookie: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn path(dir: &Path) -> std::path::PathBuf {
    dir.join("account.json")
}

/// The saved account, if any. A cookie that can't be decrypted (file copied from another PC or
/// user) counts as logged out, like the Kotlin app.
pub fn load_account(dir: &Path) -> Option<Account> {
    let stored: Account = read_json(&path(dir)).ok()??;
    let cookie = match secret::unprotect(&stored.cookie) {
        Ok(cookie) => cookie,
        Err(e) => {
            log::warn!("account cookie can't be read: {e}");
            return None;
        }
    };
    let account = Account {
        cookie,
        ..stored.clone()
    };
    // Older files kept the cookie in plain text: encrypt it now.
    if !account.cookie.is_empty()
        && !secret::is_protected(&stored.cookie)
        && let Err(e) = save_account(dir, &account)
    {
        log::warn!("account: {e}");
    }
    Some(account)
}

pub fn save_account(dir: &Path, account: &Account) -> io::Result<()> {
    let cookie = secret::protect(&account.cookie).map_err(io::Error::other)?;
    write_json(
        &path(dir),
        &Account {
            cookie,
            ..account.clone()
        },
    )
}

/// Logs out: deletes the account and the browser profile used to sign in.
pub fn clear_account(dir: &Path) {
    for result in [
        std::fs::remove_file(path(dir)),
        std::fs::remove_dir_all(dir.join("browser_auth_profile")),
    ] {
        if let Err(e) = result
            && e.kind() != io::ErrorKind::NotFound
        {
            log::warn!("logout: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::temp_dir;

    #[test]
    fn plain_cookie_from_old_file_gets_encrypted() {
        let dir = temp_dir("account");
        std::fs::write(
            dir.join("account.json"),
            r#"{ "name": "Ana", "email": "a@example.com", "cookie": "SAPISID=x; SID=y", "premium": true }"#,
        )
        .unwrap();
        let account = load_account(&dir).unwrap();
        assert_eq!(account.cookie, "SAPISID=x; SID=y");
        let text = std::fs::read_to_string(dir.join("account.json")).unwrap();
        assert!(text.contains("dpapi:"));
        assert!(!text.contains("SAPISID=x"));
        assert!(text.contains("premium"));
        assert_eq!(load_account(&dir).unwrap().cookie, "SAPISID=x; SID=y");
        clear_account(&dir);
        assert!(load_account(&dir).is_none());
    }
}
