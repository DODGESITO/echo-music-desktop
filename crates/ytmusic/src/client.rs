use crate::error::Error;
use serde_json::{Value, json};
use std::sync::Mutex;
use std::time::Duration;

pub(crate) const ORIGIN_MUSIC: &str = "https://music.youtube.com";
const API_BASE: &str = "https://music.youtube.com/youtubei/v1/";

/// Firefox on Windows, as the Kotlin app sends for WEB_REMIX.
pub(crate) const USER_AGENT_WEB: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Gecko/20100101 Firefox/140.0";

/// One InnerTube client identity (what YouTube thinks is calling).
pub(crate) struct ClientInfo {
    pub name: &'static str,
    pub version: &'static str,
    /// Numeric id sent in `X-YouTube-Client-Name` (the header really holds the id).
    pub id: &'static str,
    pub user_agent: &'static str,
    pub os_name: Option<&'static str>,
    pub os_version: Option<&'static str>,
    pub device_make: Option<&'static str>,
    pub device_model: Option<&'static str>,
    pub android_sdk_version: Option<u32>,
}

/// The YouTube Music web client, used for browsing and search.
pub(crate) const WEB_REMIX: ClientInfo = ClientInfo {
    name: "WEB_REMIX",
    version: "1.20260213.01.00",
    id: "67",
    user_agent: USER_AGENT_WEB,
    os_name: None,
    os_version: None,
    device_make: None,
    device_model: None,
    android_sdk_version: None,
};

/// Apple Vision Pro client: hands out direct, unciphered audio URLs without login.
pub(crate) const VISIONOS: ClientInfo = ClientInfo {
    name: "VISIONOS",
    version: "0.1",
    id: "101",
    user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15",
    os_name: Some("visionOS"),
    os_version: Some("1.3.21O771"),
    device_make: Some("Apple"),
    device_model: Some("RealityDevice14,1"),
    android_sdk_version: None,
};

/// Meta Quest client (the version yt-dlp pins). Also gives direct audio URLs without login and
/// plays some songs that VISIONOS calls unavailable. Needs the visitor id.
pub(crate) const ANDROID_VR: ClientInfo = ClientInfo {
    name: "ANDROID_VR",
    version: "1.65.10",
    id: "28",
    user_agent: "com.google.android.apps.youtube.vr.oculus/1.65.10 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip",
    os_name: Some("Android"),
    os_version: Some("12L"),
    device_make: Some("Oculus"),
    device_model: Some("Quest 3"),
    android_sdk_version: Some(32),
};

/// Language and country for YouTube's answers, for example `es-PE` / `PE`.
#[derive(Clone, Debug)]
pub struct Locale {
    pub hl: String,
    pub gl: String,
}

impl Locale {
    /// Builds it from a BCP 47 tag such as `es-PE`; the country defaults to `US`.
    pub fn from_tag(tag: &str) -> Self {
        let tag = tag.replace('_', "-");
        let gl = tag
            .split('-')
            .skip(1)
            .find(|part| part.len() == 2 && part.chars().all(|c| c.is_ascii_alphabetic()))
            .map(|c| c.to_ascii_uppercase())
            .unwrap_or_else(|| "US".into());
        let hl = if tag.is_empty() {
            "en".to_string()
        } else {
            tag
        };
        Locale { hl, gl }
    }
}

/// HTTP agent with the timeouts and TLS setup the whole app uses (Windows certificate store).
pub fn http_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(20)))
        .timeout_recv_body(Some(Duration::from_secs(60)))
        .http_status_as_error(false)
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}

/// YouTube Music client. Safe to share between threads.
pub struct YtMusic {
    pub(crate) agent: ureq::Agent,
    locale: Mutex<Locale>,
    visitor_data: Mutex<Option<String>>,
    /// `Cookie` header of a signed-in YouTube Music session.
    cookie: Mutex<Option<String>>,
}

impl YtMusic {
    pub fn new(agent: ureq::Agent, locale: Locale) -> Self {
        YtMusic {
            agent,
            locale: Mutex::new(locale),
            visitor_data: Mutex::new(None),
            cookie: Mutex::new(None),
        }
    }

    /// Language and country of the content YouTube Music returns ("Idioma/País del contenido").
    pub fn set_locale(&self, locale: Locale) {
        *self.locale.lock().unwrap() = locale;
    }

    fn locale(&self) -> Locale {
        self.locale.lock().unwrap().clone()
    }

