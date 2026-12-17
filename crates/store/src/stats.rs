//! Listening statistics for Echo Wrapped: `stats.json`, same file as the Kotlin `StatsStore`.

use crate::files::{read_json, write_json};
use crate::now_millis;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SongPlayRecord {
    pub song_id: String,
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub thumbnail: String,
    #[serde(default)]
    pub duration_seconds: u64,
    #[serde(default = "now_millis")]
    pub timestamp: i64,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StatsData {
    #[serde(default)]
    total_play_time_seconds: u64,
    #[serde(default)]
    total_plays_count: u64,
    #[serde(default)]
    song_play_counts: HashMap<String, u64>,
    #[serde(default)]
    song_cache: HashMap<String, SongPlayRecord>,
    #[serde(default)]
    artist_listening_seconds: HashMap<String, u64>,
    /// "YYYY-MM-DD" -> plays that day.
    #[serde(default)]
    daily_plays: HashMap<String, u64>,
    #[serde(flatten)]
    other: Map<String, Value>,
}

/// What Echo Wrapped shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WrappedSummary {
    pub total_minutes: u64,
    pub total_plays: u64,
    pub unique_songs: usize,
    pub unique_artists: usize,
    /// Days in a row with music, ending today.
    pub streak_days: u32,
    /// Name, minutes and share of all listening (0..1).
    pub top_artists: Vec<(String, u64, f32)>,
    /// Song and how many times it was played.
    pub top_songs: Vec<(SongPlayRecord, u64)>,
}

pub struct Stats {
    path: PathBuf,
    data: StatsData,
}

impl Stats {
    pub fn load(dir: &Path) -> io::Result<Self> {
        let path = dir.join("stats.json");
        let data = read_json(&path)?.unwrap_or_default();
        Ok(Stats { path, data })
    }

    /// Counts one play of a song. `today` is "YYYY-MM-DD".
    pub fn record(
        &mut self,
        mut song: SongPlayRecord,
        played_seconds: u64,
        today: &str,
    ) -> io::Result<()> {
        let played = played_seconds.max(1);
        if song.artist.is_empty() {
            song.artist = "Artista desconocido".into();
        }
        let data = &mut self.data;
        *data
            .song_play_counts
            .entry(song.song_id.clone())
            .or_default() += 1;
        *data
            .artist_listening_seconds
            .entry(song.artist.clone())
            .or_default() += played;
        *data.daily_plays.entry(today.to_string()).or_default() += 1;
        data.total_play_time_seconds += played;
        data.total_plays_count += 1;
        song.timestamp = now_millis();
        data.song_cache.insert(song.song_id.clone(), song);
        write_json(&self.path, &self.data)
    }

    pub fn reset(&mut self) -> io::Result<()> {
        self.data = StatsData::default();
        write_json(&self.path, &self.data)
    }

    /// `days_back(n)` gives the "YYYY-MM-DD" of n days ago (0 = today).
    pub fn summary(&self, days_back: impl Fn(u32) -> String) -> WrappedSummary {
        let data = &self.data;
        let artist_total = data.artist_listening_seconds.values().sum::<u64>().max(1);
        let mut artists: Vec<(&String, &u64)> = data.artist_listening_seconds.iter().collect();
        artists.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        let top_artists = artists
            .into_iter()
            .take(5)
            .map(|(name, sec)| {
                (
                    name.clone(),
                    sec / 60,
                    (*sec as f32 / artist_total as f32).min(1.0),
                )
            })
            .collect();
        let mut songs: Vec<(&String, &u64)> = data.song_play_counts.iter().collect();
        songs.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        let top_songs = songs
            .into_iter()
            .filter_map(|(id, count)| Some((data.song_cache.get(id)?.clone(), *count)))
            .take(10)
            .collect();
        let mut streak = 0;
        while data.daily_plays.contains_key(&days_back(streak)) {
            streak += 1;
        }
        WrappedSummary {
            total_minutes: data.total_play_time_seconds / 60,
            total_plays: data.total_plays_count,
            unique_songs: data.song_play_counts.len(),
            unique_artists: data.artist_listening_seconds.len(),
            streak_days: streak,
            top_artists,
            top_songs,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str, artist: &str) -> SongPlayRecord {
        SongPlayRecord {
            song_id: id.into(),
            title: id.into(),
            artist: artist.into(),
            thumbnail: String::new(),
            duration_seconds: 200,
            timestamp: 0,
        }
    }

    #[test]
    fn counts_plays_and_streaks() {
        let dir = std::env::temp_dir().join(format!("echo-stats-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("stats.json"),
            r#"{"totalPlayTimeSeconds":600,"totalPlaysCount":3,"songPlayCounts":{"a":3},
                "songCache":{"a":{"songId":"a","title":"A","artist":"X","thumbnail":"","durationSeconds":200,"timestamp":1}},
                "artistListeningSeconds":{"X":600},"dailyPlays":{"2026-12-16":3}}"#,
        )
        .unwrap();
        let mut stats = Stats::load(&dir).unwrap();
        stats.record(song("b", "Y"), 120, "2026-12-17").unwrap();
        stats.record(song("b", "Y"), 120, "2026-12-17").unwrap();
        let days = ["2026-12-17", "2026-12-16", "2026-12-15"];
        let summary = stats.summary(|n| days.get(n as usize).copied().unwrap_or("").to_string());
        assert_eq!(summary.total_plays, 5);
        assert_eq!(summary.total_minutes, 14);
        assert_eq!(summary.unique_songs, 2);
        assert_eq!(summary.streak_days, 2);
        assert_eq!(summary.top_artists[0].0, "X");
        assert_eq!(summary.top_songs[0].0.song_id, "a");
        assert_eq!(summary.top_songs[1].1, 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
