//! Items shown in lists and shelves, and the helpers that read them from InnerTube renderers.

use serde_json::Value;
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Song {
    pub video_id: String,
    pub title: String,
    pub artists: Vec<String>,
    /// Channel id of the first artist that has a page.
    pub artist_id: Option<String>,
    pub album: Option<String>,
    pub album_id: Option<String>,
    pub duration: Option<Duration>,
    /// Largest thumbnail YouTube listed.
    pub thumbnail: Option<String>,
    pub explicit: bool,
    /// Shown greyed out by YouTube (for example, not available in this country).
    pub unavailable: bool,
    /// A music video (official or uploaded by a user) rather than the audio track.
    pub video: bool,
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

/// What a card in a shelf opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    /// Plays directly (songs and music videos).
    Song,
    Album,
    Playlist,
    Artist,
    /// A mood or genre page (needs `params`).
    Category,
}

/// A card in a shelf: album, playlist, artist, category or a playable song.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub kind: ItemKind,
    /// videoId for songs, browseId for everything else.
    pub id: String,
    pub params: Option<String>,
    pub title: String,
    pub subtitle: String,
    pub thumbnail: Option<String>,
    /// Stripe color of category buttons (0xAARRGGBB).
    pub color: Option<u32>,
    /// Filled for [`ItemKind::Song`].
    pub song: Option<Song>,
}

/// A titled row of items on a page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shelf {
    pub title: String,
    pub items: Vec<Item>,
}

impl Shelf {
    /// True when every item is a song, so the UI can show it as a track list.
    pub fn is_song_list(&self) -> bool {
        !self.items.is_empty() && self.items.iter().all(|i| i.kind == ItemKind::Song)
    }
}

pub fn resize_thumbnail(url: &str, px: u32) -> String {
    if (url.contains("googleusercontent.com") || url.contains("ggpht.com"))
        && let Some(eq) = url.rfind('=')
        && !url[eq..].contains('/')
    {
        return format!("{}=w{px}-h{px}-l90-rj", &url[..eq]);
    }
    url.to_string()
}

/// Concatenated text of a `{ runs: [...] }` object.
pub(crate) fn runs_text(text: &Value) -> String {
    match text["runs"].as_array() {
        Some(runs) => runs.iter().filter_map(|r| r["text"].as_str()).collect(),
        None => text["simpleText"].as_str().unwrap_or_default().to_string(),
    }
}

pub(crate) fn runs(text: &Value) -> &[Value] {
    text["runs"].as_array().map(Vec::as_slice).unwrap_or(&[])
}

/// Last (largest) URL of a `musicThumbnailRenderer` or plain `thumbnails` holder.
/// Browse id prefix of a podcast show page (the rest is the show's playlist id).
pub const SHOW_PREFIX: &str = "MPSP";
/// Browse id prefix of a podcast episode page (the rest is the episode's video id).
const EPISODE_PREFIX: &str = "MPED";

/// A podcast episode row (`musicMultiRowListItemRenderer`). `show` names the podcast when the
/// row doesn't, as on the show's own page.
pub(crate) fn parse_episode(r: &Value, show: Option<(&str, &str)>) -> Option<Song> {
    let watch = &r["onTap"]["watchEndpoint"];
    let video_id = watch["videoId"].as_str()?;
    let title = r["title"]["runs"][0]["text"].as_str()?.to_string();
    let second = &r["secondTitle"]["runs"][0];
    let (artist, artist_id) = match second["text"].as_str() {
        Some(name) => (
            name.to_string(),
            second["navigationEndpoint"]["browseEndpoint"]["browseId"]
                .as_str()
                .map(str::to_owned),
        ),
        None => show.map(|(n, id)| (n.to_string(), Some(id.to_string())))?,
    };
    let duration = r["playbackProgress"]["musicPlaybackProgressRenderer"]["durationText"]
        .get("runs")
        .map(|_| runs_text(&r["playbackProgress"]["musicPlaybackProgressRenderer"]["durationText"]))
        .and_then(|t| parse_episode_time(&t));
    Some(Song {
        video_id: video_id.to_string(),
        title,
        artists: vec![artist],
        artist_id,
        duration,
        thumbnail: thumbnail_of(&r["thumbnail"]),
        ..Song::default()
    })
}

