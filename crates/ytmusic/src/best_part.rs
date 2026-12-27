//! Where a song's best part starts: YouTube's "Most replayed" curve, or else the chorus of its
//! synced lyrics. Port of the phone app's `BestPart.kt`.

use crate::client::{USER_AGENT_WEB, YtMusic};
use crate::error::Error;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Duration;

const SKIP_HEAD_MS: i64 = 5_000;
const SKIP_TAIL_MS: i64 = 30_000;
const MIN_SONG_MS: i64 = 60_000;
const MIN_MARKERS: usize = 10;
/// How far above the curve around it a peak must be to count.
const MIN_RISE: f32 = 0.08;
const MIN_LIFT: f32 = 0.03;
const SMOOTH_HALF_MS: f64 = 4_500.0;
const TREND_HALF_MS: f64 = 45_000.0;
const TREND_FLOOR: f32 = 0.05;
const WEB_VERSION: &str = "2.20260601.00.00";

/// How much each `segment_ms` stretch of a video is replayed (0..1), start to end.
#[derive(Clone, Debug, PartialEq)]
pub struct Heatmap {
    pub segment_ms: i64,
    pub intensity: Vec<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BestPart {
    /// From YouTube's "Most replayed" curve.
    Replayed(Duration),
    /// The first chorus in the lyrics.
    Chorus(Duration),
}

impl BestPart {
    /// `lines` are the synced lyrics (start in ms and text), if there are any.
    pub fn find(
        heat: Option<&Heatmap>,
        lines: &[(i64, String)],
        duration: Option<Duration>,
    ) -> Option<Self> {
        let duration_ms = duration.map_or(0, |d| d.as_millis() as i64);
        let at = |ms: i64| Duration::from_millis(snap(ms, lines) as u64);
        if let Some(ms) = heat.and_then(|h| h.peak_ms(duration_ms)) {
            return Some(BestPart::Replayed(at(ms)));
        }
        chorus_ms(lines, duration_ms).map(|ms| BestPart::Chorus(at(ms)))
    }

    pub fn start(self) -> Duration {
        match self {
            BestPart::Replayed(d) | BestPart::Chorus(d) => d,
        }
    }
}

impl YtMusic {
    /// The "Most replayed" curve of a video, if YouTube has one.
    pub fn heatmap(&self, video_id: &str) -> Result<Option<Heatmap>, Error> {
        let body = json!({
            "context": { "client": {
                "clientName": "WEB", "clientVersion": WEB_VERSION, "hl": "en", "gl": "US"
            } },
            "videoId": video_id,
        });
        let mut response = self
            .agent
            .post("https://www.youtube.com/youtubei/v1/next")
            .query("prettyPrint", "false")
            .header("Content-Type", "application/json")
            .header("User-Agent", USER_AGENT_WEB)
            .header("Origin", "https://www.youtube.com")
            .header("X-YouTube-Client-Name", "1")
            .header("X-YouTube-Client-Version", WEB_VERSION)
            .send(body.to_string())?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(Error::Http(status));
        }
        let text = response
            .body_mut()
            .with_config()
            .limit(32 * 1024 * 1024)
            .read_to_string()?;
        Ok(parse_heatmap(&serde_json::from_str(&text)?))
    }
}

/// Every value stored under `key`, at any depth.
fn find_all<'a>(value: &'a Value, key: &str, found: &mut Vec<&'a Value>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                if k == key {
                    found.push(v);
                } else {
                    find_all(v, key, found);
                }
            }
        }
        Value::Array(list) => list.iter().for_each(|v| find_all(v, key, found)),
        _ => {}
    }
}

