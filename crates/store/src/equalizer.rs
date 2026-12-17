//! `equalizer.json`: whether the equalizer is on, the preset chosen and the ten band gains
//! (dB). Same file and fields as the Kotlin app's `EqualizerStore`.

use crate::files::{read_json, write_json};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::io;
use std::path::Path;

/// Presets of the Kotlin app, in its order: name and the ten gains.
pub const PRESETS: [(&str, [f32; 10]); 8] = [
    ("Plano", [0.0; 10]),
    (
        "Bass Boost",
        [7.0, 6.0, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    ),
    (
        "Treble Boost",
        [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 3.0, 5.0, 7.0, 8.0],
    ),
    (
        "Electrónica",
        [6.0, 5.0, 2.0, 0.0, -2.0, 2.0, 1.0, 3.0, 5.0, 6.0],
    ),
    ("Rock", [5.0, 4.0, 2.0, -1.0, -2.0, 0.0, 2.0, 4.0, 5.0, 5.0]),
    ("Pop", [-1.0, 2.0, 4.0, 4.0, 2.0, -1.0, -1.0, 1.0, 3.0, 4.0]),
    (
        "Vocal",
        [-2.0, -3.0, -1.0, 2.0, 5.0, 5.0, 4.0, 2.0, 0.0, -1.0],
    ),
    (
        "Nothing 5.0",
        [5.0, 4.0, 1.0, 0.0, 2.0, 1.0, 3.0, 4.0, 5.0, 4.0],
    ),
];

/// Name shown when the bands don't match any preset.
pub const CUSTOM: &str = "Personalizado";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EqualizerSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_preset")]
    pub current_preset_name: String,
    #[serde(default)]
    pub band_gains: Vec<f32>,
    /// Fields of a newer version, kept as they were.
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

fn default_preset() -> String {
    "Plano".into()
}

impl Default for EqualizerSettings {
    fn default() -> Self {
        EqualizerSettings {
            enabled: false,
            current_preset_name: default_preset(),
            band_gains: vec![0.0; 10],
            other: Map::new(),
        }
    }
}

impl EqualizerSettings {
    pub fn load(dir: &Path) -> io::Result<Self> {
        let mut settings: EqualizerSettings =
            read_json(&dir.join("equalizer.json"))?.unwrap_or_default();
        settings.band_gains.resize(10, 0.0);
        Ok(settings)
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        write_json(&dir.join("equalizer.json"), self)
    }

    /// The ten gains, always ten.
    pub fn gains(&self) -> [f32; 10] {
        std::array::from_fn(|i| self.band_gains.get(i).copied().unwrap_or(0.0))
    }

    pub fn apply_preset(&mut self, name: &str) {
        if let Some((name, gains)) = PRESETS.iter().find(|(n, _)| *n == name) {
            self.current_preset_name = (*name).into();
            self.band_gains = gains.to_vec();
        }
    }

    /// Moves one band; the preset name becomes the one these bands match, if any.
    pub fn set_band(&mut self, band: usize, gain: f32) {
        self.band_gains.resize(10, 0.0);
        if let Some(slot) = self.band_gains.get_mut(band) {
            *slot = (gain * 2.0).round() / 2.0;
        }
        let gains = self.gains();
        self.current_preset_name = PRESETS
            .iter()
            .find(|(_, g)| *g == gains)
            .map_or(CUSTOM, |(n, _)| n)
            .into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_kotlin_file_and_keeps_unknown_fields() {
        let dir = std::env::temp_dir().join(format!("echo-eq-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("equalizer.json"),
            r#"{"enabled":true,"currentPresetName":"Rock","bandGains":[5,4,2,-1,-2,0,2,4,5,5],"later":1}"#,
        )
        .unwrap();
        let mut eq = EqualizerSettings::load(&dir).unwrap();
        assert!(eq.enabled);
        assert_eq!(eq.gains()[0], 5.0);
        eq.set_band(0, 3.2);
        assert_eq!(eq.current_preset_name, CUSTOM);
        assert_eq!(eq.gains()[0], 3.0);
        eq.apply_preset("Pop");
        eq.save(&dir).unwrap();
        let text = std::fs::read_to_string(dir.join("equalizer.json")).unwrap();
        assert!(text.contains("\"later\""));
        assert!(
            text.contains("\"currentPresetName\": \"Pop\"")
                || text.contains("\"currentPresetName\":\"Pop\"")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
