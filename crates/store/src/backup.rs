//! Backups as a .zip of the data files, same format as the Kotlin `BackupService` (so a backup
//! made by either version restores in the other). Never included: the YouTube account,
//! downloads and the encrypted keys (only this Windows user can read them anyway).

use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

/// Files that go into a backup (all in the data folder).
pub const BACKUP_FILES: [&str; 7] = [
    "playlists.json",
    "library.json",
    "stats.json",
    "preferences.json",
    "equalizer.json",
    "blocked.json",
    "recognition_history.json",
];

/// Encrypted for this Windows user: never exported, and kept from this PC on restore.
const SECRET_KEYS: [&str; 5] = [
    "translationApiKey",
    "listenBrainzToken",
    "lastFmSecret",
    "lastFmSessionKey",
    "lastFmUsername",
];

const MAX_ENTRY_BYTES: u64 = 50 * 1024 * 1024;

fn other(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

/// Writes the backup to `target`. Returns the files it holds.
pub fn export(dir: &Path, target: &Path) -> io::Result<Vec<String>> {
    let mut entries = Vec::new();
    for name in BACKUP_FILES {
        let Ok(bytes) = std::fs::read(dir.join(name)) else {
            continue;
        };
        let bytes = if name == "preferences.json" {
            strip_secrets(&bytes)
        } else {
            bytes
        };
        entries.push((name, bytes));
    }
    if entries.is_empty() {
        return Err(other("No hay datos para respaldar"));
    }
    let mut zip = zip::ZipWriter::new(File::create(target)?);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, bytes) in &entries {
        zip.start_file(*name, options)
            .map_err(|e| other(e.to_string()))?;
        zip.write_all(bytes)?;
    }
    zip.finish().map_err(|e| other(e.to_string()))?;
    Ok(entries.iter().map(|(n, _)| n.to_string()).collect())
}

/// Restores a backup. Only known file names are taken, each must be valid JSON, and nothing is
/// written unless all are valid. Returns the files restored.
pub fn import(dir: &Path, source: &Path) -> io::Result<Vec<String>> {
    let mut archive = zip::ZipArchive::new(File::open(source)?)
        .map_err(|_| other("El archivo no es una copia de seguridad de Echo Music"))?;
    let mut entries: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for i in 0..archive.len() {
        let entry = archive.by_index(i).map_err(|e| other(e.to_string()))?;
        let Ok(name) = entry.name().map(|n| n.to_string()) else {
            continue;
        };
        if entry.is_dir() || !BACKUP_FILES.contains(&name.as_str()) {
            continue;
        }
        let mut bytes = Vec::new();
        entry.take(MAX_ENTRY_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_ENTRY_BYTES {
            return Err(other(format!("{name} es demasiado grande")));
        }
        let text = String::from_utf8_lossy(&bytes);
        serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}'))
            .map_err(|_| other(format!("{name} está dañado")))?;
        entries.insert(name, bytes);
    }
    if entries.is_empty() {
        return Err(other(
            "El archivo no es una copia de seguridad de Echo Music",
        ));
    }
    std::fs::create_dir_all(dir)?;
    for (name, bytes) in &entries {
        let target = dir.join(name);
        let bytes = if name == "preferences.json" {
            keep_local_secrets(bytes, &target)
        } else {
            bytes.clone()
        };
        let temp = dir.join(format!("{name}.restore"));
        std::fs::write(&temp, bytes)?;
        std::fs::rename(&temp, &target)?;
    }
    Ok(entries.into_keys().collect())
}

fn parse_object(bytes: &[u8]) -> Option<Map<String, Value>> {
    let text = String::from_utf8_lossy(bytes);
    match serde_json::from_str(text.trim_start_matches('\u{feff}')) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

fn strip_secrets(bytes: &[u8]) -> Vec<u8> {
    let Some(mut map) = parse_object(bytes) else {
        return bytes.to_vec();
    };
    for key in SECRET_KEYS {
        map.remove(key);
    }
    serde_json::to_vec_pretty(&map).unwrap_or_else(|_| bytes.to_vec())
}

fn keep_local_secrets(restored: &[u8], current: &Path) -> Vec<u8> {
    let Some(mut map) = parse_object(restored) else {
        return restored.to_vec();
    };
    let local = std::fs::read(current)
        .ok()
        .and_then(|b| parse_object(&b))
        .unwrap_or_default();
    for key in SECRET_KEYS {
        map.remove(key);
        if let Some(value) = local.get(key).filter(|v| !v.is_object() && !v.is_array()) {
            map.insert(key.to_string(), value.clone());
        }
    }
    serde_json::to_vec_pretty(&map).unwrap_or_else(|_| restored.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_without_secrets() {
        let base = std::env::temp_dir().join(format!("echo-backup-{}", std::process::id()));
        let (from, to) = (base.join("from"), base.join("to"));
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(from.join("library.json"), r#"{"favorites":[]}"#).unwrap();
        std::fs::write(
            from.join("preferences.json"),
            r#"{"volume":0.5,"lastFmSecret":"dpapi:abc"}"#,
        )
        .unwrap();
        std::fs::write(from.join("account.json"), r#"{"cookie":"x"}"#).unwrap();
        std::fs::write(
            to.join("preferences.json"),
            r#"{"lastFmSecret":"dpapi:mine"}"#,
        )
        .unwrap();
        let zip_path = base.join("copia.zip");
        let files = export(&from, &zip_path).unwrap();
        assert_eq!(files, ["library.json", "preferences.json"]);
        let restored = import(&to, &zip_path).unwrap();
        assert_eq!(restored, ["library.json", "preferences.json"]);
        let prefs = std::fs::read_to_string(to.join("preferences.json")).unwrap();
        assert!(prefs.contains("0.5") && prefs.contains("dpapi:mine") && !prefs.contains("abc"));
        assert!(!to.join("account.json").exists());
        std::fs::remove_dir_all(&base).unwrap();
    }
}
