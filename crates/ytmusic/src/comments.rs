//! YouTube comments of a song (port of the Kotlin `YouTube.comments` / `commentReplies`).
//!
//! They come from the plain YouTube WEB client: YouTube Music's own panel turns replies off.
//! Text, author and likes now live in `frameworkUpdates` (comment entities); the thread list
//! gives the order, the ids and the "view replies" token.

use crate::client::{ClientInfo, USER_AGENT_WEB, YtMusic};
use crate::error::Error;
use serde_json::{Value, json};
use std::collections::HashMap;

const WEB: ClientInfo = ClientInfo {
    name: "WEB",
    version: "2.20260213.00.00",
    id: "1",
    user_agent: USER_AGENT_WEB,
    os_name: None,
    os_version: None,
    device_make: None,
    device_model: None,
    android_sdk_version: None,
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Comment {
    pub id: String,
    pub author: String,
    pub avatar: String,
    pub text: String,
    /// As YouTube writes it ("hace 2 años").
    pub published: String,
    /// As YouTube writes it ("1,2 k"); empty when nobody liked it.
    pub likes: String,
    pub reply_count: u32,
    /// Continuation for this comment's replies.
    pub reply_token: Option<String>,
}

/// One page of comments or replies and the token for the next one.
#[derive(Clone, Debug, Default)]
pub struct CommentPage {
    pub comments: Vec<Comment>,
    pub next: Option<String>,
}

impl YtMusic {
    /// First page of comments of a video.
    pub fn comments(&self, video_id: &str) -> Result<CommentPage, Error> {
        let response = self.post("next", &WEB, json!({ "videoId": video_id }))?;
        let Some(token) = first_comments_token(&response) else {
            // Comments turned off, or a song without a video page.
            return Ok(CommentPage::default());
        };
        self.comments_more(&token)
    }

    /// The next page of comments, or of a comment's replies.
    pub fn comments_more(&self, token: &str) -> Result<CommentPage, Error> {
        let response = self.post("next", &WEB, json!({ "continuation": token }))?;
        Ok(parse_page(&response))
    }
}

fn token_of(renderer: &Value) -> Option<String> {
    let token = renderer["continuationEndpoint"]["continuationCommand"]["token"]
        .as_str()
        .or_else(|| {
            renderer["button"]["buttonRenderer"]["command"]["continuationCommand"]["token"].as_str()
        })?;
    Some(token.to_string()).filter(|t| !t.is_empty())
}

fn first_comments_token(response: &Value) -> Option<String> {
    let contents =
        response["contents"]["twoColumnWatchNextResults"]["results"]["results"]["contents"]
            .as_array()
            .cloned()
            .unwrap_or_default();
    // The WEB comment section first: unlike YouTube Music's panel it allows replies.
    let in_contents = contents.iter().find_map(|c| {
        token_of(&c["continuationItemRenderer"]).or_else(|| {
            c["itemSectionRenderer"]["contents"]
                .as_array()?
                .iter()
                .find_map(|i| token_of(&i["continuationItemRenderer"]))
        })
    });
    in_contents.or_else(|| {
        response["engagementPanels"]
            .as_array()?
            .iter()
            .map(|p| &p["engagementPanelSectionListRenderer"])
            .find(|p| p["panelIdentifier"] == "engagement-panel-comments-section")?["content"]["sectionListRenderer"]["contents"]
            .as_array()?
            .iter()
            .filter_map(|c| c["itemSectionRenderer"]["contents"].as_array())
            .flatten()
            .find_map(|i| token_of(&i["continuationItemRenderer"]))
    })
}

fn runs_text(runs: &Value) -> String {
    if let Some(text) = runs["simpleText"].as_str() {
        return text.to_string();
    }
    runs["runs"]
        .as_array()
        .map(|r| r.iter().filter_map(|r| r["text"].as_str()).collect())
        .unwrap_or_default()
}

fn replies_token(thread: &Value) -> Option<String> {
    let replies = &thread["replies"]["commentRepliesRenderer"];
    replies["contents"]
        .as_array()
        .and_then(|c| {
            c.iter()
                .find_map(|c| token_of(&c["continuationItemRenderer"]))
        })
        .or_else(|| {
            let button = &replies["viewReplies"]["buttonRenderer"];
            button["command"]["continuationCommand"]["token"]
                .as_str()
                .or_else(|| button["navigationEndpoint"]["continuationCommand"]["token"].as_str())
                .map(str::to_string)
        })
}

/// A comment as the old renderer describes it (still sent for some videos).
fn from_renderer(r: &Value) -> Option<Comment> {
    Some(Comment {
        id: r["commentId"].as_str()?.to_string(),
        author: runs_text(&r["authorText"]),
        avatar: r["authorThumbnail"]["thumbnails"]
            .as_array()
            .and_then(|t| t.last())
            .and_then(|t| t["url"].as_str())
            .unwrap_or_default()
            .to_string(),
        text: runs_text(&r["contentText"]),
        published: runs_text(&r["publishedTimeText"]),
        likes: runs_text(&r["voteCount"]),
        reply_count: r["replyCount"].as_u64().unwrap_or(0) as u32,
        reply_token: None,
    })
}

fn parse_page(response: &Value) -> CommentPage {
    let items: Vec<&Value> = response["onResponseReceivedEndpoints"]
        .as_array()
        .map(|e| {
            e.iter()
                .flat_map(|e| {
                    let reload =
                        e["reloadContinuationItemsCommand"]["continuationItems"].as_array();
                    let append = e["appendContinuationItemsAction"]["continuationItems"].as_array();
                    reload.into_iter().chain(append).flatten()
                })
                .collect()
        })
        .unwrap_or_default();

    // The comment entities, by id, with their like and reply counts.
    let mutations: Vec<&Value> = response["frameworkUpdates"]["entityBatchUpdate"]["mutations"]
        .as_array()
        .map(|m| m.iter().map(|m| &m["payload"]).collect())
        .unwrap_or_default();
    let surfaces: HashMap<&str, &Value> = mutations
        .iter()
        .filter_map(|p| {
            let s = &p["engagementToolbarSurfaceEntityPayload"];
            Some((s["key"].as_str()?, &s["toolbar"]))
        })
        .collect();
    let mut entities: Vec<Comment> = Vec::new();
    for payload in &mutations {
        let e = &payload["commentEntityPayload"];
        let props = &e["properties"];
        let Some(id) = props["commentId"].as_str() else {
            continue;
        };
        let surface = props["toolbarSurfaceKey"]
            .as_str()
            .and_then(|k| surfaces.get(k))
            .copied()
            .unwrap_or(&Value::Null);
        let toolbar = |key: &str| {
            e["toolbar"][key]
                .as_str()
                .or_else(|| surface[key].as_str())
                .unwrap_or_default()
                .trim()
                .to_string()
        };
        let likes = toolbar("likeCountNotliked");
        entities.push(Comment {
            id: id.to_string(),
            author: e["author"]["displayName"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            avatar: e["author"]["avatarThumbnailUrl"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            text: props["content"]["content"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            published: props["publishedTime"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            likes: if likes == "0" { String::new() } else { likes },
            reply_count: toolbar("replyCount").parse().unwrap_or(0),
            reply_token: None,
        });
    }

    let mut comments: Vec<Comment> = Vec::new();
    let mut next = None;
    for item in &items {
        if let Some(token) = token_of(&item["continuationItemRenderer"]) {
            next.get_or_insert(token);
            continue;
        }
        let thread = &item["commentThreadRenderer"];
        let (id, legacy, reply_token) = if thread.is_object() {
            let legacy = from_renderer(&thread["comment"]["commentRenderer"]);
            let id = legacy.as_ref().map(|c| c.id.clone()).or_else(|| {
                thread["commentViewModel"]["commentViewModel"]["commentId"]
                    .as_str()
                    .map(str::to_string)
            });
            (id, legacy, replies_token(thread))
        } else if item["commentRenderer"].is_object() {
            let legacy = from_renderer(&item["commentRenderer"]);
            (legacy.as_ref().map(|c| c.id.clone()), legacy, None)
        } else {
            let id = item["commentViewModel"]["commentId"]
                .as_str()
                .map(str::to_string);
            (id, None, None)
        };
        let Some(id) = id else { continue };
        let mut comment = entities
            .iter()
            .find(|c| c.id == id)
            .cloned()
            .or(legacy)
            .unwrap_or_default();
        comment.id = id;
        comment.reply_token = reply_token;
        if !comment.text.trim().is_empty() && !comments.iter().any(|c| c.id == comment.id) {
            comments.push(comment);
        }
    }
    // Entities no thread pointed to (some reply pages only send entities).
    for entity in entities {
        if !entity.text.trim().is_empty() && !comments.iter().any(|c| c.id == entity.id) {
            comments.push(entity);
        }
    }
    CommentPage { comments, next }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_threads_entities_and_tokens() {
        let response = json!({
            "onResponseReceivedEndpoints": [{"reloadContinuationItemsCommand": {"continuationItems": [
                {"commentThreadRenderer": {
                    "commentViewModel": {"commentViewModel": {"commentId": "A"}},
                    "replies": {"commentRepliesRenderer": {"contents": [{"continuationItemRenderer": {
                        "continuationEndpoint": {"continuationCommand": {"token": "replies-A"}}}}]}}
                }},
                {"commentThreadRenderer": {"comment": {"commentRenderer": {
                    "commentId": "B", "authorText": {"simpleText": "@old"},
                    "contentText": {"runs": [{"text": "hola "}, {"text": "mundo"}]},
                    "replyCount": 0
                }}}},
                {"continuationItemRenderer": {"continuationEndpoint": {"continuationCommand": {"token": "more"}}}}
            ]}}],
            "frameworkUpdates": {"entityBatchUpdate": {"mutations": [
                {"payload": {"commentEntityPayload": {
                    "properties": {"commentId": "A", "content": {"content": "Temazo"}, "publishedTime": "hace 1 año", "toolbarSurfaceKey": "s1"},
                    "author": {"displayName": "@fan", "avatarThumbnailUrl": "https://a/x.jpg"}
                }}},
                {"payload": {"engagementToolbarSurfaceEntityPayload": {"key": "s1", "toolbar": {"likeCountNotliked": "1,2 k", "replyCount": "3"}}}}
            ]}}
        });
        let page = parse_page(&response);
        assert_eq!(page.next.as_deref(), Some("more"));
        assert_eq!(page.comments.len(), 2);
        let a = &page.comments[0];
        assert_eq!(
            (a.author.as_str(), a.text.as_str(), a.likes.as_str()),
            ("@fan", "Temazo", "1,2 k")
        );
        assert_eq!(a.reply_count, 3);
        assert_eq!(a.reply_token.as_deref(), Some("replies-A"));
        assert_eq!(page.comments[1].text, "hola mundo");
    }

    /// Live check against YouTube: `cargo test -p ytmusic live_comments -- --ignored`.
    #[test]
    #[ignore]
    fn live_comments() {
        let yt = YtMusic::new(crate::http_agent(), crate::Locale::from_tag("es-PE"));
        let page = yt.comments("kJQP7kiw5Fk").unwrap();
        println!(
            "{} comments, next: {}",
            page.comments.len(),
            page.next.is_some()
        );
        for c in page.comments.iter().take(3) {
            println!("{c:?}");
        }
        assert!(!page.comments.is_empty());
        let with_replies = page
            .comments
            .iter()
            .find(|c| c.reply_token.is_some())
            .unwrap();
        let replies = yt
            .comments_more(with_replies.reply_token.as_deref().unwrap())
            .unwrap();
        println!(
            "replies: {} (of {})",
            replies.comments.len(),
            with_replies.reply_count
        );
        for c in replies.comments.iter().take(2) {
            println!("{c:?}");
        }
        assert!(!replies.comments.is_empty());
        let more = yt.comments_more(page.next.as_deref().unwrap()).unwrap();
        println!("page 2: {}", more.comments.len());
        assert!(!more.comments.is_empty());
    }
}
