//! Browse pages (home, explore, categories, album, artist, playlist) and radio.

use crate::client::YtMusic;
use crate::error::Error;
use crate::models::{
    Item, SHOW_PREFIX, Shelf, Song, artists_from, parse_entry, parse_episode, parse_list_item,
    parse_time, runs, runs_text, thumbnail_of,
};
use serde_json::Value;

/// Most continuation pages read for one playlist (100 songs each).
const MAX_PLAYLIST_PAGES: usize = 50;

/// Everything a browse page shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub title: String,
    /// For example "Álbum • 2025" or "Playlist • 2026".
    pub subtitle: String,
    /// For example "12 canciones • 45 minutos".
    pub second_subtitle: String,
    /// Artist of an album, author of a playlist.
    pub author: String,
    /// Artists linked in the header (album pages).
    pub artists: Vec<String>,
    pub artist_id: Option<String>,
    pub description: String,
    pub thumbnail: Option<String>,
    /// Tracks of an album or playlist, or an artist's top songs.
    pub songs: Vec<Song>,
    pub songs_title: String,
    pub shelves: Vec<Shelf>,
}

impl YtMusic {
    /// Home page. A guest gets few shelves, so new releases and trending from Explore are added.
    pub fn home(&self) -> Result<Page, Error> {
        let mut page = parse_page(&self.browse_raw("FEmusic_home", None)?);
        if page.shelves.len() < 4
            && let Ok(explore) = self.explore()
        {
            page.shelves.extend(
                explore
                    .shelves
                    .into_iter()
                    .filter(|s| !s.items.iter().any(|i| i.params.is_some())),
            );
        }
        Ok(page)
    }

    /// Explore page: new releases, moods and genres, trending.
    pub fn explore(&self) -> Result<Page, Error> {
        Ok(parse_page(&self.browse_raw("FEmusic_explore", None)?))
    }

    /// New albums and singles (Kotlin's `YouTube.newReleaseAlbums()`).
    pub fn new_releases(&self) -> Result<Vec<Item>, Error> {
        let page = parse_page(&self.browse_raw("FEmusic_new_releases_albums", None)?);
        Ok(page.shelves.into_iter().flat_map(|s| s.items).collect())
    }

    /// Charts carousels (Kotlin's `ExploreService.loadCharts`, same params).
    pub fn charts(&self) -> Result<Vec<Shelf>, Error> {
        let page = parse_page(&self.browse_raw("FEmusic_charts", Some("ggMGCgQIgAQ%3D"))?);
        Ok(page
            .shelves
            .into_iter()
            .filter(|s| !s.title.is_empty() && !s.items.is_empty())
            .collect())
    }

    /// All moods and genres, as category buttons.
    pub fn moods_and_genres(&self) -> Result<Page, Error> {
        Ok(parse_page(
            &self.browse_raw("FEmusic_moods_and_genres", None)?,
        ))
    }

    /// A mood or genre page (`params` from a category [`Item`]).
    pub fn category(&self, params: &str) -> Result<Page, Error> {
        Ok(parse_page(&self.browse_raw(
            "FEmusic_moods_and_genres_category",
            Some(params),
        )?))
    }

    pub fn album(&self, browse_id: &str) -> Result<Page, Error> {
        let mut page = parse_page(&self.browse_raw(browse_id, None)?);
        // Album tracks leave out what the header already says.
        for song in &mut page.songs {
            if song.artists.is_empty() {
                song.artists = page.artists.clone();
                song.artist_id = page.artist_id.clone();
            }
            if song.album.is_none() {
                song.album = Some(page.title.clone());
                song.album_id = Some(browse_id.to_string());
            }
            if song.thumbnail.is_none() {
                song.thumbnail = page.thumbnail.clone();
            }
        }
        Ok(page)
    }

