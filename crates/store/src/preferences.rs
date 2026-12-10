//! `preferences.json` (Kotlin `PreferencesStore`). Kept as raw JSON: this version only reads and
//! changes the keys it uses and writes every other setting back untouched.

use crate::files::{read_json, write_json};
use serde_json::{Map, Value};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepeatMode {
    Off,
    All,
    One,
}

impl RepeatMode {
    pub fn as_str(self) -> &'static str {
        match self {
            RepeatMode::Off => "OFF",
            RepeatMode::All => "ALL",
            RepeatMode::One => "ONE",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "OFF" => RepeatMode::Off,
            "ONE" => RepeatMode::One,
            _ => RepeatMode::All,
        }
    }

    /// Off → All → One → Off, like the repeat button.
    pub fn next(self) -> Self {
        match self {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        }
    }
}

pub struct Preferences {
    path: PathBuf,
    values: Map<String, Value>,
}

impl Preferences {
    pub fn load(dir: &Path) -> io::Result<Self> {
        let path = dir.join("preferences.json");
        let values = match read_json::<Value>(&path)? {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        };
        Ok(Preferences { path, values })
    }

    fn f64_or(&self, key: &str, default: f64) -> f64 {
        self.values
            .get(key)
            .and_then(Value::as_f64)
            .unwrap_or(default)
    }

    fn bool_or(&self, key: &str, default: bool) -> bool {
        self.values
            .get(key)
            .and_then(Value::as_bool)
            .unwrap_or(default)
    }

    /// 0..1, default 0.8 as in the Kotlin app.
    pub fn volume(&self) -> f32 {
        self.f64_or("volume", 0.8).clamp(0.0, 1.0) as f32
    }

    pub fn shuffle(&self) -> bool {
        self.bool_or("isShuffle", false)
    }

    pub fn repeat_mode(&self) -> RepeatMode {
        RepeatMode::parse(
            self.values
                .get("repeatMode")
                .and_then(Value::as_str)
                .unwrap_or("ALL"),
        )
    }

    /// "Pausar historial" in settings.
    pub fn pause_history(&self) -> bool {
        self.bool_or("pauseHistory", false)
    }

    pub fn window_size(&self) -> (u32, u32) {
        (
            self.f64_or("windowWidth", 1280.0) as u32,
            self.f64_or("windowHeight", 800.0) as u32,
        )
    }

    pub fn set_volume(&mut self, volume: f32) {
        // Rounded so the file does not fill with float noise.
        let v = (f64::from(volume.clamp(0.0, 1.0)) * 1000.0).round() / 1000.0;
        self.values.insert("volume".into(), Value::from(v));
    }

    pub fn set_shuffle(&mut self, on: bool) {
        self.values.insert("isShuffle".into(), Value::from(on));
    }

    pub fn set_repeat_mode(&mut self, mode: RepeatMode) {
        self.values
            .insert("repeatMode".into(), Value::from(mode.as_str()));
    }

    pub fn save(&self) -> io::Result<()> {
        write_json(&self.path, &self.values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::temp_dir;

    #[test]
    fn changes_only_its_keys() {
        let dir = temp_dir("prefs");
        std::fs::write(
            dir.join("preferences.json"),
            r#"{ "windowX": 350, "volume": 0.5, "repeatMode": "ONE", "lastFmUsername": "me", "lastUpdateCheck": 1796133888706 }"#,
        )
        .unwrap();
        let mut p = Preferences::load(&dir).unwrap();
        assert_eq!(p.volume(), 0.5);
        assert_eq!(p.repeat_mode(), RepeatMode::One);
        assert!(!p.shuffle());
        p.set_volume(0.33333);
        p.set_shuffle(true);
        p.set_repeat_mode(RepeatMode::Off);
        p.save().unwrap();
        let v: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("preferences.json")).unwrap())
                .unwrap();
        assert_eq!(v["volume"], 0.333);
        assert_eq!(v["isShuffle"], true);
        assert_eq!(v["repeatMode"], "OFF");
        assert_eq!(v["lastFmUsername"], "me");
        assert_eq!(v["lastUpdateCheck"], 1796133888706u64);
    }

    #[test]
    fn defaults_without_file() {
        let p = Preferences::load(&temp_dir("prefs-empty")).unwrap();
        assert_eq!(p.volume(), 0.8);
        assert_eq!(p.repeat_mode(), RepeatMode::All);
        assert_eq!(RepeatMode::Off.next(), RepeatMode::All);
    }
}
