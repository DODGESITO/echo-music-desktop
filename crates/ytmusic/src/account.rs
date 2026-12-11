//! Signed-in features (need [`YtMusic::set_cookie`]): profile, library playlists, likes and
//! playlist editing. Ported from the Kotlin `YouTube`/`InnerTube` account calls.

use crate::client::{WEB_REMIX, YtMusic};
use crate::error::Error;
use crate::models::{Item, ItemKind, parse_two_row_item, runs_text, thumbnail_of};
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
        let response = self.browse_raw("FEmusic_liked_playlists", None)?;
        let mut items = two_row_items(&response);
        let mut token = next_continuation(&response);
        for _ in 0..MAX_LIBRARY_PAGES {
            let Some(t) = token.take() else { break };
            let more = self.browse_continuation_raw(&t)?;
            items.extend(two_row_items(&more));
            token = next_continuation(&more);
        }
        let mut seen = std::collections::HashSet::new();
        items.retain(|i| {
            i.kind == ItemKind::Playlist
                && !matches!(i.id.trim_start_matches("VL"), "LM" | "SE")
                && seen.insert(i.id.clone())
        });
        Ok(items)
    }

    /// Adds a song to one of the user's playlists on YouTube Music.
    pub fn add_to_playlist(&self, playlist_id: &str, video_id: &str) -> Result<(), Error> {
        self.require_login()?;
        let response = self.post_login(
            "browse/edit_playlist",
            &WEB_REMIX,
            json!({
                "playlistId": playlist_id.trim_start_matches("VL"),
                "actions": [ { "action": "ACTION_ADD_VIDEO", "addedVideoId": video_id } ],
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