/// "1:02:03", "45 min", "1 h 5 min" or "30 s".
fn parse_episode_time(text: &str) -> Option<Duration> {
    if let Some(d) = parse_time(text.trim()) {
        return Some(d);
    }
    let mut secs = 0u64;
    let words: Vec<&str> = text.split_whitespace().collect();
    for pair in words.windows(2) {
        let Ok(n) = pair[0].parse::<u64>() else {
            continue;
        };
        match pair[1].trim_end_matches(['.', ',']).to_lowercase().as_str() {
            "h" | "hr" | "hrs" | "hora" | "horas" | "hour" | "hours" => secs += n * 3600,
            "min" | "mins" | "minuto" | "minutos" | "minute" | "minutes" => secs += n * 60,
            "s" | "seg" | "sec" | "segundos" | "seconds" => secs += n,
            _ => {}
        }
    }
    (secs > 0).then(|| Duration::from_secs(secs))
}

pub(crate) fn thumbnail_of(holder: &Value) -> Option<String> {
    let list = if holder["musicThumbnailRenderer"].is_object() {
        &holder["musicThumbnailRenderer"]["thumbnail"]["thumbnails"]
    } else if holder["thumbnails"].is_array() {
        &holder["thumbnails"]
    } else {
        &holder["thumbnail"]["thumbnails"]
    };
    list.as_array()
        .and_then(|t| t.last())
        .and_then(|t| t["url"].as_str())
        .map(str::to_owned)
}

pub(crate) fn page_type(endpoint: &Value) -> &str {
    endpoint["browseEndpoint"]["browseEndpointContextSupportedConfigs"]["browseEndpointContextMusicConfig"]
        ["pageType"]
        .as_str()
        .unwrap_or("")
}

/// Parses `m:ss` or `h:mm:ss`.
pub(crate) fn parse_time(text: &str) -> Option<Duration> {
    let parts: Vec<&str> = text.trim().split(':').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return None;
    }
    let mut seconds = 0u64;
    for part in parts {
        seconds = seconds * 60 + part.parse::<u64>().ok()?;
    }
    Some(Duration::from_secs(seconds))
}

fn flex_runs(renderer: &Value, column: usize) -> &[Value] {
    runs(&renderer["flexColumns"][column]["musicResponsiveListItemFlexColumnRenderer"]["text"])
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

/// Artist names sit at even positions; odd ones are joiners like " & ", ", " or " y ".
pub(crate) fn artists_from(runs: &[&Value]) -> (Vec<String>, Option<String>) {
    let names = runs
        .iter()
        .step_by(2)
        .filter_map(|run| run["text"].as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let id = runs
        .iter()
        .find_map(|run| run["navigationEndpoint"]["browseEndpoint"]["browseId"].as_str())
        .map(str::to_owned);
    (names, id)
}

fn album_run<'a>(runs: &[&'a Value]) -> Option<&'a Value> {
    runs.iter()
        .copied()
        .find(|r| page_type(&r["navigationEndpoint"]) == "MUSIC_PAGE_TYPE_ALBUM")
}