    /// A playlist with all its songs (follows continuations).
    pub fn playlist(&self, browse_id: &str) -> Result<Page, Error> {
        if let Some(show) = browse_id.strip_prefix(SHOW_PREFIX) {
            return self.podcast(show);
        }
        let browse_id = if browse_id.starts_with("VL") {
            browse_id.to_string()
        } else {
            format!("VL{browse_id}")
        };
        let response = self.browse_raw(&browse_id, None)?;
        let mut page = parse_page(&response);
        let mut token = playlist_continuation(&response);
        for _ in 0..MAX_PLAYLIST_PAGES {
            let Some(t) = token.take() else { break };
            let more = self.browse_continuation_raw(&t)?;
            let items = continuation_items(&more);
            page.songs.extend(
                items
                    .iter()
                    .filter_map(|i| parse_list_item(&i["musicResponsiveListItemRenderer"])),
            );
            token = items.last().and_then(continuation_token).or_else(|| {
                // Older answer shape, still used for some signed-in lists such as "Liked music".
                more["continuationContents"]["musicPlaylistShelfContinuation"]["continuations"][0]
                    ["nextContinuationData"]["continuation"]
                    .as_str()
                    .map(str::to_owned)
            });
        }
        Ok(page)
    }

    /// A podcast with its newest episodes (the first five pages, like the Kotlin app).
    pub fn podcast(&self, show_id: &str) -> Result<Page, Error> {
        let browse_id = format!("{SHOW_PREFIX}{show_id}");
        let response = self.browse_raw(&browse_id, None)?;
        let mut page = parse_page(&response);
        let show = (page.title.clone(), browse_id.clone());
        let episodes = |shelf: &Value| -> Vec<Song> {
            shelf["contents"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|i| {
                    parse_episode(
                        &i["musicMultiRowListItemRenderer"],
                        Some((&show.0, &show.1)),
                    )
                })
                .collect()
        };
        let mut token = None;
        for section in sections(&response) {
            let shelf = &section["musicShelfRenderer"];
            if shelf.is_object() {
                page.songs.extend(episodes(shelf));
                token = shelf_continuation(shelf);
            }
        }
        for _ in 0..4 {
            let Some(t) = token.take() else { break };
            let more = self.browse_continuation_raw(&t)?;
            let shelf = &more["continuationContents"]["musicShelfContinuation"];
            page.songs.extend(episodes(shelf));
            token = shelf_continuation(shelf);
        }
        if page.songs_title.is_empty() {
            page.songs_title = "Episodios".into();
        }
        Ok(page)
    }

    /// Plain lyrics YouTube Music shows in its "Lyrics" tab, if the song has them.
    pub fn lyrics_text(&self, video_id: &str) -> Result<Option<String>, Error> {
        let next = self.next_raw(Some(video_id), None, None)?;
        let endpoint = &next["contents"]["singleColumnMusicWatchNextResultsRenderer"]["tabbedRenderer"]
            ["watchNextTabbedResultsRenderer"]["tabs"][1]["tabRenderer"]["endpoint"]["browseEndpoint"];
        let Some(browse_id) = endpoint["browseId"].as_str() else {
            return Ok(None);
        };
        let response = self.browse_raw(browse_id, endpoint["params"].as_str())?;
        let mut shelves = Vec::new();
        collect_renderers(&response, "musicDescriptionShelfRenderer", &mut shelves);
        Ok(shelves
            .first()
            .map(|s| crate::models::runs_text(&s["description"]))
            .filter(|t| !t.trim().is_empty()))
    }

    pub fn artist(&self, browse_id: &str) -> Result<Page, Error> {
        let mut page = parse_page(&self.browse_raw(browse_id, None)?);
        for song in &mut page.songs {
            if song.artist_id.is_none() && song.artists.first() == Some(&page.title) {
                song.artist_id = Some(browse_id.to_string());
            }
        }
        Ok(page)
    }

    /// Songs similar to `video_id` (YouTube Music's radio), starting with that song.
    /// Title, artists, album and cover of one song, read from the top of its radio.
    pub fn song(&self, video_id: &str) -> Result<Option<Song>, Error> {
        Ok(self
            .radio(video_id)?
            .into_iter()
            .find(|s| s.video_id == video_id))
    }

    pub fn radio(&self, video_id: &str) -> Result<Vec<Song>, Error> {
        let response = self.next_raw(
            Some(video_id),
            Some(&format!("RDAMVM{video_id}")),
            Some("wAEB"),
        )?;
        let mut panels = Vec::new();
        collect_renderers(&response, "playlistPanelVideoRenderer", &mut panels);
        Ok(panels.into_iter().filter_map(parse_panel_video).collect())
    }
}

