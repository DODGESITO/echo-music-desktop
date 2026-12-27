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

/// Lyrics translation service chosen in Ajustes (the user's own API key).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TranslationSettings {
    /// OPENROUTER, DEEPL, MISTRAL or KILO (free, no key).
    pub provider: String,
    /// Target language code, for example "es" or "pt-BR".
    pub language: String,
    pub model: String,
    pub base_url: String,
    /// Plain key in memory; stored encrypted (DPAPI) in the file.
    pub api_key: String,
}

/// On/off options of the window and the system (Ajustes → Ventana y sistema).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flag {
    /// Closing the window keeps playing in the tray.
    MinimizeToTray,
    /// When started with Windows, stay in the tray.
    StartMinimized,
    DynamicIsland,
    /// Hide the island while a game or video is full screen.
    IslandHideFullscreen,
    /// Show the island (as a clock) when nothing is playing.
    IslandShowIdle,
    /// "Listening to" on Discord.
    DiscordPresence,
    /// Skip intros, sponsors and non-music parts marked on SponsorBlock.
    SponsorBlock,
    /// Content filters: songs marked explicit, music videos instead of songs.
    HideExplicit,
    HideVideoSongs,
    /// The animated cover (Canvas) in the expanded player.
    ShowCanvas,
    /// Look for new versions on GitHub, and install them silently when Echo Music closes.
    CheckUpdates,
    AutoInstallUpdates,
    /// The keyboard's play/next/previous keys work while another program is in front.
    GlobalMediaKeys,
    /// A song that can't be loaded or played is skipped.
    AutoSkipOnError,
    /// Hide YouTube Shorts lists from Home and search.
    HideShorts,
    /// Music Flow: play as soon as a song shows, go on when it ends, show its lyric line, and
    /// leave out songs heard lately.
    FlowAutoplay,
    FlowAutoNext,
    FlowLyrics,
    FlowHideRecent,
    /// Pause when the headphones go away, and go on when the same ones come back.
    PauseOnHeadphonesDisconnect,
    ResumeOnHeadphonesReconnect,
    /// The PC doesn't go to sleep while music plays.
    KeepAwake,
    /// Skipped songs fade out instead of being cut.
    SmoothSkip,
}

