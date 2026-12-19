use crate::client::{WEB_REMIX, YtMusic};
use crate::error::Error;
use crate::models::{Song, parse_list_item};
use serde_json::{Value, json};

/// `params` for the "Songs" filter of the search page.
const FILTER_SONGS: &str = "EgWKAQIIAWoKEAkQBRAKEAMQBA==";
/// `params` for the "Videos" filter.
const FILTER_VIDEOS: &str = "EgWKAQIQAWoKEAkQChAFEAMQBA==";

impl YtMusic {
    /// Searches songs only (the "Songs" tab of YouTube Music).
    pub fn search_songs(&self, query: &str) -> Result<Vec<Song>, Error> {
        let body = json!({ "query": query, "params": FILTER_SONGS });
        let response = self.post("search", &WEB_REMIX, body)?;
        Ok(parse_search_songs(&response))
    }

    /// Searches videos (the "Videos" tab). The flag is true for official music videos ("OMV").
    pub fn search_videos(&self, query: &str) -> Result<Vec<(Song, bool)>, Error> {
        let body = json!({ "query": query, "params": FILTER_VIDEOS });
        let response = self.post("search", &WEB_REMIX, body)?;
        Ok(parse_search_videos(&response))
    }
}

pub(crate) fn parse_search_videos(response: &Value) -> Vec<(Song, bool)> {
    let sections = response["contents"]["tabbedSearchResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]
        ["sectionListRenderer"]["contents"]
        .as_array();
    sections
        .into_iter()
        .flatten()
        .filter_map(|section| section["musicShelfRenderer"]["contents"].as_array())
        .flatten()
        .filter_map(|item| {
            let row = &item["musicResponsiveListItemRenderer"];
            let song = parse_list_item(row)?;
            Some((song, row.to_string().contains("MUSIC_VIDEO_TYPE_OMV")))
        })
        .collect()
}

pub(crate) fn parse_search_songs(response: &Value) -> Vec<Song> {
    let sections = response["contents"]["tabbedSearchResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]
        ["sectionListRenderer"]["contents"]
        .as_array();
    sections
        .into_iter()
        .flatten()
        .filter_map(|section| section["musicShelfRenderer"]["contents"].as_array())
        .flatten()
        .filter_map(|item| parse_list_item(&item["musicResponsiveListItemRenderer"]))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_song_shelf_and_skips_other_sections() {
        let row = json!({ "musicResponsiveListItemRenderer": {
            "playlistItemData": { "videoId": "abc123" },
            "flexColumns": [
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [ { "text": "Song" } ] } } },
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [
                    { "text": "Artist" }, { "text": " • " }, { "text": "3:25" } ] } } } ] } });
        let response = json!({ "contents": { "tabbedSearchResultsRenderer": { "tabs": [ { "tabRenderer": {
            "content": { "sectionListRenderer": { "contents": [
                { "itemSectionRenderer": {} },
                { "musicShelfRenderer": { "contents": [ row, { "other": 1 } ] } } ] } } } } ] } } });
        let songs = parse_search_songs(&response);
        assert_eq!(songs.len(), 1);
        assert_eq!(songs[0].video_id, "abc123");
        assert_eq!(songs[0].artists, vec!["Artist"]);
    }
}