fn parse_heatmap(answer: &Value) -> Option<Heatmap> {
    let mut entities = Vec::new();
    find_all(answer, "macroMarkersListEntity", &mut entities);
    let list = entities
        .into_iter()
        .map(|e| &e["markersList"])
        .find(|l| l["markerType"] == "MARKER_TYPE_HEATMAP")?;
    let number = |v: &Value| {
        v.as_i64()
            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
    };
    let mut markers: Vec<(i64, i64, f32)> = list["markers"]
        .as_array()?
        .iter()
        .filter_map(|m| {
            Some((
                number(&m["startMillis"])?,
                number(&m["durationMillis"])?,
                m["intensityScoreNormalized"].as_f64()?.clamp(0.0, 1.0) as f32,
            ))
        })
        .collect();
    if markers.len() < MIN_MARKERS {
        return None;
    }
    markers.sort_by_key(|m| m.0);
    let mut lengths: Vec<i64> = markers.iter().map(|m| m.1).collect();
    lengths.sort_unstable();
    let segment_ms = lengths[lengths.len() / 2];
    (segment_ms > 0).then(|| Heatmap {
        segment_ms,
        intensity: markers.into_iter().map(|m| m.2).collect(),
    })
}

impl Heatmap {
    /// Start of the stretch that stands out most from the curve around it.
    fn peak_ms(&self, duration_ms: i64) -> Option<i64> {
        let n = self.intensity.len();
        let seg = self.segment_ms;
        let duration = if duration_ms > 0 {
            duration_ms
        } else {
            seg * n as i64
        };
        if duration < MIN_SONG_MS || n < MIN_MARKERS {
            return None;
        }
        // Everybody hears the start, so YouTube always gives it the top score: it says nothing,
        // and averaged with what follows it made a "best part" at second 5 of flat songs.
        let mut intensity = self.intensity.clone();
        intensity[0] = intensity[1];
        let half = ((SMOOTH_HALF_MS / seg as f64).round() as usize).max(1);
        let smooth: Vec<f32> = (0..n)
            .map(|i| {
                let near = &intensity[i.saturating_sub(half)..(i + half + 1).min(n)];
                near.iter().sum::<f32>() / near.len() as f32
            })
            .collect();
        let wide = ((TREND_HALF_MS / seg as f64).round() as usize).max(3);
        let trend: Vec<f32> = (0..n)
            .map(|i| {
                let mut near =
                    smooth[i.saturating_sub(wide).max(1)..(i + wide + 1).min(n)].to_vec();
                near.sort_by(f32::total_cmp);
                near[near.len() / 2]
            })
            .collect();
        let rise = |i: usize| smooth[i] / trend[i].max(TREND_FLOOR) - 1.0;
        let head = SKIP_HEAD_MS.max(2 * seg);
        let allowed = |i: usize| {
            let at = i as i64 * seg;
            at >= head && at <= duration - SKIP_TAIL_MS
        };
        let peak = (0..n)
            .filter(|i| allowed(*i))
            .max_by(|a, b| rise(*a).total_cmp(&rise(*b)))?;
        if rise(peak) < MIN_RISE || smooth[peak] - trend[peak] < MIN_LIFT {
            return None;
        }
        let floor = rise(peak) * 0.5;
        let mut start = peak;
        while start > 0 && allowed(start - 1) && rise(start - 1) >= floor {
            start -= 1;
        }
        let jump = (start..=peak)
            .find(|i| intensity[*i] / trend[*i].max(TREND_FLOOR) - 1.0 >= floor)
            .unwrap_or(start);
        Some(jump as i64 * seg)
    }
}

/// The first time the most repeated line comes, with the repeated lines just before it.
fn chorus_ms(lines: &[(i64, String)], duration_ms: i64) -> Option<i64> {
    if duration_ms > 0 && duration_ms < MIN_SONG_MS {
        return None;
    }
    let timed: Vec<(i64, String)> = lines
        .iter()
        .filter(|(ms, text)| *ms >= 0 && !text.trim().is_empty())
        .map(|(ms, text)| {
            let key: String = text
                .to_lowercase()
                .chars()
                .filter(|c| c.is_alphanumeric())
                .collect();
            (*ms, key)
        })
        .collect();
    if timed.len() < 4 {
        return None;
    }
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for (_, key) in timed.iter().filter(|(_, k)| k.chars().count() >= 4) {
        *counts.entry(key).or_default() += 1;
    }
    let most = counts.values().copied().max().filter(|m| *m >= 2)?;
    let count = |i: usize| counts.get(timed[i].1.as_str()).copied().unwrap_or(0);
    let limit = if duration_ms > 0 {
        duration_ms - SKIP_TAIL_MS
    } else {
        i64::MAX
    };
    let first = (0..timed.len())
        .find(|i| count(*i) == most && (SKIP_HEAD_MS..=limit).contains(&timed[*i].0))?;
    let mut start = first;
    while start > 0
        && first - start < 4
        && count(start - 1) >= 2.max(most - 1)
        && timed[start - 1].0 >= SKIP_HEAD_MS
    {
        start -= 1;
    }
    Some(timed[start].0)
}