    /// Signs in with a YouTube Music cookie (`None` signs out).
    pub fn set_cookie(&self, cookie: Option<String>) {
        *self.cookie.lock().unwrap() = cookie
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty());
    }

    pub fn is_logged_in(&self) -> bool {
        self.cookie.lock().unwrap().is_some()
    }

    pub fn agent(&self) -> &ureq::Agent {
        &self.agent
    }

    /// The guest session id, fetched once and reused.
    pub fn visitor_data(&self) -> Result<String, Error> {
        if let Some(v) = self.visitor_data.lock().unwrap().clone() {
            return Ok(v);
        }
        let fresh = self.fetch_visitor_data()?;
        *self.visitor_data.lock().unwrap() = Some(fresh.clone());
        Ok(fresh)
    }

    /// Drops the guest session so the next request gets a new one.
    /// True once YouTube gave this session a visitor id.
    pub fn has_visitor_data(&self) -> bool {
        self.visitor_data.lock().unwrap().is_some()
    }

    pub fn reset_visitor_data(&self) {
        *self.visitor_data.lock().unwrap() = None;
    }

    fn fetch_visitor_data(&self) -> Result<String, Error> {
        let mut response = self
            .agent
            .get("https://music.youtube.com/sw.js_data")
            .header("User-Agent", USER_AGENT_WEB)
            .call()?;
        let status = response.status().as_u16();
        if status != 200 {
            return Err(Error::Http(status));
        }
        let body = response.body_mut().read_to_string()?;
        parse_visitor_data(&body)
    }

    /// POSTs `body` (plus the client context) to an InnerTube endpoint such as `search`.
    pub(crate) fn post(
        &self,
        endpoint: &str,
        client: &ClientInfo,
        body: Value,
    ) -> Result<Value, Error> {
        self.post_with(endpoint, client, body, false)
    }

    /// Like [`YtMusic::post`], with the account's cookie when signed in (WEB_REMIX only).
    pub(crate) fn post_login(
        &self,
        endpoint: &str,
        client: &ClientInfo,
        body: Value,
    ) -> Result<Value, Error> {
        self.post_with(endpoint, client, body, true)
    }

    fn post_with(
        &self,
        endpoint: &str,
        client: &ClientInfo,
        mut body: Value,
        login: bool,
    ) -> Result<Value, Error> {
        let visitor = self.visitor_data().ok();
        body["context"] = self.context(client, visitor.as_deref());
        let mut request = self
            .agent
            .post(format!("{API_BASE}{endpoint}"))
            .query("prettyPrint", "false")
            .header("Content-Type", "application/json")
            .header("User-Agent", client.user_agent)
            .header("X-Goog-Api-Format-Version", "1")
            .header("X-YouTube-Client-Name", client.id)
            .header("X-YouTube-Client-Version", client.version)
            .header("X-Origin", ORIGIN_MUSIC)
            .header("Referer", "https://music.youtube.com/")
            .header("Accept-Language", {
                let l = self.locale();
                format!("{},{};q=0.9,en;q=0.8", l.hl, l.gl)
            });
        // VISIONOS needs the visitor id too, or it answers without formats.
        if let Some(v) = &visitor {
            request = request.header("X-Goog-Visitor-Id", v);
        }
        let cookie = if login && client.name == WEB_REMIX.name {
            self.cookie.lock().unwrap().clone()
        } else {
            None
        };
        if let Some(cookie) = &cookie {
            request = request
                .header("Cookie", cookie)
                .header("X-Goog-AuthUser", "0");
            if let Some(auth) = sapisid_authorization(cookie, unix_time()) {
                request = request.header("Authorization", auth);
            }
        }
        let mut response = request.send(body.to_string())?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(Error::Http(status));
        }
        let text = response
            .body_mut()
            .with_config()
            .limit(32 * 1024 * 1024)
            .read_to_string()?;
        Ok(serde_json::from_str(&text)?)
    }

    /// Raw `browse` answer (home, explore, album, artist, playlist pages).
    pub fn browse_raw(&self, browse_id: &str, params: Option<&str>) -> Result<Value, Error> {
        let mut body = json!({ "browseId": browse_id });
        if let Some(p) = params {
            body["params"] = Value::from(p);
        }
        self.post_login("browse", &WEB_REMIX, body)
    }

    /// Raw `browse` continuation answer.
    pub fn browse_continuation_raw(&self, token: &str) -> Result<Value, Error> {
        self.post_login("browse", &WEB_REMIX, json!({ "continuation": token }))
    }

    /// Raw `next` answer: the "up next" list / radio for a song.
    pub fn next_raw(
        &self,
        video_id: Option<&str>,
        playlist_id: Option<&str>,
        params: Option<&str>,
    ) -> Result<Value, Error> {
        let mut body = json!({ "enablePersistentPlaylistPanel": true, "isAudioOnly": true, "tunerSettingValue": "AUTOMIX_SETTING_NORMAL" });
        if let Some(v) = video_id {
            body["videoId"] = Value::from(v);
        }
        if let Some(p) = playlist_id {
            body["playlistId"] = Value::from(p);
        }
        if let Some(p) = params {
            body["params"] = Value::from(p);
        }
        self.post_login("next", &WEB_REMIX, body)
    }

    fn context(&self, client: &ClientInfo, visitor: Option<&str>) -> Value {
        let locale = self.locale();
        let mut c = json!({
            "clientName": client.name,
            "clientVersion": client.version,
            "gl": locale.gl,
            "hl": locale.hl,
        });
        let optional = [
            ("osName", client.os_name),
            ("osVersion", client.os_version),
            ("deviceMake", client.device_make),
            ("deviceModel", client.device_model),
            ("visitorData", visitor),
        ];
        for (key, value) in optional {
            if let Some(v) = value {
                c[key] = Value::from(v);
            }
        }
        if let Some(sdk) = client.android_sdk_version {
            c["androidSdkVersion"] = Value::from(sdk);
        }
        json!({ "client": c, "user": {} })
    }
}

