use crate::client::{WEB_REMIX, YtMusic};
use crate::error::Error;
use serde_json::{Value, json};
use std::time::Duration;

/// `params` for the "Songs" filter of the search page.
const FILTER_SONGS: &str = "EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D";

#[derive(Clone, Debug, PartialEq)]
pub struct Song {
    pub video_id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub duration: Option<Duration>,
    /// Largest thumbnail YouTube listed.
    pub thumbnail: Option<String>,
    pub explicit: bool,
}

impl Song {
    pub fn artists_text(&self) -> String {
        self.artists.join(", ")
    }

    /// Thumbnail URL resized to about `px` pixels (Google image URLs accept a size suffix).
    pub fn thumbnail_sized(&self, px: u32) -> Option<String> {
        self.thumbnail
            .as_deref()
            .map(|url| resize_thumbnail(url, px))
    }
}

pub fn resize_thumbnail(url: &str, px: u32) -> String {
    if url.contains("googleusercontent.com")
        && let Some(eq) = url.rfind('=')
    {
        return format!("{}=w{px}-h{px}-l90-rj", &url[..eq]);
    }
    url.to_string()
}

impl YtMusic {
    /// Searches songs only (the "Songs" tab of YouTube Music).
    pub fn search_songs(&self, query: &str) -> Result<Vec<Song>, Error> {
        let body = json!({ "query": query, "params": FILTER_SONGS.replace("%3D", "=") });
        let response = self.post("search", &WEB_REMIX, body)?;
        Ok(parse_search_songs(&response))
    }
}

pub(crate) fn parse_search_songs(response: &Value) -> Vec<Song> {
    let sections = response["contents"]["tabbedSearchResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]
        ["sectionListRenderer"]["contents"]
        .as_array();
    let mut songs = Vec::new();
    for section in sections.into_iter().flatten() {
        let items = section["musicShelfRenderer"]["contents"].as_array();
        for item in items.into_iter().flatten() {
            if let Some(song) = parse_song(&item["musicResponsiveListItemRenderer"]) {
                songs.push(song);
            }
        }
    }
    songs
}

fn flex_runs(renderer: &Value, column: usize) -> &[Value] {
    renderer["flexColumns"][column]["musicResponsiveListItemFlexColumnRenderer"]["text"]["runs"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// Splits runs at the " • " separators: `[artists] • [album] • [duration]`.
fn split_by_separator(runs: &[Value]) -> Vec<Vec<&Value>> {
    let mut groups = vec![Vec::new()];
    for run in runs {
        if run["text"].as_str() == Some(" • ") {
            groups.push(Vec::new());
        } else {
            groups.last_mut().unwrap().push(run);
        }
    }
    groups
}

fn parse_song(r: &Value) -> Option<Song> {
    if r.is_null() {
        return None;
    }
    let title_runs = flex_runs(r, 0);
    let video_id =
        [
            &r["playlistItemData"]["videoId"],
            &r["navigationEndpoint"]["watchEndpoint"]["videoId"],
            &r["overlay"]["musicItemThumbnailOverlayRenderer"]["content"]["musicPlayButtonRenderer"]
                ["playNavigationEndpoint"]["watchEndpoint"]["videoId"],
            title_runs
                .first()
                .map(|run| &run["navigationEndpoint"]["watchEndpoint"]["videoId"])
                .unwrap_or(&Value::Null),
        ]
        .into_iter()
        .find_map(Value::as_str)?
        .to_string();
    let title = title_runs.first()?["text"].as_str()?.trim().to_string();

    let secondary = split_by_separator(flex_runs(r, 1));
    // Artist names sit at even positions; odd ones are " & " / ", " joiners.
    let artists: Vec<String> = secondary
        .first()?
        .iter()
        .step_by(2)
        .filter_map(|run| run["text"].as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let album = secondary
        .get(1)
        .and_then(|group| group.first())
        .filter(|run| !run["navigationEndpoint"]["browseEndpoint"].is_null())
        .and_then(|run| run["text"].as_str())
        .map(str::to_owned);
    let duration = if secondary.len() > 1 {
        secondary
            .last()
            .and_then(|g| g.first())
            .and_then(|run| run["text"].as_str())
            .and_then(parse_time)
    } else {
        None
    };
    let thumbnail = r["thumbnail"]["musicThumbnailRenderer"]["thumbnail"]["thumbnails"]
        .as_array()
        .and_then(|t| t.last())
        .and_then(|t| t["url"].as_str())
        .map(str::to_owned);
    let explicit = r["badges"].as_array().is_some_and(|badges| {
        badges.iter().any(|b| {
            b["musicInlineBadgeRenderer"]["icon"]["iconType"].as_str()
                == Some("MUSIC_EXPLICIT_BADGE")
        })
    });
    Some(Song {
        video_id,
        title,
        artists,
        album,
        duration,
        thumbnail,
        explicit,
    })
}

/// Parses `m:ss` or `h:mm:ss`.
pub(crate) fn parse_time(text: &str) -> Option<Duration> {
    let mut seconds = 0u64;
    let parts: Vec<&str> = text.trim().split(':').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return None;
    }
    for part in parts {
        seconds = seconds * 60 + part.parse::<u64>().ok()?;
    }
    Some(Duration::from_secs(seconds))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str) -> Value {
        json!({ "text": text })
    }

    fn item(video_id: &str) -> Value {
        json!({ "musicResponsiveListItemRenderer": {
            "playlistItemData": { "videoId": video_id },
            "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [
                { "url": "https://lh3.googleusercontent.com/abc=w60-h60-l90-rj" },
                { "url": "https://lh3.googleusercontent.com/abc=w120-h120-l90-rj" }
            ]}}},
            "flexColumns": [
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [ run("Song title") ] } } },
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [
                    run("Artist A"), run(" & "), run("Artist B"), run(" • "),
                    { "text": "The Album", "navigationEndpoint": { "browseEndpoint": { "browseId": "MPRE1" } } },
                    run(" • "), run("3:25")
                ] } } }
            ],
            "badges": [ { "musicInlineBadgeRenderer": { "icon": { "iconType": "MUSIC_EXPLICIT_BADGE" } } } ]
        }})
    }

    #[test]
    fn parses_song_shelf() {
        let response = json!({ "contents": { "tabbedSearchResultsRenderer": { "tabs": [ { "tabRenderer": {
            "content": { "sectionListRenderer": { "contents": [
                { "itemSectionRenderer": {} },
                { "musicShelfRenderer": { "contents": [ item("abc123"), { "other": 1 } ] } }
            ] } }
        } } ] } } });
        let songs = parse_search_songs(&response);
        assert_eq!(songs.len(), 1);
        let s = &songs[0];
        assert_eq!(s.video_id, "abc123");
        assert_eq!(s.title, "Song title");
        assert_eq!(s.artists, vec!["Artist A", "Artist B"]);
        assert_eq!(s.album.as_deref(), Some("The Album"));
        assert_eq!(s.duration, Some(Duration::from_secs(205)));
        assert!(s.explicit);
        assert_eq!(
            s.thumbnail_sized(240).unwrap(),
            "https://lh3.googleusercontent.com/abc=w240-h240-l90-rj"
        );
    }

    #[test]
    fn time_parsing() {
        assert_eq!(parse_time("1:02:03"), Some(Duration::from_secs(3723)));
        assert_eq!(parse_time("0:59"), Some(Duration::from_secs(59)));
        assert_eq!(parse_time("1.2M views"), None);
        assert_eq!(parse_time("42"), None);
    }
}
