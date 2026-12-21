//! Signed-in features (need [`YtMusic::set_cookie`]): profile, library playlists, likes and
//! playlist editing. Ported from the Kotlin `YouTube`/`InnerTube` account calls.

use crate::client::{WEB_REMIX, YtMusic};
use crate::error::Error;
use crate::models::{Item, ItemKind, page_type, parse_two_row_item, runs_text, thumbnail_of};
use serde_json::{Value, json};

/// The signed-in Google account, from the account menu.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccountInfo {
    pub name: String,
    pub email: Option<String>,
    pub channel_handle: Option<String>,
    pub avatar_url: Option<String>,
}

/// Library pages followed at most (a page has ~25 playlists).
const MAX_LIBRARY_PAGES: usize = 20;

impl YtMusic {
    fn require_login(&self) -> Result<(), Error> {
        if self.is_logged_in() {
            Ok(())
        } else {
            Err(Error::NotLoggedIn)
        }
    }

    /// Name, email, handle and photo of the signed-in account. Fails if the cookie expired.
    pub fn account_info(&self) -> Result<AccountInfo, Error> {
        self.require_login()?;
        let response = self.post_login("account/account_menu", &WEB_REMIX, json!({}))?;
        parse_account_info(&response).ok_or(Error::NotLoggedIn)
    }

    /// Playlists in the user's library (without "Liked music" and "Episodes").
    pub fn library_playlists(&self) -> Result<Vec<Item>, Error> {
        self.require_login()?;
        let mut items = self.library_pages("FEmusic_liked_playlists", two_row_items)?;
        let mut seen = std::collections::HashSet::new();
        items.retain(|i| {
            i.kind == ItemKind::Playlist
                && !matches!(i.id.trim_start_matches("VL"), "LM" | "SE")
                && seen.insert(i.id.clone())
        });
        Ok(items)
    }

    /// Albums saved in the user's library.
    pub fn library_albums(&self) -> Result<Vec<Item>, Error> {
        self.require_login()?;
        let mut items = self.library_pages("FEmusic_liked_albums", two_row_items)?;
        let mut seen = std::collections::HashSet::new();
        items.retain(|i| i.kind == ItemKind::Album && seen.insert(i.id.clone()));
        Ok(items)
    }

    /// Followed artists plus the artists of the songs in the library, like the Artists tab
    /// of YouTube Music.
    pub fn library_artists(&self) -> Result<Vec<Item>, Error> {
        self.require_login()?;
        let followed = self.library_pages("FEmusic_library_corpus_artists", artist_rows);
        let from_songs = self.library_pages("FEmusic_library_corpus_track_artists", artist_rows);
        if let (Err(error), Err(_)) = (&followed, &from_songs) {
            return Err(error.clone());
        }
        let mut items = followed.unwrap_or_default();
        items.extend(from_songs.unwrap_or_default());
        let mut seen = std::collections::HashSet::new();
        items.retain(|i| seen.insert(i.id.clone()));
        Ok(items)
    }

    /// A library page and the pages after it, read with `parse`.
    fn library_pages(
        &self,
        browse_id: &str,
        parse: fn(&Value) -> Vec<Item>,
    ) -> Result<Vec<Item>, Error> {
        let response = self.browse_raw(browse_id, None)?;
        let mut items = parse(&response);
        let mut token = next_continuation(&response);
        for _ in 0..MAX_LIBRARY_PAGES {
            let Some(t) = token.take() else { break };
            let more = self.browse_continuation_raw(&t)?;
            items.extend(parse(&more));
            token = next_continuation(&more);
        }
        Ok(items)
    }

    /// Adds a song to one of the user's playlists on YouTube Music.
    pub fn add_to_playlist(&self, playlist_id: &str, video_id: &str) -> Result<(), Error> {
        self.edit_playlist(
            playlist_id,
            json!([ { "action": "ACTION_ADD_VIDEO", "addedVideoId": video_id } ]),
        )
    }

    /// Renames one of the user's playlists.
    pub fn rename_playlist(&self, playlist_id: &str, title: &str) -> Result<(), Error> {
        self.edit_playlist(
            playlist_id,
            json!([ { "action": "ACTION_SET_PLAYLIST_NAME", "playlistName": title } ]),
        )
    }