/// Moves the spot to just before the line sung there, or a second earlier without lyrics.
fn snap(target: i64, lines: &[(i64, String)]) -> i64 {
    lines
        .iter()
        .map(|(ms, _)| *ms)
        .filter(|ms| *ms >= 0 && (target - 4_000..=target + 1_500).contains(ms))
        .min_by_key(|ms| (ms - target).abs() + if *ms > target { 1_500 } else { 0 })
        .map_or(target - 1_000, |ms| ms - 250)
        .max(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heat(peak: usize) -> Heatmap {
        // 100 stretches of 2 s: replayed at the start, flat, and a bump of 5 stretches.
        let intensity = (0..100)
            .map(|i| match i {
                0 => 1.0,
                i if (peak..peak + 5).contains(&i) => 0.9,
                _ => 0.3,
            })
            .collect();
        Heatmap {
            segment_ms: 2000,
            intensity,
        }
    }

    #[test]
    fn finds_the_bump_and_not_the_start() {
        let found = BestPart::find(Some(&heat(40)), &[], Some(Duration::from_secs(200)));
        let Some(BestPart::Replayed(at)) = found else {
            panic!("got {found:?}");
        };
        assert!((76..=81).contains(&at.as_secs()), "jumped to {at:?}");
        // A real shape: the start at the top and then nothing special.
        let mut flat = Heatmap {
            segment_ms: 1750,
            intensity: vec![0.49; 100],
        };
        flat.intensity[0] = 1.0;
        assert_eq!(BestPart::find(Some(&flat), &[], None), None);
    }

    #[test]
    fn snaps_to_the_line_sung_there() {
        let lines = vec![(79_000, "chorus".to_string()), (95_000, "more".into())];
        let found = BestPart::find(Some(&heat(40)), &lines, Some(Duration::from_secs(200)));
        assert_eq!(found.unwrap().start(), Duration::from_millis(78_750));
    }

    #[test]
    fn chorus_is_the_first_most_repeated_line() {
        let lines: Vec<(i64, String)> = [
            (10_000, "First verse here"),
            (20_000, "We go up"),
            (24_000, "La la la, love"),
            (40_000, "Second verse here"),
            (50_000, "We go up!"),
            (54_000, "La la la love"),
            (70_000, "La la la love"),
        ]
        .iter()
        .map(|(ms, t)| (*ms, t.to_string()))
        .collect();
        let found = BestPart::find(None, &lines, Some(Duration::from_secs(180)));
        assert_eq!(found, Some(BestPart::Chorus(Duration::from_millis(19_750))));
    }

    #[test]
    fn reads_youtubes_markers() {
        let markers: Vec<Value> = (0..12)
            .map(|i| {
                json!({ "startMillis": (i * 2630).to_string(), "durationMillis": "2630",
                        "intensityScoreNormalized": if i == 0 { json!(1) } else { json!(0.5) } })
            })
            .collect();
        let answer = json!({ "a": [ { "macroMarkersListEntity": { "markersList": {
            "markerType": "MARKER_TYPE_HEATMAP", "markers": markers } } } ] });
        let heat = parse_heatmap(&answer).unwrap();
        assert_eq!(heat.segment_ms, 2630);
        assert_eq!(heat.intensity.len(), 12);
        assert_eq!(heat.intensity[0], 1.0);
        assert_eq!(parse_heatmap(&json!({})), None);
    }
}