/// `sw.js_data` is `)]}'` + JSON; the visitor id is the first string in `[0][2]` that starts
/// with `Cgt` or `Cgs`.
pub(crate) fn parse_visitor_data(body: &str) -> Result<String, Error> {
    let json_text = body
        .get(5..)
        .ok_or_else(|| Error::Parse("sw.js_data too short".into()))?;
    let root: Value = serde_json::from_str(json_text)?;
    root[0][2]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .find(|s| s.starts_with("Cgt") || s.starts_with("Cgs"))
        })
        .map(str::to_owned)
        .ok_or_else(|| Error::Parse("no visitorData in sw.js_data".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_from_tag() {
        let l = Locale::from_tag("es-PE");
        assert_eq!((l.hl.as_str(), l.gl.as_str()), ("es-PE", "PE"));
        let l = Locale::from_tag("es");
        assert_eq!((l.hl.as_str(), l.gl.as_str()), ("es", "US"));
        let l = Locale::from_tag("zh-Hans-CN");
        assert_eq!(l.gl, "CN");
    }

    #[test]
    fn visitor_data_from_sw_js_data() {
        let body = ")]}'\n[[\"x\",1,[\"abc\",2,\"CgtLb2tFeGFtcGxl\",\"Cgs-later\"]]]";
        assert_eq!(parse_visitor_data(body).unwrap(), "CgtLb2tFeGFtcGxl");
        assert!(parse_visitor_data(")]}'\n[[1,2,[\"none\"]]]").is_err());
    }
}

fn unix_time() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// `SAPISIDHASH <time>_<sha1("<time> <SAPISID> <origin>")>`, the header YouTube asks of signed-in
/// web clients (same as the Kotlin `InnerTube.ytClient`).
pub(crate) fn sapisid_authorization(cookie: &str, time: u64) -> Option<String> {
    use sha1::{Digest, Sha1};
    let value = |name: &str| {
        cookie
            .split(';')
            .filter_map(|part| part.trim().split_once('='))
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v.to_string())
    };
    let sapisid = value("SAPISID").or_else(|| value("__Secure-3PAPISID"))?;
    let digest = Sha1::digest(format!("{time} {sapisid} {ORIGIN_MUSIC}").as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    Some(format!("SAPISIDHASH {time}_{hex}"))
}

#[cfg(test)]
mod auth_tests {
    use super::*;

    #[test]
    fn sapisid_hash_matches_known_value() {
        // sha1("1700000000 abc https://music.youtube.com")
        let auth = sapisid_authorization("SID=1; SAPISID=abc; HSID=2", 1_700_000_000).unwrap();
        assert_eq!(
            auth,
            "SAPISIDHASH 1700000000_2f3ec011e870f3fbd0238c090c2062c208cead32"
        );
        assert!(sapisid_authorization("SID=1", 1).is_none());
    }
}
