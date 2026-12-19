//! The signed-in user's library through the web player's GraphQL API (the Kotlin `Spotify`
//! object): profile, playlists (folders flattened), "Tus me gusta" and each playlist's songs.

use crate::auth::{Auth, Token, unix_millis};
use crate::{Error, USER_AGENT, http_agent, read_body};
use serde_json::{Value, json};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

const GQL_URL: &str = "https://api-partner.spotify.com/pathfinder/v2/query";
/// Id used for "Tus me gusta" where a playlist id is expected.
pub const LIKED_ID: &str = "liked";
/// Most songs read from one list.
const MAX_TRACKS: usize = 1000;
/// A token is renewed this long before it runs out.
const GRACE_MS: u64 = 60_000;

/// Persisted-query hashes of the web player (same as the Kotlin `SpotifyHashProvider`).
fn hash(operation: &str) -> &'static str {
    match operation {
        "profileAttributes" => "53bcb064f6cd18c23f752bc324a791194d20df612d8e1239c735144ab0399ced",
        "libraryV3" => "973e511ca44261fda7eebac8b653155e7caee3675abb4fb110cc1b8c78b091c3",
        "fetchPlaylist" => "346811f856fb0b7e4f6c59f8ebea78dd081c6e2fb01b77c954b26259d5fc6763",
        "fetchLibraryTracks" => "087278b20b743578a6262c2b0b4bcd20d879c503cc359a2285baf083ef944240",
        "searchDesktop" => "4801118d4a100f756e833d33984436a3899cff359c532f8fd3aaf174b60b3b49",
        "canvas" => "575138ab27cd5c1b3e54da54d0a7cc8d85485402de26340c2145f0f6bb5e7a9f",
        _ => "",
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub name: String,
    pub avatar: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub owner: Option<String>,
    pub image: Option<String>,
    pub count: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub id: String,
    pub name: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub duration_ms: u64,
    pub image: Option<String>,
    pub explicit: bool,
}

/// A signed-in Spotify session. Safe to share between threads.
pub struct Spotify {
    agent: ureq::Agent,
    sp_dc: String,
    sp_key: String,
    auth: Auth,
    token: Mutex<Option<Token>>,
}

impl Spotify {
    /// `sp_dc` (and `sp_key`, may be empty) from the user's browser sign-in.
    pub fn new(sp_dc: &str, sp_key: &str) -> Self {
        Spotify {
            agent: http_agent(),
            sp_dc: sp_dc.to_string(),
            sp_key: sp_key.to_string(),
            auth: Auth::new(),
            token: Mutex::new(None),
        }
    }

    fn access_token(&self) -> Result<String, Error> {
        let mut token = self.token.lock().unwrap();
        if let Some(t) = token
            .as_ref()
            .filter(|t| t.expires_at > unix_millis() + GRACE_MS)
        {
            return Ok(t.access.clone());
        }
        let fresh = self.auth.token(&self.agent, &self.sp_dc, &self.sp_key)?;
        let access = fresh.access.clone();
        *token = Some(fresh);
        Ok(access)
    }

    fn gql(&self, operation: &str, variables: Value) -> Result<Value, Error> {
        let token = self.access_token()?;
        let body = json!({
            "variables": variables,
            "operationName": operation,
            "extensions": { "persistedQuery": { "version": 1, "sha256Hash": hash(operation) } }
        })
        .to_string();
        for attempt in 0..3u64 {
            let response = self
                .agent
                .post(GQL_URL)
                .header("Authorization", &format!("Bearer {token}"))
                .header("User-Agent", USER_AGENT)
                .header("app-platform", "WebPlayer")
                .header("Origin", "https://open.spotify.com")
                .header("Referer", "https://open.spotify.com/")
                .header("Accept", "application/json")
                .header("Content-Type", "application/json;charset=UTF-8")
                .send(body.as_str());
            match read_body(response) {
                Err(Error::Http(429)) if attempt < 2 => {
                    thread::sleep(Duration::from_secs(2 * (attempt + 1)));
                }
                Err(Error::SignedOut) => {
                    *self.token.lock().unwrap() = None;
                    return Err(Error::SignedOut);
                }
                Err(e) => return Err(e),
                Ok(text) => {
                    let v: Value =
                        serde_json::from_str(&text).map_err(|e| Error::Parse(e.to_string()))?;
                    if let Some(message) = v["errors"][0]["message"].as_str() {
                        return Err(Error::Parse(format!("{operation}: {message}")));
                    }
                    return Ok(v);
                }
            }
        }
        Err(Error::Http(429))
    }

