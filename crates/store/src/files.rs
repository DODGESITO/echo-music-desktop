use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// `%USERPROFILE%\.echomusic`, or `ECHO_MUSIC_HOME` if set (used to test with a copy of the data).
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("ECHO_MUSIC_HOME") {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .unwrap_or_else(|| ".".into());
    PathBuf::from(home).join(".echomusic")
}

/// Reads a JSON file. Missing or empty file: `Ok(None)`. Unreadable JSON: the file is moved
/// aside (never deleted) and `Ok(None)` is returned so the app can start fresh.
pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    // Notepad and PowerShell may save with a byte order mark.
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    if text.trim().is_empty() {
        return Ok(None);
    }
    match serde_json::from_str(text) {
        Ok(value) => Ok(Some(value)),
        Err(error) => {
            let aside = path.with_extension(format!("json.broken-{}", crate::now_millis()));
            log::warn!(
                "{} is not valid ({error}); moving it to {}",
                path.display(),
                aside.display()
            );
            fs::rename(path, &aside)?;
            Ok(None)
        }
    }
}

/// Writes pretty JSON through a temporary file, so the old file stays whole until the new one is.
pub(crate) fn write_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(value).map_err(io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text)?;
    // On Windows, rename replaces an existing file.
    fs::rename(&tmp, path)
}

#[cfg(test)]
pub(crate) fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("echo-store-test-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn broken_file_is_moved_aside_not_lost() {
        let dir = temp_dir("broken");
        let path = dir.join("library.json");
        fs::write(&path, "{ not json").unwrap();
        let read: Option<Value> = read_json(&path).unwrap();
        assert!(read.is_none());
        assert!(!path.exists());
        let kept: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(kept.len(), 1);
        assert!(
            kept[0]
                .to_string_lossy()
                .starts_with("library.json.broken-")
        );
    }

    #[test]
    fn write_then_read() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("x.json");
        write_json(&path, &serde_json::json!({ "a": 1 })).unwrap();
        write_json(&path, &serde_json::json!({ "a": 2 })).unwrap();
        let v: Value = read_json(&path).unwrap().unwrap();
        assert_eq!(v["a"], 2);
        assert!(!dir.join("x.json.tmp").exists());
    }
}
