//! SponsorBlock (sponsor.ajay.app): parts of YouTube videos the community marked to skip:
//! intros, endings, sponsors, self-promotion, "subscribe" reminders and the parts of a music
//! video without music. Port of the Kotlin `SponsorBlockService` (same categories).

use crate::{App, AppWindow, later, show_toast};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::thread;
use std::time::Duration;
use store::Flag;

const CATEGORIES: [&str; 6] = [
    "sponsor",
    "intro",
    "outro",
    "interaction",
    "selfpromo",
    "music_offtopic",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub start: Duration,
    pub end: Duration,
    pub category: String,
    pub uuid: String,
}

/// The song's segments and which ones were already skipped.
#[derive(Default)]
pub struct Sponsor {
    video_id: String,
    segments: Vec<Segment>,
    skipped: HashSet<String>,
    cache: HashMap<String, Vec<Segment>>,
}

pub fn parse(body: &str) -> Vec<Segment> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    items
        .iter()
        .filter(|item| item["actionType"].as_str().is_none_or(|a| a == "skip"))
        .filter_map(|item| {
            let start = item["segment"][0].as_f64()?;
            let end = item["segment"][1].as_f64()?;
            (end > start && start >= 0.0).then(|| Segment {
                start: Duration::from_secs_f64(start),
                end: Duration::from_secs_f64(end),
                category: item["category"].as_str().unwrap_or_default().into(),
                uuid: item["UUID"].as_str().unwrap_or_default().into(),
            })
        })
        .collect()
}

/// The segments of a video. `None` on a network error (try again next time); a video with no
/// segments gives an empty list (the server answers 404).
fn fetch(agent: &ureq::Agent, video_id: &str) -> Option<Vec<Segment>> {
    let categories = format!("[\"{}\"]", CATEGORIES.join("\",\""));
    let response = agent
        .get("https://sponsor.ajay.app/api/skipSegments")
        .query("videoID", video_id)
        .query("categories", &categories)
        .config()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(6)))
        .build()
        .call();
    match response {
        Ok(mut response) if response.status().is_success() => {
            let body = response.body_mut().read_to_string().ok()?;
            Some(parse(&body))
        }
        Ok(response) if response.status().as_u16() == 404 => Some(Vec::new()),
        Ok(_) | Err(_) => None,
    }
}

/// Spanish words for the "skipped" message.
fn label(category: &str) -> &'static str {
    match category {
        "intro" => "la intro",
        "outro" => "el final",
        "sponsor" => "un patrocinio",
        "selfpromo" => "una autopromoción",
        "interaction" => "un recordatorio de suscripción",
        "music_offtopic" => "una parte sin música",
        _ => "un segmento",
    }
}

/// A new song started: look up its segments (if the option is on).
pub fn load(app: &mut App, video_id: &str) {
    let sponsor = &mut app.sponsor;
    sponsor.video_id = video_id.to_string();
    sponsor.skipped.clear();
    sponsor.segments.clear();
    if !app.prefs.flag(Flag::SponsorBlock) {
        return;
    }
    if let Some(segments) = sponsor.cache.get(video_id) {
        sponsor.segments = segments.clone();
        return;
    }
    let (agent, id) = (app.agent.clone(), video_id.to_string());
    thread::spawn(move || {
        let Some(segments) = fetch(&agent, &id) else {
            return;
        };
        later(move |app, _| {
            if app.sponsor.cache.len() > 200 {
                app.sponsor.cache.clear();
            }
            app.sponsor.cache.insert(id.clone(), segments.clone());
            if app.sponsor.video_id == id {
                app.sponsor.segments = segments;
            }
        });
    });
}

/// Called a few times per second while playing: jumps over a marked part (each one once).
pub fn check(app: &mut App, ui: &AppWindow, position: Duration, duration: Duration) {
    let sponsor = &mut app.sponsor;
    let Some(segment) = sponsor
        .segments
        .iter()
        .find(|s| position >= s.start && position < s.end && !sponsor.skipped.contains(&s.uuid))
        .cloned()
    else {
        return;
    };
    sponsor.skipped.insert(segment.uuid.clone());
    // Never jump past the end of the song; let it finish instead.
    if !duration.is_zero() && segment.end + Duration::from_millis(500) >= duration {
        return;
    }
    app.engine.seek(segment.end);
    show_toast(
        ui,
        format!("SponsorBlock: se saltó {}.", label(&segment.category)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_skip_segments_only() {
        let body = r#"[
            {"segment":[0,12.5],"category":"intro","actionType":"skip","UUID":"a"},
            {"segment":[30,31],"category":"sponsor","actionType":"mute","UUID":"b"},
            {"segment":[50,40],"category":"outro","actionType":"skip","UUID":"c"},
            {"segment":[200,215],"category":"music_offtopic","UUID":"d"}
        ]"#;
        let segments = parse(body);
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].end, Duration::from_millis(12_500));
        assert_eq!(segments[1].category, "music_offtopic");
        assert!(parse("not json").is_empty());
    }
}