/// The section lists of a browse answer, in page order.
fn sections(response: &Value) -> Vec<&Value> {
    let contents = &response["contents"];
    let lists = [
        &contents["singleColumnBrowseResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]["sectionListRenderer"],
        &contents["twoColumnBrowseResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]["sectionListRenderer"],
        &contents["twoColumnBrowseResultsRenderer"]["secondaryContents"]["sectionListRenderer"],
    ];
    lists
        .into_iter()
        .filter_map(|l| l["contents"].as_array())
        .flatten()
        .collect()
}

pub(crate) fn parse_page(response: &Value) -> Page {
    let mut page = Page::default();
    // Artist pages put their header at the top level.
    let header = &response["header"];
    for key in [
        "musicImmersiveHeaderRenderer",
        "musicVisualHeaderRenderer",
        "musicDetailHeaderRenderer",
    ] {
        if header[key].is_object() {
            read_header(&mut page, &header[key]);
        }
    }
    for section in sections(response) {
        if let Some(h) = section.get("musicResponsiveHeaderRenderer") {
            read_header(&mut page, h);
        } else if let Some(shelf) = section.get("musicCarouselShelfRenderer") {
            let title =
                runs_text(&shelf["header"]["musicCarouselShelfBasicHeaderRenderer"]["title"]);
            push_shelf(&mut page, title, &shelf["contents"]);
        } else if let Some(grid) = section.get("gridRenderer") {
            let title = runs_text(&grid["header"]["gridHeaderRenderer"]["title"]);
            push_shelf(&mut page, title, &grid["items"]);
        } else if let Some(shelf) = section
            .get("musicShelfRenderer")
            .or_else(|| section.get("musicPlaylistShelfRenderer"))
        {
            let songs: Vec<Song> = shelf["contents"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|i| parse_list_item(&i["musicResponsiveListItemRenderer"]))
                .collect();
            if page.songs.is_empty() {
                page.songs = songs;
                page.songs_title = runs_text(&shelf["title"]);
            } else {
                push_shelf(&mut page, runs_text(&shelf["title"]), &shelf["contents"]);
            }
        } else if let Some(d) = section.get("musicDescriptionShelfRenderer") {
            page.description = runs_text(&d["description"]);
        }
    }
    page
}

fn read_header(page: &mut Page, h: &Value) {
    page.title = runs_text(&h["title"]);
    page.subtitle = runs_text(&h["subtitle"]);
    page.second_subtitle = runs_text(&h["secondSubtitle"]);
    page.author = runs_text(&h["straplineTextOne"]);
    let strap: Vec<&Value> = runs(&h["straplineTextOne"]).iter().collect();
    (page.artists, page.artist_id) = artists_from(&strap);
    if page.description.is_empty() {
        let d = &h["description"];
        page.description = if d["musicDescriptionShelfRenderer"].is_object() {
            runs_text(&d["musicDescriptionShelfRenderer"]["description"])
        } else {
            runs_text(d)
        };
    }
    page.thumbnail =
        thumbnail_of(&h["thumbnail"]).or_else(|| thumbnail_of(&h["foregroundThumbnail"]));
}

fn push_shelf(page: &mut Page, title: String, entries: &Value) {
    let items: Vec<Item> = entries
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(parse_entry)
        .collect();
    if !items.is_empty() {
        page.shelves.push(Shelf { title, items });
    }
}

fn continuation_token(entry: &Value) -> Option<String> {
    entry["continuationItemRenderer"]["continuationEndpoint"]["continuationCommand"]["token"]
        .as_str()
        .map(str::to_owned)
}

fn shelf_continuation(shelf: &Value) -> Option<String> {
    shelf["continuations"][0]["nextContinuationData"]["continuation"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| {
            shelf["contents"]
                .as_array()?
                .last()
                .and_then(continuation_token)
        })
}

fn playlist_continuation(response: &Value) -> Option<String> {
    sections(response).into_iter().find_map(|s| {
        let shelf = &s["musicPlaylistShelfRenderer"];
        shelf["contents"]
            .as_array()
            .and_then(|c| c.last())
            .and_then(continuation_token)
            .or_else(|| {
                shelf["continuations"][0]["nextContinuationData"]["continuation"]
                    .as_str()
                    .map(str::to_owned)
            })
    })
}

fn continuation_items(response: &Value) -> Vec<Value> {
    let mut items: Vec<Value> = response["onResponseReceivedActions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a["appendContinuationItemsAction"]["continuationItems"].as_array())
        .flatten()
        .cloned()
        .collect();
    if let Some(old) =
        response["continuationContents"]["musicPlaylistShelfContinuation"]["contents"].as_array()
    {
        items.extend(old.iter().cloned());
    }
    items
}

/// Every value stored under `key`, anywhere in `value`.
pub(crate) fn collect_renderers<'a>(value: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                if k == key {
                    out.push(v);
                } else {
                    collect_renderers(v, key, out);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|v| collect_renderers(v, key, out)),
        _ => {}
    }
}