impl Flag {
    fn key(self) -> &'static str {
        match self {
            Flag::MinimizeToTray => "minimizeToTray",
            Flag::StartMinimized => "startMinimized",
            Flag::DynamicIsland => "dynamicIsland",
            Flag::IslandHideFullscreen => "islandHideFullscreen",
            Flag::IslandShowIdle => "islandShowIdle",
            Flag::DiscordPresence => "discordPresence",
            Flag::SponsorBlock => "sponsorBlock",
            Flag::HideExplicit => "hideExplicit",
            Flag::HideVideoSongs => "hideVideoSongs",
            Flag::ShowCanvas => "showCanvas",
            Flag::CheckUpdates => "checkUpdates",
            Flag::AutoInstallUpdates => "autoInstallUpdates",
            Flag::GlobalMediaKeys => "globalMediaKeys",
            Flag::AutoSkipOnError => "autoSkipOnError",
            Flag::HideShorts => "hideShorts",
            Flag::FlowAutoplay => "flowAutoplay",
            Flag::FlowAutoNext => "flowAutoNext",
            Flag::FlowLyrics => "flowLyrics",
            Flag::FlowHideRecent => "flowHideRecent",
            Flag::PauseOnHeadphonesDisconnect => "pauseOnHeadphonesDisconnect",
            Flag::ResumeOnHeadphonesReconnect => "resumeOnHeadphonesReconnect",
            Flag::KeepAwake => "keepAwake",
            Flag::SmoothSkip => "smoothSkip",
        }
    }

    /// Same defaults as the Kotlin app.
    fn default(self) -> bool {
        !matches!(
            self,
            Flag::SponsorBlock | Flag::HideExplicit | Flag::HideVideoSongs | Flag::HideShorts
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScrobbleSettings {
    pub listenbrainz_token: String,
    pub lastfm_api_key: String,
    pub lastfm_secret: String,
    pub lastfm_session_key: String,
    pub lastfm_username: String,
}

impl ScrobbleSettings {
    pub fn listenbrainz_on(&self) -> bool {
        !self.listenbrainz_token.is_empty()
    }

    pub fn lastfm_on(&self) -> bool {
        !self.lastfm_api_key.is_empty()
            && !self.lastfm_secret.is_empty()
            && !self.lastfm_session_key.is_empty()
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

    /// "LOW", "MEDIUM", "HIGH" or "MAX". The Kotlin app only knows LOW and HIGH, and reads the
    /// others as HIGH.
    pub fn audio_quality(&self) -> String {
        self.str_or("audioQuality", "HIGH")
    }

    pub fn set_audio_quality(&mut self, quality: &str) {
        self.values
            .insert("audioQuality".into(), Value::from(quality));
    }

    /// Id of the chosen audio device ("" = the one Windows uses).
    pub fn audio_output(&self) -> String {
        self.str_or("audioOutput", "")
    }

    pub fn set_audio_output(&mut self, id: &str) {
        self.values.insert("audioOutput".into(), Value::from(id));
    }

    /// Language and country of YouTube Music content ("" = same as Windows).
    pub fn content_locale(&self) -> (String, String) {
        (
            self.str_or("contentLanguage", ""),
            self.str_or("contentCountry", ""),
        )
    }

    pub fn set_content_locale(&mut self, language: &str, country: &str) {
        self.values
            .insert("contentLanguage".into(), Value::from(language));
        self.values
            .insert("contentCountry".into(), Value::from(country));
    }

    /// Version the user chose to skip in the update notice.
    pub fn skipped_update(&self) -> String {
        self.str_or("skippedUpdateVersion", "")
    }

    pub fn set_skipped_update(&mut self, version: &str) {
        self.values
            .insert("skippedUpdateVersion".into(), Value::from(version));
    }

    /// "Pausar historial" in settings.
    pub fn pause_history(&self) -> bool {
        self.bool_or("pauseHistory", false)
    }

    pub fn set_pause_history(&mut self, on: bool) {
        self.values.insert("pauseHistory".into(), Value::from(on));
    }

    pub fn window_size(&self) -> (u32, u32) {
        (
            self.f64_or("windowWidth", 1280.0) as u32,
            self.f64_or("windowHeight", 800.0) as u32,
        )
    }

    pub fn flag(&self, flag: Flag) -> bool {
        self.bool_or(flag.key(), flag.default())
    }

    pub fn set_flag(&mut self, flag: Flag, on: bool) {
        self.values.insert(flag.key().into(), Value::from(on));
    }

    /// Last place of the mini player on screen.
    pub fn mini_player_position(&self) -> Option<(i32, i32)> {
        let x = self.values.get("miniPlayerX")?.as_i64()?;
        let y = self.values.get("miniPlayerY")?.as_i64()?;
        Some((x as i32, y as i32))
    }

    pub fn set_mini_player_position(&mut self, x: i32, y: i32) {
        self.values.insert("miniPlayerX".into(), Value::from(x));
        self.values.insert("miniPlayerY".into(), Value::from(y));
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

    fn str_or(&self, key: &str, default: &str) -> String {
        self.values
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or(default)
            .to_string()
    }

    /// Latin-letters line under Japanese, Korean, Chinese, Cyrillic… lyrics.
    pub fn lyrics_romanize(&self) -> bool {
        self.bool_or("lyricsRomanize", true)
    }

    pub fn set_lyrics_romanize(&mut self, on: bool) {
        self.values.insert("lyricsRomanize".into(), Value::from(on));
    }

    /// Translate lyrics as soon as they load.
    pub fn lyrics_auto_translate(&self) -> bool {
        self.bool_or("lyricsAutoTranslate", false)
    }

    pub fn set_lyrics_auto_translate(&mut self, on: bool) {
        self.values
            .insert("lyricsAutoTranslate".into(), Value::from(on));
    }

    pub fn translation(&self) -> TranslationSettings {
        let stored = self.str_or("translationApiKey", "");
        let api_key = if crate::secret::is_protected(&stored) {
            crate::secret::unprotect(&stored).unwrap_or_default()
        } else {
            stored
        };
        // Without a key only the free service works; it is what a new user gets.
        let default = if api_key.is_empty() {
            "KILO"
        } else {
            "OPENROUTER"
        };
        TranslationSettings {
            provider: self.str_or("translationProvider", default),
            language: self.str_or("translationLanguage", "es"),
            model: self.str_or("translationModel", ""),
            base_url: self.str_or("translationBaseUrl", ""),
            api_key,
        }
    }

    pub fn set_translation(&mut self, t: &TranslationSettings) -> Result<(), String> {
        let key = t.api_key.trim();
        let stored = if key.is_empty() {
            String::new()
        } else {
            crate::secret::protect(key)?
        };
        for (name, value) in [
            ("translationProvider", t.provider.as_str()),
            ("translationLanguage", t.language.trim()),
            ("translationModel", t.model.trim()),
            ("translationBaseUrl", t.base_url.trim()),
            ("translationApiKey", stored.as_str()),
        ] {
            self.values.insert(name.into(), Value::from(value));
        }
        Ok(())
    }

    /// Loudness normalization with the level YouTube reports for each song (Kotlin default on).
    pub fn normalize_audio(&self) -> bool {
        self.bool_or("normalizeAudio", true)
    }

    /// "Escuchar juntos": name shown to the room, server and whether joins are approved alone.
    pub fn together(&self) -> (String, String, bool) {
        (
            self.str_or("listenTogetherUsername", ""),
            self.str_or("listenTogetherServerUrl", ""),
            self.bool_or("listenTogetherAutoApprove", false),
        )
    }

    pub fn set_together(&mut self, username: &str, server: &str, auto_approve: bool) {
        self.values
            .insert("listenTogetherUsername".into(), Value::from(username));
        self.values
            .insert("listenTogetherServerUrl".into(), Value::from(server));
        self.values.insert(
            "listenTogetherAutoApprove".into(),
            Value::from(auto_approve),
        );
    }

    pub fn set_normalize_audio(&mut self, on: bool) {
        self.values.insert("normalizeAudio".into(), Value::from(on));
    }

    /// Apariencia: accent (RED, BLUE, …) and background (DARK, BLACK, GRAPHITE) names.
    pub fn theme(&self) -> (String, String) {
        (
            self.str_or("themeAccent", "RED"),
            self.str_or("themeBackground", "DARK"),
        )
    }

    pub fn set_theme(&mut self, accent: &str, background: &str) {
        self.values
            .insert("themeAccent".into(), Value::from(accent));
        self.values
            .insert("themeBackground".into(), Value::from(background));
    }

    /// QUIET, NORMAL, LOUD or AGGRESSIVE, as in the Kotlin app.
    pub fn loudness_preset(&self) -> String {
        let preset = self.str_or("loudnessPreset", "NORMAL");
        match preset.as_str() {
            "QUIET" | "NORMAL" | "LOUD" | "AGGRESSIVE" => preset,
            _ => "NORMAL".into(),
        }
    }

    pub fn set_loudness_preset(&mut self, preset: &str) {
        self.values
            .insert("loudnessPreset".into(), Value::from(preset));
    }

    /// 0.5 to 2.0.
    pub fn playback_speed(&self) -> f32 {
        self.f64_or("playbackSpeed", 1.0).clamp(0.5, 2.0) as f32
    }

    pub fn set_playback_speed(&mut self, speed: f32) {
        let speed = ((speed.clamp(0.5, 2.0) * 100.0).round() / 100.0) as f64;
        self.values
            .insert("playbackSpeed".into(), Value::from(speed));
    }

    /// Seconds of fade between songs, 0 to 15 (the Kotlin app starts at 3).
    pub fn crossfade_seconds(&self) -> u32 {
        self.f64_or("crossfadeSeconds", 3.0).clamp(0.0, 15.0) as u32
    }

    pub fn set_crossfade_seconds(&mut self, seconds: u32) {
        self.values
            .insert("crossfadeSeconds".into(), Value::from(seconds.min(15)));
    }

    /// Last.fm and ListenBrainz keys, decrypted (empty = not set).
    pub fn scrobble(&self) -> ScrobbleSettings {
        let reveal =
            |key: &str| crate::secret::unprotect(&self.str_or(key, "")).unwrap_or_default();
        ScrobbleSettings {
            listenbrainz_token: reveal("listenBrainzToken"),
            lastfm_api_key: self.str_or("lastFmApiKey", ""),
            lastfm_secret: reveal("lastFmSecret"),
            lastfm_session_key: reveal("lastFmSessionKey"),
            lastfm_username: self.str_or("lastFmUsername", ""),
        }
    }

    /// Saves the keys; secrets are encrypted like the Kotlin app does.
    pub fn set_scrobble(&mut self, s: &ScrobbleSettings) -> Result<(), String> {
        let values = [
            (
                "listenBrainzToken",
                crate::secret::protect(s.listenbrainz_token.trim())?,
            ),
            ("lastFmApiKey", s.lastfm_api_key.trim().to_string()),
            (
                "lastFmSecret",
                crate::secret::protect(s.lastfm_secret.trim())?,
            ),
            (
                "lastFmSessionKey",
                crate::secret::protect(s.lastfm_session_key.trim())?,
            ),
            ("lastFmUsername", s.lastfm_username.trim().to_string()),
        ];
        for (name, value) in values {
            self.values.insert(name.into(), Value::from(value));
        }
        Ok(())
    }

    /// Folders scanned for music files on this PC.
    pub fn local_music_folders(&self) -> Vec<String> {
        self.values
            .get("localMusicFolders")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn set_local_music_folders(&mut self, folders: &[String]) {
        self.values
            .insert("localMusicFolders".into(), Value::from(folders.to_vec()));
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

    #[cfg(windows)]
    #[test]
    fn translation_key_is_stored_encrypted() {
        let dir = temp_dir("translation");
        let mut p = Preferences::load(&dir).unwrap();
        let t = TranslationSettings {
            provider: "DEEPL".into(),
            language: "en".into(),
            api_key: "test-key:fx".into(),
            ..Default::default()
        };
        p.set_translation(&t).unwrap();
        p.save().unwrap();
        let raw = std::fs::read_to_string(dir.join("preferences.json")).unwrap();
        assert!(!raw.contains("test-key"));
        assert_eq!(Preferences::load(&dir).unwrap().translation(), t);
    }
}