    /// Removes one entry (`set_video_id`, its position id) from one of the user's playlists.
    pub fn remove_from_playlist(
        &self,
        playlist_id: &str,
        video_id: &str,
        set_video_id: &str,
    ) -> Result<(), Error> {
        self.edit_playlist(
            playlist_id,
            json!([ {
                "action": "ACTION_REMOVE_VIDEO",
                "removedVideoId": video_id,
                "setVideoId": set_video_id,
            } ]),
        )
    }

    /// Moves an entry before `successor` (another position id), or to the end when `None`.
    pub fn move_in_playlist(
        &self,
        playlist_id: &str,
        set_video_id: &str,
        successor: Option<&str>,
    ) -> Result<(), Error> {
        let mut action =
            json!({ "action": "ACTION_MOVE_VIDEO_BEFORE", "setVideoId": set_video_id });
        if let Some(next) = successor {
            action["movedSetVideoIdSuccessor"] = Value::from(next);
        }
        self.edit_playlist(playlist_id, json!([action]))
    }

    /// Likes a song, or takes the like away ("Me gusta" is not a normal playlist).
    pub fn like_song(&self, video_id: &str, like: bool) -> Result<(), Error> {
        self.require_login()?;
        let endpoint = if like { "like/like" } else { "like/removelike" };
        self.post_login(
            endpoint,
            &WEB_REMIX,
            json!({ "target": { "videoId": video_id } }),
        )?;
        Ok(())
    }

    /// Video id and position id (`setVideoId`) of every entry of one of the user's playlists.
    pub fn playlist_set_ids(&self, playlist_id: &str) -> Result<Vec<(String, String)>, Error> {
        self.require_login()?;
        let browse_id = format!("VL{}", playlist_id.trim_start_matches("VL"));
        let mut response = self.browse_raw(&browse_id, None)?;
        let mut ids = Vec::new();
        for _ in 0..40 {
            let mut rows = Vec::new();
            crate::pages::collect_renderers(&response, "playlistItemData", &mut rows);
            ids.extend(rows.iter().filter_map(|d| {
                Some((
                    d["videoId"].as_str()?.to_string(),
                    d["playlistSetVideoId"].as_str()?.to_string(),
                ))
            }));
            let mut tokens = Vec::new();
            crate::pages::collect_renderers(&response, "continuationCommand", &mut tokens);
            let token = tokens
                .last()
                .and_then(|c| c["token"].as_str())
                .or_else(|| {
                    response["continuationContents"]["musicPlaylistShelfContinuation"]
                        ["continuations"][0]["nextContinuationData"]["continuation"]
                        .as_str()
                })
                .map(str::to_owned);
            let Some(token) = token else { break };
            response = self.browse_continuation_raw(&token)?;
        }
        Ok(ids)
    }

    fn edit_playlist(&self, playlist_id: &str, actions: Value) -> Result<(), Error> {
        self.require_login()?;
        let response = self.post_login(
            "browse/edit_playlist",
            &WEB_REMIX,
            json!({
                "playlistId": playlist_id.trim_start_matches("VL"),
                "actions": actions,
            }),
        )?;
        match response["status"].as_str() {
            Some("STATUS_SUCCEEDED") | None => Ok(()),
            Some(other) => Err(Error::Parse(format!("edit_playlist answered {other}"))),
        }
    }
}

pub(crate) fn parse_account_info(response: &Value) -> Option<AccountInfo> {
    let header = &response["actions"][0]["openPopupAction"]["popup"]["multiPageMenuRenderer"]["header"]
        ["activeAccountHeaderRenderer"];
    let name = runs_text(&header["accountName"]);
    if name.is_empty() {
        return None;
    }
    let text = |key: &str| Some(runs_text(&header[key])).filter(|s| !s.is_empty());
    Some(AccountInfo {
        name,
        email: text("email"),
        channel_handle: text("channelHandle"),
        avatar_url: thumbnail_of(&header["accountPhoto"]),
    })
}

fn two_row_items(response: &Value) -> Vec<Item> {
    let mut found = Vec::new();
    crate::pages::collect_renderers(response, "musicTwoRowItemRenderer", &mut found);
    found.into_iter().filter_map(parse_two_row_item).collect()
}