/// A song in the radio / "up next" list.
fn parse_panel_video(r: &Value) -> Option<Song> {
    let video_id = r["videoId"].as_str()?.to_string();
    let byline: Vec<&Value> = runs(&r["longBylineText"]).iter().collect();
    let mut groups: Vec<Vec<&Value>> = vec![Vec::new()];
    for run in byline {
        if run["text"].as_str() == Some(" • ") {
            groups.push(Vec::new());
        } else {
            groups.last_mut().unwrap().push(run);
        }
    }
    let artist_runs = &groups[0];
    let artists = artist_runs
        .iter()
        .step_by(2)
        .filter_map(|r| r["text"].as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let artist_id = artist_runs
        .iter()
        .find_map(|r| r["navigationEndpoint"]["browseEndpoint"]["browseId"].as_str())
        .map(str::to_owned);
    let album = groups.iter().skip(1).flatten().find(|r| {
        r["navigationEndpoint"]["browseEndpoint"]["browseId"]
            .as_str()
            .is_some_and(|id| id.starts_with("MPRE"))
    });
    Some(Song {
        video_id,
        title: runs_text(&r["title"]),
        artists,
        artist_id,
        album: album.and_then(|r| r["text"].as_str()).map(str::to_owned),
        album_id: album
            .and_then(|r| r["navigationEndpoint"]["browseEndpoint"]["browseId"].as_str())
            .map(str::to_owned),
        duration: parse_time(&runs_text(&r["lengthText"])),
        thumbnail: thumbnail_of(&r["thumbnail"]),
        explicit: false,
        unavailable: r.get("unplayableText").is_some(),
        video: crate::models::is_video(&r["navigationEndpoint"]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ItemKind;
    use serde_json::json;

    fn run(text: &str) -> Value {
        json!({ "text": text })
    }

    fn song_row(id: &str, title: &str) -> Value {
        json!({ "musicResponsiveListItemRenderer": {
            "playlistItemData": { "videoId": id },
            "flexColumns": [
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [ run(title) ] } } },
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [] } } } ],
            "fixedColumns": [ { "musicResponsiveListItemFixedColumnRenderer": { "text": { "runs": [ run("3:00") ] } } } ] } })
    }

    #[test]
    fn album_page_header_tracks_and_shelves() {
        let response = json!({ "contents": { "twoColumnBrowseResultsRenderer": {
            "tabs": [ { "tabRenderer": { "content": { "sectionListRenderer": { "contents": [
                { "musicResponsiveHeaderRenderer": {
                    "title": { "runs": [ run("Blam Blam") ] },
                    "subtitle": { "runs": [ run("Sencillo"), run(" • "), run("2026") ] },
                    "secondSubtitle": { "runs": [ run("1 canción") ] },
                    "straplineTextOne": { "runs": [ run("Hernan D' Music") ] },
                    "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [ { "url": "cover" } ] } } } } } ] } } } } ],
            "secondaryContents": { "sectionListRenderer": { "contents": [
                { "musicShelfRenderer": { "contents": [ song_row("e1", "Blam Blam") ] } },
                { "musicCarouselShelfRenderer": {
                    "header": { "musicCarouselShelfBasicHeaderRenderer": { "title": { "runs": [ run("Más") ] } } },
                    "contents": [ { "musicTwoRowItemRenderer": {
                        "title": { "runs": [ run("Other") ] },
                        "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREx",
                            "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig": {
                                "pageType": "MUSIC_PAGE_TYPE_ALBUM" } } } } } } ] } } ] } } } } });
        let page = parse_page(&response);
        assert_eq!(page.title, "Blam Blam");
        assert_eq!(page.subtitle, "Sencillo • 2026");
        assert_eq!(page.author, "Hernan D' Music");
        assert_eq!(page.thumbnail.as_deref(), Some("cover"));
        assert_eq!(page.songs.len(), 1);
        assert_eq!(page.shelves.len(), 1);
        assert_eq!(page.shelves[0].items[0].kind, ItemKind::Album);
    }

    #[test]
    fn greyed_out_row_is_unavailable() {
        let mut row =
            song_row("x5DvEWNkNJ0", "Nuestro Sueño")["musicResponsiveListItemRenderer"].clone();
        row["musicItemRendererDisplayPolicy"] =
            json!("MUSIC_ITEM_RENDERER_DISPLAY_POLICY_GREY_OUT");
        assert!(crate::models::parse_list_item(&row).unwrap().unavailable);
        let plain = &song_row("a", "b")["musicResponsiveListItemRenderer"];
        assert!(!crate::models::parse_list_item(plain).unwrap().unavailable);
    }

    #[test]
    fn playlist_continuation_token() {
        let response = json!({ "contents": { "twoColumnBrowseResultsRenderer": { "secondaryContents": {
            "sectionListRenderer": { "contents": [ { "musicPlaylistShelfRenderer": { "contents": [
                song_row("a", "A"),
                { "continuationItemRenderer": { "continuationEndpoint": { "continuationCommand": { "token": "T1" } } } } ] } } ] } } } } });
        assert_eq!(parse_page(&response).songs.len(), 1);
        assert_eq!(playlist_continuation(&response).as_deref(), Some("T1"));
        let more = json!({ "onResponseReceivedActions": [ { "appendContinuationItemsAction": { "continuationItems": [ song_row("b", "B") ] } } ] });
        assert_eq!(continuation_items(&more).len(), 1);
    }

    #[test]
    fn radio_panel_item() {
        let r = json!({
            "videoId": "9W", "title": { "runs": [ run("Judas") ] }, "lengthText": { "runs": [ run("4:10") ] },
            "thumbnail": { "thumbnails": [ { "url": "s" }, { "url": "l" } ] },
            "longBylineText": { "runs": [
                { "text": "Lady Gaga", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCg" } } }, run(" • "),
                { "text": "Born This Way", "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREb" } } }, run(" • "), run("2021") ] } });
        let s = parse_panel_video(&r).unwrap();
        assert_eq!(
            (s.title.as_str(), s.artists[0].as_str(), s.album.as_deref()),
            ("Judas", "Lady Gaga", Some("Born This Way"))
        );
        assert_eq!(s.duration.map(|d| d.as_secs()), Some(250));
        assert_eq!(s.thumbnail.as_deref(), Some("l"));
    }

    /// Live check: `cargo test -p ytmusic live_podcast -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_podcast() {
        let yt = YtMusic::new(crate::http_agent(), crate::Locale::from_tag("es-PE"));
        let found = yt
            .post(
                "search",
                &crate::client::WEB_REMIX,
                serde_json::json!({ "query": "podcast entrevistas" }),
            )
            .unwrap()
            .to_string();
        let at = found.find("\"MPSP").expect("a show in the search");
        let id: String = found[at + 1..].chars().take_while(|c| *c != '"').collect();
        println!("show id: {id}");
        let podcast = yt.playlist(&id).unwrap();
        println!("{} — {} episodes", podcast.title, podcast.songs.len());
        for e in podcast.songs.iter().take(3) {
            println!("{} | {:?} | {:?}", e.title, e.artists, e.duration);
        }
        assert!(!podcast.songs.is_empty());
    }
}