/// Reads a song row (`musicResponsiveListItemRenderer`) as found in search, playlists, albums,
/// artist pages and home shelves. Returns `None` for rows that are not playable songs.
pub(crate) fn parse_list_item(r: &Value) -> Option<Song> {
    if !r.is_object() {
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

    let second = flex_runs(r, 1);
    let mut song = Song {
        video_id,
        title,
        unavailable: r["musicItemRendererDisplayPolicy"].as_str()
            == Some("MUSIC_ITEM_RENDERER_DISPLAY_POLICY_GREY_OUT"),
        ..Song::default()
    };
    if second.iter().any(|run| run["text"].as_str() == Some(" • ")) {
        // Search layout: "Artists • Album • 3:25" in one column.
        let groups = split_by_separator(second);
        (song.artists, song.artist_id) = artists_from(groups.first()?);
        if let Some(run) = groups
            .get(1)
            .and_then(|g| album_run(g).or(g.first().copied()))
            && !run["navigationEndpoint"]["browseEndpoint"].is_null()
        {
            song.album = run["text"].as_str().map(str::to_owned);
            song.album_id = run["navigationEndpoint"]["browseEndpoint"]["browseId"]
                .as_str()
                .map(str::to_owned);
        }
        if groups.len() > 1 {
            song.duration = groups
                .last()
                .and_then(|g| g.first())
                .and_then(|run| run["text"].as_str())
                .and_then(parse_time);
        }
    } else {
        // Playlist / album / artist layout: one column per field.
        let second: Vec<&Value> = second.iter().collect();
        (song.artists, song.artist_id) = artists_from(&second);
        let columns = r["flexColumns"].as_array().map_or(0, Vec::len);
        let mut album = None;
        for column in 2..columns {
            let cells: Vec<&Value> = flex_runs(r, column).iter().collect();
            if let Some(run) = album_run(&cells) {
                album = Some(run);
                break;
            }
        }
        if let Some(run) = album {
            song.album = run["text"].as_str().map(str::to_owned);
            song.album_id = run["navigationEndpoint"]["browseEndpoint"]["browseId"]
                .as_str()
                .map(str::to_owned);
        } else if columns == 3 && r["index"].is_null() && r["fixedColumns"].is_array() {
            // Playlist rows without links still put the album in the third column.
            song.album = flex_runs(r, 2)
                .first()
                .and_then(|run| run["text"].as_str())
                .map(str::to_owned);
        }
        let fixed =
            runs_text(&r["fixedColumns"][0]["musicResponsiveListItemFixedColumnRenderer"]["text"]);
        song.duration = parse_time(&fixed);
    }
    song.thumbnail = thumbnail_of(&r["thumbnail"]);
    song.explicit = has_explicit_badge(&r["badges"]);
    let play = &r["overlay"]["musicItemThumbnailOverlayRenderer"]["content"]["musicPlayButtonRenderer"]
        ["playNavigationEndpoint"];
    let title_link = &flex_runs(r, 0)
        .first()
        .map_or(&Value::Null, |run| &run["navigationEndpoint"]);
    song.video = is_video(play) || is_video(title_link);
    Some(song)
}

/// True when a watch link opens a music video ("OMV", "UGC"...) instead of a song ("ATV").
pub(crate) fn is_video(endpoint: &Value) -> bool {
    endpoint["watchEndpoint"]["watchEndpointMusicSupportedConfigs"]["watchEndpointMusicConfig"]
        ["musicVideoType"]
        .as_str()
        .is_some_and(|t| t != "MUSIC_VIDEO_TYPE_ATV")
}

fn has_explicit_badge(badges: &Value) -> bool {
    badges.as_array().is_some_and(|badges| {
        badges.iter().any(|b| {
            b["musicInlineBadgeRenderer"]["icon"]["iconType"].as_str()
                == Some("MUSIC_EXPLICIT_BADGE")
        })
    })
}

/// Reads a card (`musicTwoRowItemRenderer`): album, playlist, artist or a music video.
pub(crate) fn parse_two_row_item(r: &Value) -> Option<Item> {
    let title = runs_text(&r["title"]);
    if title.is_empty() {
        return None;
    }
    let subtitle = runs_text(&r["subtitle"]);
    let thumbnail = thumbnail_of(&r["thumbnailRenderer"]);
    let nav = &r["navigationEndpoint"];
    if let Some(video_id) = nav["watchEndpoint"]["videoId"].as_str() {
        let groups = split_by_separator(runs(&r["subtitle"]));
        // Video subtitles start with a type word ("Video • Artist • 1 M vistas") when they have 3+ parts.
        let artist_group = if groups.len() >= 3 {
            groups.get(1)
        } else {
            groups.first()
        };
        let (artists, artist_id) = artist_group.map(|g| artists_from(g)).unwrap_or_default();
        let song = Song {
            video_id: video_id.to_string(),
            title: title.clone(),
            artists,
            artist_id,
            thumbnail: thumbnail.clone(),
            explicit: has_explicit_badge(&r["subtitleBadges"]),
            video: is_video(nav),
            ..Song::default()
        };
        return Some(Item {
            kind: ItemKind::Song,
            id: video_id.to_string(),
            params: None,
            title,
            subtitle,
            thumbnail,
            color: None,
            song: Some(song),
        });
    }
    let browse_id = nav["browseEndpoint"]["browseId"].as_str()?.to_string();
    // An episode card ("Volver a escuchar"): its page id is the episode's video id after MPED.
    if page_type(nav) == "MUSIC_PAGE_TYPE_NON_MUSIC_AUDIO_TRACK_PAGE"
        && let Some(video_id) = browse_id.strip_prefix(EPISODE_PREFIX)
    {
        let song = Song {
            video_id: video_id.to_string(),
            title: title.clone(),
            artists: vec![runs_text(&r["subtitle"])]
                .into_iter()
                .filter(|a| !a.is_empty())
                .collect(),
            thumbnail: thumbnail.clone(),
            ..Song::default()
        };
        return Some(Item {
            kind: ItemKind::Song,
            id: video_id.to_string(),
            params: None,
            title,
            subtitle,
            thumbnail,
            color: None,
            song: Some(song),
        });
    }
    let kind = match page_type(nav) {
        "MUSIC_PAGE_TYPE_ALBUM" | "MUSIC_PAGE_TYPE_AUDIOBOOK" => ItemKind::Album,
        "MUSIC_PAGE_TYPE_PLAYLIST" | "MUSIC_PAGE_TYPE_PODCAST_SHOW_DETAIL_PAGE" => {
            ItemKind::Playlist
        }
        "MUSIC_PAGE_TYPE_ARTIST" | "MUSIC_PAGE_TYPE_USER_CHANNEL" => ItemKind::Artist,
        _ => return None,
    };
    Some(Item {
        kind,
        id: browse_id,
        params: None,
        title,
        subtitle,
        thumbnail,
        color: None,
        song: None,
    })
}

/// Reads a mood/genre button (`musicNavigationButtonRenderer`).
pub(crate) fn parse_nav_button(r: &Value) -> Option<Item> {
    let endpoint = &r["clickCommand"]["browseEndpoint"];
    let id = endpoint["browseId"].as_str()?;
    if id != "FEmusic_moods_and_genres_category" {
        return None;
    }
    Some(Item {
        kind: ItemKind::Category,
        id: id.to_string(),
        params: endpoint["params"].as_str().map(str::to_owned),
        title: runs_text(&r["buttonText"]),
        subtitle: String::new(),
        thumbnail: None,
        color: r["solid"]["leftStripeColor"]
            .as_u64()
            .or_else(|| r["solid"]["leftStripeColor"].as_str()?.parse().ok())
            .map(|c| c as u32),
        song: None,
    })
}

/// Reads any shelf entry: card, song row or category button.
pub(crate) fn parse_entry(entry: &Value) -> Option<Item> {
    if let Some(r) = entry.get("musicTwoRowItemRenderer") {
        return parse_two_row_item(r);
    }
    if let Some(r) = entry.get("musicNavigationButtonRenderer") {
        return parse_nav_button(r);
    }
    // A row that opens a page, like the charts' "Artistas top" list.
    if let Some(r) = entry.get("musicResponsiveListItemRenderer")
        && let Some(id) = r["navigationEndpoint"]["browseEndpoint"]["browseId"].as_str()
    {
        let kind = match page_type(&r["navigationEndpoint"]) {
            "MUSIC_PAGE_TYPE_ALBUM" => ItemKind::Album,
            "MUSIC_PAGE_TYPE_PLAYLIST" => ItemKind::Playlist,
            "MUSIC_PAGE_TYPE_ARTIST" | "MUSIC_PAGE_TYPE_USER_CHANNEL" => ItemKind::Artist,
            _ => return None,
        };
        let text = |column: usize| {
            flex_runs(r, column)
                .iter()
                .filter_map(|run| run["text"].as_str())
                .collect::<String>()
        };
        return Some(Item {
            kind,
            id: id.to_string(),
            params: None,
            title: text(0),
            subtitle: text(1),
            thumbnail: thumbnail_of(&r["thumbnail"]),
            color: None,
            song: None,
        });
    }
    let song = match entry.get("musicMultiRowListItemRenderer") {
        Some(r) => parse_episode(r, None)?,
        None => parse_list_item(entry.get("musicResponsiveListItemRenderer")?)?,
    };
    Some(Item {
        kind: ItemKind::Song,
        id: song.video_id.clone(),
        params: None,
        title: song.title.clone(),
        subtitle: song.artists_text(),
        thumbnail: song.thumbnail.clone(),
        color: None,
        song: Some(song),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(text: &str) -> Value {
        json!({ "text": text })
    }

    #[test]
    fn chart_artist_rows_become_artist_items() {
        let row = json!({ "musicResponsiveListItemRenderer": {
            "navigationEndpoint": { "browseEndpoint": { "browseId": "UC123",
                "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig":
                    { "pageType": "MUSIC_PAGE_TYPE_ARTIST" } } } },
            "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [ { "url": "https://a/b" } ] } } },
            "flexColumns": [
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [ run("Anuel AA") ] } } },
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [ run("30 M de suscriptores") ] } } }
            ] } });
        let item = parse_entry(&row).unwrap();
        assert_eq!(item.kind, ItemKind::Artist);
        assert_eq!(item.id, "UC123");
        assert_eq!(item.title, "Anuel AA");
        assert_eq!(item.subtitle, "30 M de suscriptores");
        assert_eq!(item.thumbnail.as_deref(), Some("https://a/b"));
    }

    fn linked(text: &str, page: &str, id: &str) -> Value {
        json!({ "text": text, "navigationEndpoint": { "browseEndpoint": { "browseId": id,
            "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig": { "pageType": page } } } } })
    }

    fn flex(runs: Vec<Value>) -> Value {
        json!({ "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": runs } } })
    }

    #[test]
    fn search_row() {
        let r = json!({
            "playlistItemData": { "videoId": "abc123" },
            "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [
                { "url": "https://lh3.googleusercontent.com/abc=w60-h60-l90-rj" },
                { "url": "https://lh3.googleusercontent.com/abc=w120-h120-l90-rj" } ] } } },
            "flexColumns": [ flex(vec![run("Song title")]), flex(vec![
                linked("Artist A", "MUSIC_PAGE_TYPE_ARTIST", "UCa"), run(" & "), run("Artist B"), run(" • "),
                linked("The Album", "MUSIC_PAGE_TYPE_ALBUM", "MPREa"), run(" • "), run("3:25") ]) ],
            "badges": [ { "musicInlineBadgeRenderer": { "icon": { "iconType": "MUSIC_EXPLICIT_BADGE" } } } ]
        });
        let s = parse_list_item(&r).unwrap();
        assert_eq!(s.video_id, "abc123");
        assert_eq!(s.artists, vec!["Artist A", "Artist B"]);
        assert_eq!(s.artist_id.as_deref(), Some("UCa"));
        assert_eq!(
            (s.album.as_deref(), s.album_id.as_deref()),
            (Some("The Album"), Some("MPREa"))
        );
        assert_eq!(s.duration, Some(Duration::from_secs(205)));
        assert!(s.explicit);
        assert_eq!(
            s.thumbnail_sized(240).unwrap(),
            "https://lh3.googleusercontent.com/abc=w240-h240-l90-rj"
        );
    }

    #[test]
    fn playlist_row_uses_columns() {
        let r = json!({
            "playlistItemData": { "videoId": "x5" },
            "flexColumns": [ flex(vec![run("Nuestro Sueño")]), flex(vec![run("Grupo Niche")]), flex(vec![run("The Best")]) ],
            "fixedColumns": [ { "musicResponsiveListItemFixedColumnRenderer": { "text": { "runs": [ run("6:00") ] } } } ]
        });
        let s = parse_list_item(&r).unwrap();
        assert_eq!(s.artists, vec!["Grupo Niche"]);
        assert_eq!(s.album.as_deref(), Some("The Best"));
        assert_eq!(s.duration, Some(Duration::from_secs(360)));
    }

    #[test]
    fn album_row_has_no_album_or_artist() {
        let r = json!({
            "index": { "runs": [ run("1") ] },
            "playlistItemData": { "videoId": "e1" },
            "flexColumns": [ flex(vec![run("Track")]), flex(vec![]), flex(vec![run("49 reproducciones")]) ],
            "fixedColumns": [ { "musicResponsiveListItemFixedColumnRenderer": { "text": { "runs": [ run("3:21") ] } } } ]
        });
        let s = parse_list_item(&r).unwrap();
        assert!(s.artists.is_empty());
        assert_eq!(s.album, None);
        assert_eq!(s.duration, Some(Duration::from_secs(201)));
    }

    #[test]
    fn artist_top_song_finds_album_column() {
        let r = json!({
            "playlistItemData": { "videoId": "d1" },
            "flexColumns": [ flex(vec![run("Die With A Smile")]),
                flex(vec![linked("Lady Gaga", "MUSIC_PAGE_TYPE_ARTIST", "UCg"), run(" y "), run("Bruno Mars")]),
                flex(vec![run("3765 M reproducciones")]),
                flex(vec![linked("MAYHEM", "MUSIC_PAGE_TYPE_ALBUM", "MPREm")]) ]
        });
        let s = parse_list_item(&r).unwrap();
        assert_eq!(s.artists, vec!["Lady Gaga", "Bruno Mars"]);
        assert_eq!(s.album_id.as_deref(), Some("MPREm"));
    }

    #[test]
    fn cards() {
        let album = json!({ "musicTwoRowItemRenderer": {
            "title": { "runs": [ run("MAYHEM") ] }, "subtitle": { "runs": [ run("Álbum"), run(" • "), run("2025") ] },
            "thumbnailRenderer": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [ { "url": "u" } ] } } },
            "navigationEndpoint": linked("x", "MUSIC_PAGE_TYPE_ALBUM", "MPREm")["navigationEndpoint"].clone() } });
        let item = parse_entry(&album).unwrap();
        assert_eq!(
            (item.kind, item.id.as_str(), item.subtitle.as_str()),
            (ItemKind::Album, "MPREm", "Álbum • 2025")
        );

        let video = json!({ "musicTwoRowItemRenderer": {
            "title": { "runs": [ run("Clip") ] },
            "subtitle": { "runs": [ run("Video"), run(" • "), linked("Band", "MUSIC_PAGE_TYPE_ARTIST", "UCb"), run(" • "), run("1 M vistas") ] },
            "navigationEndpoint": { "watchEndpoint": { "videoId": "v1" } } } });
        let item = parse_entry(&video).unwrap();
        assert_eq!(item.kind, ItemKind::Song);
        assert_eq!(item.song.unwrap().artists, vec!["Band"]);

        let mood = json!({ "musicNavigationButtonRenderer": { "buttonText": { "runs": [ run("Relax") ] },
            "solid": { "leftStripeColor": 4282806272u64 },
            "clickCommand": { "browseEndpoint": { "browseId": "FEmusic_moods_and_genres_category", "params": "p1" } } } });
        let item = parse_entry(&mood).unwrap();
        assert_eq!(
            (item.kind, item.params.as_deref(), item.color),
            (ItemKind::Category, Some("p1"), Some(4282806272))
        );
    }

    #[test]
    fn time_parsing() {
        assert_eq!(parse_time("1:02:03"), Some(Duration::from_secs(3723)));
        assert_eq!(parse_time("0:59"), Some(Duration::from_secs(59)));
        assert_eq!(parse_time("1.2M views"), None);
        assert_eq!(parse_time("42"), None);
    }

    #[test]
    fn podcast_episode_row() {
        let r = json!({
            "onTap": { "watchEndpoint": { "videoId": "ep1" } },
            "title": { "runs": [ run("Episodio 12") ] },
            "subtitle": { "runs": [ run("12 mil vistas"), run(" • "), run("19 dic 2025") ] },
            "playbackProgress": { "musicPlaybackProgressRenderer": { "durationText": { "runs": [ run("1 h 5 min") ] } } },
            "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [ { "url": "t" } ] } } } });
        let song = parse_episode(&r, Some(("Mi show", "MPSPx"))).unwrap();
        assert_eq!(song.video_id, "ep1");
        assert_eq!(song.artists, vec!["Mi show".to_string()]);
        assert_eq!(song.artist_id.as_deref(), Some("MPSPx"));
        assert_eq!(song.duration, Some(Duration::from_secs(3900)));
        assert_eq!(parse_episode_time("45:10"), Some(Duration::from_secs(2710)));
    }
}