/// Artist rows (`musicResponsiveListItemRenderer` that open an artist page).
fn artist_rows(response: &Value) -> Vec<Item> {
    let mut found = Vec::new();
    crate::pages::collect_renderers(response, "musicResponsiveListItemRenderer", &mut found);
    found.into_iter().filter_map(parse_artist_row).collect()
}

fn parse_artist_row(r: &Value) -> Option<Item> {
    let nav = &r["navigationEndpoint"];
    let id = nav["browseEndpoint"]["browseId"].as_str()?;
    if !matches!(
        page_type(nav),
        "MUSIC_PAGE_TYPE_ARTIST" | "MUSIC_PAGE_TYPE_USER_CHANNEL" | ""
    ) || !id.starts_with("UC")
    {
        return None;
    }
    let column = |i: usize| {
        runs_text(&r["flexColumns"][i]["musicResponsiveListItemFlexColumnRenderer"]["text"])
    };
    let title = column(0);
    if title.is_empty() {
        return None;
    }
    Some(Item {
        kind: ItemKind::Artist,
        id: id.to_string(),
        params: None,
        title,
        subtitle: column(1),
        thumbnail: thumbnail_of(&r["thumbnail"]),
        color: None,
        song: None,
    })
}

/// Grid continuation token, in the old (`continuations`) or new (`continuationItemRenderer`) form.
fn next_continuation(response: &Value) -> Option<String> {
    let mut found = Vec::new();
    crate::pages::collect_renderers(response, "nextContinuationData", &mut found);
    if let Some(token) = found.iter().find_map(|d| d["continuation"].as_str()) {
        return Some(token.to_string());
    }
    found.clear();
    crate::pages::collect_renderers(response, "continuationCommand", &mut found);
    found
        .iter()
        .find_map(|d| d["token"].as_str())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_library_artist_rows() {
        let response = json!({ "contents": [ { "musicResponsiveListItemRenderer": {
            "navigationEndpoint": { "browseEndpoint": { "browseId": "UCabc",
                "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig": {
                    "pageType": "MUSIC_PAGE_TYPE_ARTIST" } } } },
            "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [ { "url": "https://x/a.jpg" } ] } } },
            "flexColumns": [
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [ { "text": "Band" } ] } } },
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [ { "text": "12 canciones" } ] } } } ] } },
            { "musicResponsiveListItemRenderer": { "playlistItemData": { "videoId": "v1" },
                "flexColumns": [ { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [ { "text": "Song" } ] } } } ] } } ] });
        let items = artist_rows(&response);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind, ItemKind::Artist);
        assert_eq!(items[0].id, "UCabc");
        assert_eq!(items[0].title, "Band");
        assert_eq!(items[0].subtitle, "12 canciones");
        assert_eq!(items[0].thumbnail.as_deref(), Some("https://x/a.jpg"));
    }

    #[test]
    fn reads_account_menu() {
        let response = json!({ "actions": [ { "openPopupAction": { "popup": { "multiPageMenuRenderer": { "header": {
            "activeAccountHeaderRenderer": {
                "accountName": { "runs": [ { "text": "Ana" } ] },
                "email": { "runs": [ { "text": "ana@example.com" } ] },
                "channelHandle": { "runs": [ { "text": "@ana" } ] },
                "accountPhoto": { "thumbnails": [ { "url": "small" }, { "url": "big" } ] } } } } } } } ] });
        let info = parse_account_info(&response).unwrap();
        assert_eq!(info.name, "Ana");
        assert_eq!(info.channel_handle.as_deref(), Some("@ana"));
        assert_eq!(info.avatar_url.as_deref(), Some("big"));
        assert!(parse_account_info(&json!({})).is_none());
    }

    #[test]
    fn finds_grid_continuation() {
        let old = json!({ "a": { "continuations": [ { "nextContinuationData": { "continuation": "C1" } } ] } });
        assert_eq!(next_continuation(&old).as_deref(), Some("C1"));
        let new = json!({ "x": [ { "continuationItemRenderer": { "continuationEndpoint": { "continuationCommand": { "token": "C2" } } } } ] });
        assert_eq!(next_continuation(&new).as_deref(), Some("C2"));
        assert!(next_continuation(&json!({})).is_none());
    }
}
