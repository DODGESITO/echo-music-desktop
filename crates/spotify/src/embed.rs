//! Songs of a public Spotify playlist from its link, without signing in (Kotlin
//! `SpotifyImporter`): the embed page carries the list as JSON.

use crate::{Error, USER_AGENT, http_agent, read_body};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct EmbedTrack {
    pub title: String,
    /// Artists as Spotify writes them ("A, B").
    pub artist: String,
    pub duration_ms: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EmbedPlaylist {
    pub id: String,
    pub title: String,
    pub author: String,
    pub image: Option<String>,
    pub tracks: Vec<EmbedTrack>,
}

/// The playlist id in a link (`open.spotify.com/playlist/…`, `spotify:playlist:…`) or a bare id.
pub fn playlist_id(input: &str) -> Option<String> {
    let text = input.trim();
    let id_after = |marker: &str| -> Option<String> {
        let rest = &text[text.find(marker)? + marker.len()..];
        let id: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        (!id.is_empty()).then_some(id)
    };
    // Also "open.spotify.com/intl-es/playlist/…" and "/embed/playlist/…".
    text.contains("spotify.com/")
        .then(|| id_after("/playlist/"))
        .flatten()
        .or_else(|| id_after("spotify:playlist:"))
        .or_else(|| {
            (text.len() == 22 && text.chars().all(|c| c.is_ascii_alphanumeric()))
                .then(|| text.to_string())
        })
}

pub fn fetch(id: &str) -> Result<EmbedPlaylist, Error> {
    let html = read_body(
        http_agent()
            .get(&format!("https://open.spotify.com/embed/playlist/{id}"))
            .header("User-Agent", USER_AGENT)
            .call(),
    )?;
    parse(id, &html)
}

fn parse(id: &str, html: &str) -> Result<EmbedPlaylist, Error> {
    let not_found = || Error::Parse("no se encontró la playlist (¿es privada?)".into());
    let start = html
        .find("<script id=\"__NEXT_DATA__\"")
        .ok_or_else(not_found)?;
    let rest = &html[start..];
    let body_start = rest.find('>').ok_or_else(not_found)? + 1;
    let body_end = rest.find("</script>").ok_or_else(not_found)?;
    let root: Value = serde_json::from_str(&rest[body_start..body_end])
        .map_err(|e| Error::Parse(e.to_string()))?;
    let entity = &root["props"]["pageProps"]["state"]["data"]["entity"];
    if !entity.is_object() {
        return Err(not_found());
    }
    let tracks = entity["trackList"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|t| {
                    Some(EmbedTrack {
                        title: t["title"]
                            .as_str()
                            .filter(|s| !s.trim().is_empty())?
                            .to_string(),
                        artist: t["subtitle"].as_str().unwrap_or("").replace('\u{a0}', " "),
                        duration_ms: t["duration"].as_u64().unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(EmbedPlaylist {
        id: id.to_string(),
        title: entity["name"]
            .as_str()
            .unwrap_or("Playlist de Spotify")
            .to_string(),
        author: entity["subtitle"].as_str().unwrap_or("Spotify").to_string(),
        image: entity["coverArt"]["sources"][0]["url"]
            .as_str()
            .map(str::to_string),
        tracks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_playlist_ids() {
        let id = "37i9dQZF1DXcBWIGoYBM5M";
        assert_eq!(
            playlist_id(&format!("https://open.spotify.com/playlist/{id}?si=abc")).as_deref(),
            Some(id)
        );
        assert_eq!(
            playlist_id(&format!("https://open.spotify.com/intl-es/playlist/{id}")).as_deref(),
            Some(id)
        );
        assert_eq!(playlist_id("https://example.com/playlist/abc"), None);
        assert_eq!(
            playlist_id(&format!("spotify:playlist:{id}")).as_deref(),
            Some(id)
        );
        assert_eq!(playlist_id(id).as_deref(), Some(id));
        assert_eq!(playlist_id("hola"), None);
    }

    #[test]
    fn parses_the_embed_page() {
        let html = r#"<html><script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"state":{"data":{"entity":{"name":"Mix","subtitle":"Ana","coverArt":{"sources":[{"url":"https://i/x"}]},"trackList":[{"title":"Uno","subtitle":"A, B","duration":200000},{"title":" "}]}}}}}}</script></html>"#;
        let p = parse("x", html).unwrap();
        assert_eq!(p.title, "Mix");
        assert_eq!(p.image.as_deref(), Some("https://i/x"));
        assert_eq!(p.tracks.len(), 1);
        assert_eq!(p.tracks[0].artist, "A, B");
        assert!(parse("x", "<html></html>").is_err());
    }
}

#[cfg(test)]
mod live {
    /// Needs internet: `cargo test -p spotify -- --ignored`.
    #[test]
    #[ignore]
    fn live_public_playlist() {
        let p = super::fetch("37i9dQZF1DXcBWIGoYBM5M").unwrap();
        println!("{} · {} · {} songs", p.title, p.author, p.tracks.len());
        for t in p.tracks.iter().take(3) {
            println!("  {} — {} ({} ms)", t.title, t.artist, t.duration_ms);
        }
        assert!(p.tracks.len() >= 10);
    }
}