    pub fn me(&self) -> Result<Profile, Error> {
        let v = self.gql("profileAttributes", json!({}))?;
        let profile = &v["data"]["me"]["profile"];
        Ok(Profile {
            name: profile["name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("Spotify")
                .to_string(),
            avatar: best_image(&profile["avatar"]["sources"]),
        })
    }

    /// The account's playlists, its own and followed, from every folder.
    pub fn playlists(&self) -> Result<Vec<Playlist>, Error> {
        let mut all: Vec<Playlist> = Vec::new();
        let mut offset = 0;
        while offset < 500 {
            let v = self.gql(
                "libraryV3",
                json!({
                    "filters": ["Playlists"],
                    "order": null,
                    "textFilter": "",
                    "features": ["LIKED_SONGS", "YOUR_EPISODES_V2", "PRERELEASES", "EVENTS"],
                    "limit": 50,
                    "offset": offset,
                    "flatten": true,
                    "expandedFolders": [],
                    "folderUri": null,
                    "includeFoldersWhenFlattening": false
                }),
            )?;
            let library = &v["data"]["me"]["libraryV3"];
            let items = library["items"].as_array().cloned().unwrap_or_default();
            all.extend(items.iter().filter_map(|i| parse_playlist(&i["item"])));
            let total = library["totalCount"].as_u64().unwrap_or(0) as usize;
            if items.len() < 50 || all.len() >= total {
                break;
            }
            offset += 50;
        }
        let mut seen = std::collections::HashSet::new();
        all.retain(|p| seen.insert(p.id.clone()));
        Ok(all)
    }

    /// Number of songs in "Tus me gusta".
    /// Spotify Canvas (the short looping video) of a song: the first search result whose
    /// artist is one of the song's, so a Canvas never lands on the wrong song.
    pub fn canvas_for(&self, title: &str, artist: &str) -> Result<Option<String>, Error> {
        let wanted: Vec<String> = artist
            .to_lowercase()
            .split([',', '&'])
            .flat_map(|a| a.split(" feat").next())
            .map(|a| a.trim().to_string())
            .filter(|a| !a.is_empty())
            .collect();
        let found = self.gql(
            "searchDesktop",
            json!({
                "searchTerm": format!("{title} {artist}"), "offset": 0, "limit": 5,
                "numberOfTopResults": 5, "includeAudiobooks": false,
                "includeArtistHasConcertsField": false, "includePreReleases": false,
                "includeLocalConcertsField": false, "includeAuthors": false
            }),
        )?;
        let tracks = found["data"]["searchV2"]["tracksV2"]["items"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|i| parse_track(&i["item"]))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let Some(track) = tracks.into_iter().find(|t| {
            t.artists.iter().any(|a| {
                let a = a.to_lowercase();
                wanted
                    .iter()
                    .any(|w| a.contains(w.as_str()) || w.contains(a.as_str()))
            })
        }) else {
            return Ok(None);
        };
        let canvas = self.gql(
            "canvas",
            json!({ "trackUri": format!("spotify:track:{}", track.id) }),
        )?;
        Ok(canvas["data"]["trackUnion"]["canvas"]["url"]
            .as_str()
            .filter(|u| !u.is_empty())
            .map(str::to_string))
    }

    pub fn liked_count(&self) -> Result<u32, Error> {
        let v = self.gql("fetchLibraryTracks", json!({ "offset": 0, "limit": 1 }))?;
        Ok(v["data"]["me"]["library"]["tracks"]["totalCount"]
            .as_u64()
            .unwrap_or(0) as u32)
    }

    /// Songs of a playlist (or of "Tus me gusta" with [`LIKED_ID`]), up to 1000.
    /// `on_page(read, total)` is called after each page.
    pub fn tracks(
        &self,
        playlist_id: &str,
        mut on_page: impl FnMut(usize, usize),
    ) -> Result<Vec<Track>, Error> {
        let mut out = Vec::new();
        let mut offset = 0usize;
        while out.len() < MAX_TRACKS {
            let (items, total) = if playlist_id == LIKED_ID {
                let v = self.gql(
                    "fetchLibraryTracks",
                    json!({ "offset": offset, "limit": 50 }),
                )?;
                let tracks = &v["data"]["me"]["library"]["tracks"];
                let items: Vec<Value> = tracks["items"]
                    .as_array()
                    .map(|a| a.iter().map(|i| i["track"].clone()).collect())
                    .unwrap_or_default();
                (items, tracks["totalCount"].as_u64().unwrap_or(0) as usize)
            } else {
                let v = self.gql(
                    "fetchPlaylist",
                    json!({
                        "uri": format!("spotify:playlist:{playlist_id}"),
                        "offset": offset,
                        "limit": 100,
                        "enableWatchFeedEntrypoint": false
                    }),
                )?;
                let content = &v["data"]["playlistV2"]["content"];
                let items: Vec<Value> = content["items"]
                    .as_array()
                    .map(|a| a.iter().map(|i| i["itemV2"].clone()).collect())
                    .unwrap_or_default();
                (items, content["totalCount"].as_u64().unwrap_or(0) as usize)
            };
            let read = items.len();
            out.extend(items.iter().filter_map(parse_track));
            on_page((offset + read).min(total), total);
            if read == 0 || offset + read >= total {
                break;
            }
            offset += read;
        }
        out.truncate(MAX_TRACKS);
        Ok(out)
    }
}

/// A medium-size image (200–400 px wide) or the first one.
fn best_image(sources: &Value) -> Option<String> {
    let list = sources.as_array()?;
    list.iter()
        .find(|s| (200..=400).contains(&s["width"].as_u64().unwrap_or(0)))
        .or_else(|| list.first())
        .and_then(|s| s["url"].as_str())
        .map(str::to_string)
}

fn last_part(uri: &str) -> &str {
    uri.rsplit(':').next().unwrap_or(uri)
}

fn parse_playlist(wrapper: &Value) -> Option<Playlist> {
    if wrapper["__typename"] != "PlaylistResponseWrapper" {
        return None;
    }
    let data = &wrapper["data"];
    if data["__typename"] != "Playlist" {
        return None;
    }
    let uri = wrapper["_uri"].as_str()?;
    let image = data["images"]["items"]
        .as_array()
        .and_then(|groups| groups.iter().find_map(|g| best_image(&g["sources"])));
    let count = ["content", "contents", "tracks", "tracksV2"]
        .iter()
        .find_map(|k| data[*k]["totalCount"].as_u64())
        .or_else(|| data["totalCount"].as_u64())
        .map(|n| n as u32);
    Some(Playlist {
        id: last_part(uri).to_string(),
        name: data["name"].as_str().unwrap_or("").to_string(),
        owner: data["ownerV2"]["data"]["name"].as_str().map(str::to_string),
        image,
        count,
    })
}

/// A playlist or library item (`{ _uri, data }`); episodes and local files are skipped.
fn parse_track(item: &Value) -> Option<Track> {
    let data = &item["data"];
    if data["__typename"].as_str().is_some_and(|t| t != "Track") {
        return None;
    }
    let name = data["name"].as_str().filter(|s| !s.trim().is_empty())?;
    let uri = item["_uri"]
        .as_str()
        .or_else(|| item["uri"].as_str())
        .or_else(|| data["uri"].as_str())
        .unwrap_or("");
    let artists = data["artists"]["items"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x["profile"]["name"].as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let album = &data["albumOfTrack"];
    let duration_ms = ["trackDuration", "duration"]
        .iter()
        .find_map(|k| data[*k]["totalMilliseconds"].as_u64().filter(|d| *d > 0))
        .unwrap_or(0);
    Some(Track {
        id: last_part(uri).to_string(),
        name: name.to_string(),
        artists,
        album: album["name"].as_str().map(str::to_string),
        duration_ms,
        image: best_image(&album["coverArt"]["sources"]),
        explicit: data["contentRating"]["label"] == "EXPLICIT",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_library_items() {
        let wrapper = json!({
            "__typename": "PlaylistResponseWrapper",
            "_uri": "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M",
            "data": {
                "__typename": "Playlist",
                "name": "Today's Top Hits",
                "ownerV2": { "data": { "name": "Spotify" } },
                "images": { "items": [ { "sources": [
                    { "url": "https://i/large", "width": 640 },
                    { "url": "https://i/medium", "width": 300 }
                ] } ] },
                "content": { "totalCount": 50 }
            }
        });
        let p = parse_playlist(&wrapper).unwrap();
        assert_eq!(p.id, "37i9dQZF1DXcBWIGoYBM5M");
        assert_eq!(p.image.as_deref(), Some("https://i/medium"));
        assert_eq!(p.count, Some(50));
        assert!(parse_playlist(&json!({ "__typename": "FolderResponseWrapper" })).is_none());

        let item = json!({
            "_uri": "spotify:track:abc",
            "data": {
                "__typename": "Track",
                "name": "Despacito",
                "artists": { "items": [ { "profile": { "name": "Luis Fonsi" } }, { "profile": { "name": "Daddy Yankee" } } ] },
                "albumOfTrack": { "name": "VIDA", "coverArt": { "sources": [ { "url": "https://i/c", "width": 300 } ] } },
                "trackDuration": { "totalMilliseconds": 229360 },
                "contentRating": { "label": "NONE" }
            }
        });
        let t = parse_track(&item).unwrap();
        assert_eq!(t.id, "abc");
        assert_eq!(t.artists, vec!["Luis Fonsi", "Daddy Yankee"]);
        assert_eq!(t.duration_ms, 229_360);
        assert!(!t.explicit);
        let episode = json!({ "_uri": "spotify:episode:x", "data": { "__typename": "Episode", "name": "Ep" } });
        assert!(parse_track(&episode).is_none());
    }
}
