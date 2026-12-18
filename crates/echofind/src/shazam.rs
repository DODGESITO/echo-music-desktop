//! Asks Shazam what a signature is (the phone app's Shazam client).

use serde_json::{Value, json};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub cover: Option<String>,
    /// The song's YouTube video, when Shazam knows it.
    pub youtube_id: Option<String>,
}

const USER_AGENTS: [&str; 5] = [
    "Dalvik/2.1.0 (Linux; U; Android 5.0.2; VS980 4G Build/LRX22G)",
    "Dalvik/1.6.0 (Linux; U; Android 4.4.2; SM-T210 Build/KOT49H)",
    "Dalvik/2.1.0 (Linux; U; Android 5.1.1; SM-P905V Build/LMY47X)",
    "Dalvik/2.1.0 (Linux; U; Android 6.0.1; SM-G920F Build/MMB29K)",
    "Dalvik/2.1.0 (Linux; U; Android 5.0; SM-G900F Build/LRX21T)",
];
const TIMEZONES: [&str; 6] = [
    "Europe/Paris",
    "Europe/London",
    "America/New_York",
    "America/Los_Angeles",
    "Asia/Tokyo",
    "Asia/Dubai",
];

fn random() -> u64 {
    let mut h = RandomState::new().build_hasher();
    h.write_u64(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0),
    );
    h.finish()
}

fn uuid() -> String {
    let (a, b) = (random(), random());
    format!(
        "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
        a >> 32,
        (a >> 16) & 0xffff,
        a & 0xfff,
        0x8000 | (b >> 48) & 0x3fff,
        b & 0xffff_ffff_ffff
    )
}

/// `Ok(None)` when Shazam didn't recognize it.
pub fn recognize(signature: &str, sample_ms: u64) -> Result<Option<Found>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .http_status_as_error(false)
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let unit = |r: u64| (r % 1_000_000) as f64 / 1_000_000.0;
    let body = json!({
        "geolocation": {
            "altitude": unit(random()) * 400.0 + 100.0,
            "latitude": unit(random()) * 180.0 - 90.0,
            "longitude": unit(random()) * 360.0 - 180.0
        },
        "signature": { "samplems": sample_ms, "timestamp": now, "uri": signature },
        "timestamp": now,
        "timezone": TIMEZONES[(random() % TIMEZONES.len() as u64) as usize]
    });
    let url = format!(
        "https://amp.shazam.com/discovery/v5/en/US/android/-/tag/{}/{}?sync=true&webv3=true&sampling=true&connected=&shazamapiversion=v3&sharehub=true&video=v3",
        uuid().to_uppercase(),
        uuid()
    );
    for attempt in 0..3u64 {
        let mut response = agent
            .post(&url)
            .header(
                "User-Agent",
                USER_AGENTS[(random() % USER_AGENTS.len() as u64) as usize],
            )
            .header("Content-Language", "en_US")
            .header("Content-Type", "application/json")
            .send(body.to_string())
            .map_err(|e| format!("No se pudo conectar con el servicio: {e}"))?;
        match response.status().as_u16() {
            200..=299 => {
                let text = response
                    .body_mut()
                    .read_to_string()
                    .map_err(|e| e.to_string())?;
                let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
                return Ok(parse(&v));
            }
            404 => return Ok(None),
            429 if attempt < 2 => std::thread::sleep(Duration::from_secs(2 << attempt)),
            429 => return Err("Demasiados intentos seguidos. Espera un momento.".into()),
            code @ 500..=599 => {
                return Err(format!("El servicio no está disponible ahora ({code})."));
            }
            code => return Err(format!("El reconocimiento falló (error {code}).")),
        }
    }
    Err("El reconocimiento falló.".into())
}

fn text(v: &Value) -> Option<String> {
    v.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn parse(v: &Value) -> Option<Found> {
    let track = &v["track"];
    let title = text(&track["title"])?;
    let sections = track["sections"].as_array();
    let album = sections
        .and_then(|s| s.iter().find(|x| x["type"] == "SONG"))
        .and_then(|s| s["metadata"].as_array())
        .and_then(|m| m.iter().find(|x| x["title"] == "Album"))
        .and_then(|m| text(&m["text"]));
    let youtube_id = track["hub"]["options"]
        .as_array()
        .and_then(|o| {
            o.iter().find(|x| {
                x["type"]
                    .as_str()
                    .is_some_and(|t| t.to_lowercase().contains("video"))
            })
        })
        .and_then(|o| o["actions"][0]["uri"].as_str())
        .and_then(youtube_id_of);
    Some(Found {
        title,
        artist: text(&track["subtitle"]).unwrap_or_default(),
        album,
        cover: text(&track["images"]["coverarthq"]).or_else(|| text(&track["images"]["coverart"])),
        youtube_id,
    })
}

fn youtube_id_of(uri: &str) -> Option<String> {
    if let Some((_, rest)) = uri.rsplit_once("v=") {
        let id: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        return (id.len() == 11).then_some(id);
    }
    let last = uri.rsplit('/').next()?;
    (last.len() == 11).then(|| last.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_match() {
        let v = json!({ "track": {
            "title": "Despacito", "subtitle": "Luis Fonsi & Daddy Yankee",
            "images": { "coverart": "https://c/small", "coverarthq": "https://c/hq" },
            "sections": [ { "type": "SONG", "metadata": [ { "title": "Album", "text": "VIDA" } ] } ],
            "hub": { "options": [ { "type": "open" }, { "type": "video", "actions": [ { "uri": "https://youtu.be/kJQP7kiw5Fk" } ] } ] }
        }});
        let f = parse(&v).unwrap();
        assert_eq!(f.album.as_deref(), Some("VIDA"));
        assert_eq!(f.cover.as_deref(), Some("https://c/hq"));
        assert_eq!(f.youtube_id.as_deref(), Some("kJQP7kiw5Fk"));
        assert!(parse(&json!({ "matches": [] })).is_none());
        assert_eq!(
            youtube_id_of("https://www.youtube.com/watch?v=kJQP7kiw5Fk&x=1").as_deref(),
            Some("kJQP7kiw5Fk")
        );
        assert_eq!(uuid().len(), 36);
    }
}
