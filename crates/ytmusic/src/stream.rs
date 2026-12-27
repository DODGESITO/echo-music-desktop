//! Finding a playable audio URL for a song: InnerTube player with the VISIONOS client first,
//! then ANDROID_VR (some songs are "unavailable" to one client but not the other), then
//! `yt-dlp` if it is installed.

use crate::client::{ANDROID_VR, ClientInfo, ORIGIN_MUSIC, VISIONOS, YtMusic};
use crate::error::{Error, is_temporary_status};
use serde_json::{Value, json};
use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Waits before each new try when YouTube is busy (429/503) or the connection failed.
pub const RETRY_DELAYS: [Duration; 3] = [
    Duration::from_secs(3),
    Duration::from_secs(6),
    Duration::from_secs(12),
];

const YT_DLP_TIMEOUT: Duration = Duration::from_secs(15);

const IOS_UA: &str =
    "com.google.ios.youtube/21.26.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)";
const ANDROID_UA: &str = "com.google.android.youtube/21.26.364 (Linux; U; Android 15; en_US; Pixel 9 Pro; Build/AP4A.250205.002; Cronet/132.0.6834.79) gzip";
const ANDROID_MUSIC_UA: &str = "com.google.android.apps.youtube.music/8.39.42 (Linux; U; Android 15; en_US; Pixel 9 Pro; Build/AP4A.250205.002) gzip";
const ANDROID_VR_UA: &str = "com.google.android.apps.youtube.vr.oculus/1.65.10 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip";
const TVHTML5_UA: &str = "Mozilla/5.0(SMART-TV; Linux; Tizen 4.0.0.2) AppleWebkit/605.1.15 (KHTML, like Gecko) SamsungBrowser/9.2 TV Safari/605.1.15";
const VISIONOS_MEDIA_UA: &str = "com.google.ios.youtube/1.02 (Macintosh; Intel Mac OS X 10_15_4) AppleWebKit/605.1.15 (KHTML, like Gecko)";
const WEB_MEDIA_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36";
const ORIGIN_YOUTUBE: &str = "https://www.youtube.com";

/// A verified, playable AAC stream.
#[derive(Clone, Debug)]
pub struct AudioStream {
    pub url: String,
    /// Headers the stream host expects (User-Agent, and Origin/Referer for web clients).
    pub headers: Vec<(String, String)>,
    pub content_length: u64,
    pub bitrate: u64,
    pub duration: Option<Duration>,
    /// Loudness YouTube reports (dB; above 0 means louder than its reference).
    pub loudness_db: Option<f64>,
    /// Where the URL came from, for logs.
    pub source: &'static str,
}

/// Headers for a googlevideo URL, chosen from the client named in its `c=` parameter
/// (port of `PlayerClient.mediaHeadersFor`).
pub fn media_headers(url: &str) -> Vec<(String, String)> {
    let client = url
        .split(['?', '&'])
        .find_map(|p| p.strip_prefix("c="))
        .unwrap_or("IOS")
        .to_ascii_uppercase();
    let (ua, origin) = match client.as_str() {
        "VISIONOS" => (VISIONOS_MEDIA_UA, None),
        "ANDROID_VR" => (ANDROID_VR_UA, None),
        "ANDROID_MUSIC" => (ANDROID_MUSIC_UA, None),
        c if c.starts_with("ANDROID") => (ANDROID_UA, None),
        c if c.starts_with("TVHTML5") => (TVHTML5_UA, Some(ORIGIN_YOUTUBE)),
        "WEB_REMIX" => (WEB_MEDIA_UA, Some(ORIGIN_MUSIC)),
        c if c.starts_with("WEB") || c == "MWEB" => (WEB_MEDIA_UA, Some(ORIGIN_YOUTUBE)),
        _ => (IOS_UA, None),
    };
    let mut headers = vec![("User-Agent".to_string(), ua.to_string())];
    if let Some(origin) = origin {
        headers.push(("Origin".into(), origin.into()));
        headers.push(("Referer".into(), format!("{origin}/")));
    }
    headers
}

impl YtMusic {
    /// Finds a playable stream, retrying after [`RETRY_DELAYS`] while YouTube is busy.
    /// `on_retry(attempt, wait)` is called before each wait so the UI can say so.
    pub fn resolve_audio(
        &self,
        video_id: &str,
        low_quality: bool,
        mut on_retry: impl FnMut(usize, Duration),
    ) -> Result<AudioStream, Error> {
        let mut attempt = 0;
        loop {
            match self.resolve_once(video_id, low_quality) {
                Err(error) if error.is_temporary() && attempt < RETRY_DELAYS.len() => {
                    let wait = RETRY_DELAYS[attempt];
                    attempt += 1;
                    log::info!("{video_id}: YouTube busy ({error}), retry {attempt} in {wait:?}");
                    on_retry(attempt, wait);
                    thread::sleep(wait);
                }
                result => return result,
            }
        }
    }

    fn resolve_once(&self, video_id: &str, low_quality: bool) -> Result<AudioStream, Error> {
        let mut first_error = None;
        for (client, source) in [(&VISIONOS, "visionos"), (&ANDROID_VR, "android_vr")] {
            match self.player_stream(client, source, video_id, low_quality) {
                Ok(stream) => return Ok(stream),
                Err(error) => {
                    log::info!("{video_id}: {} failed: {error}", client.name);
                    // Keep a busy-server error over "unavailable", so the caller retries.
                    if first_error
                        .as_ref()
                        .is_none_or(|e: &Error| !e.is_temporary())
                    {
                        first_error = Some(error);
                    }
                }
            }
        }
        let first_error = first_error.unwrap_or_else(|| Error::Unplayable("no stream".into()));
        match self.yt_dlp_stream(video_id, low_quality) {
            Ok(Some(stream)) => Ok(stream),
            Ok(None) => {
                // A fresh guest session sometimes fixes the next try.
                self.reset_visitor_data();
                Err(first_error)
            }
            Err(error) => {
                self.reset_visitor_data();
                Err(if first_error.is_temporary() {
                    first_error
                } else {
                    error
                })
            }
        }
    }

    fn player_stream(
        &self,
        client: &ClientInfo,
        source: &'static str,
        video_id: &str,
        low_quality: bool,
    ) -> Result<AudioStream, Error> {
        let body = json!({ "videoId": video_id, "contentCheckOk": true, "racyCheckOk": true });
        let response = self.post("player", client, body)?;
        let mut stream = pick_aac_format(&response, low_quality)?;
        stream.source = source;
        stream.headers = media_headers(&stream.url);
        let probed = self.probe(&stream.url, &stream.headers)?;
        if stream.content_length == 0 {
            stream.content_length = probed;
        }
        Ok(stream)
    }

    /// The picture of a video for video mode: an H.264 MP4 up to `max_height` (its sound is not
    /// used: the song plays it). Muxed 360p ("itag 18") first, as in Kotlin.
    pub fn video_stream(&self, video_id: &str, max_height: u64) -> Result<VideoStream, Error> {
        let mut last = Error::Unplayable("no video".into());
        for client in [&VISIONOS, &ANDROID_VR] {
            let body = json!({ "videoId": video_id, "contentCheckOk": true, "racyCheckOk": true });
            match self
                .post("player", client, body)
                .and_then(|r| pick_video_format(&r, max_height))
            {
                Ok(mut stream) => {
                    stream.headers = media_headers(&stream.url);
                    if stream.content_length == 0 {
                        stream.content_length = self.probe(&stream.url, &stream.headers)?;
                    }
                    return Ok(stream);
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Runs `yt-dlp -g` for an m4a URL. `Ok(None)` when yt-dlp is missing or found nothing.
    fn yt_dlp_stream(
        &self,
        video_id: &str,
        low_quality: bool,
    ) -> Result<Option<AudioStream>, Error> {
        let format = if low_quality {
            "wa[ext=m4a]/ba[ext=m4a]"
        } else {
            "ba[ext=m4a]/wa[ext=m4a]"
        };
        let Some(url) = run_yt_dlp(&[
            "-g",
            "-f",
            format,
            &format!("https://www.youtube.com/watch?v={video_id}"),
        ]) else {
            return Ok(None);
        };
        let headers = media_headers(&url);
        let content_length = self.probe(&url, &headers)?;
        Ok(Some(AudioStream {
            url,
            headers,
            content_length,
            bitrate: 0,
            duration: None,
            loudness_db: None,
            source: "yt-dlp",
        }))
    }

    /// Asks for the first KB to check the URL really serves audio, and returns the file size.
    fn probe(&self, url: &str, headers: &[(String, String)]) -> Result<u64, Error> {
        let mut request = self.agent.get(url).header("Range", "bytes=0-1023");
        for (name, value) in headers {
            request = request.header(name, value);
        }
        let mut response = request.call()?;
        let status = response.status().as_u16();
        if status != 200 && status != 206 {
            return Err(if is_temporary_status(status) {
                Error::Http(status)
            } else {
                Error::Unplayable(format!("stream answered HTTP {status}"))
            });
        }
        let total = response
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit('/').next())
            .and_then(|v| v.parse::<u64>().ok())
            .or_else(|| {
                response
                    .headers()
                    .get("content-length")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse().ok())
            })
            .ok_or_else(|| Error::Parse("stream size unknown".into()))?;
        let _ = response.body_mut().read_to_vec();
        Ok(total)
    }
}

/// A video file for video mode.
#[derive(Clone, Debug)]
pub struct VideoStream {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub content_length: u64,
    pub height: u64,
}

pub(crate) fn pick_video_format(response: &Value, max_height: u64) -> Result<VideoStream, Error> {
    let playability = &response["playabilityStatus"];
    let status = playability["status"].as_str().unwrap_or("");
    if status != "OK" {
        let reason = playability["reason"].as_str().unwrap_or(status);
        return Err(Error::Unplayable(reason.to_string()));
    }
    let list = |key: &str| {
        response["streamingData"][key]
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    let height = |f: &Value| f["height"].as_u64().unwrap_or(0);
    let h264 = |f: &Value| {
        f["mimeType"]
            .as_str()
            .is_some_and(|m| m.starts_with("video/mp4") && m.contains("avc1"))
            && f["url"].is_string()
    };
    // The muxed file is a plain MP4 that Windows can seek in; the video-only ones are
    // fragmented (DASH) and are only the fallback.
    let chosen = list("formats")
        .into_iter()
        .filter(|f| h264(f) && height(f) <= max_height)
        .max_by_key(|f| height(f))
        .or_else(|| {
            list("adaptiveFormats")
                .into_iter()
                .filter(|f| h264(f) && height(f) <= max_height)
                .max_by_key(|f| (height(f), f["bitrate"].as_u64().unwrap_or(0)))
        })
        .ok_or_else(|| Error::Unplayable("no H.264 video format".into()))?;
    Ok(VideoStream {
        url: chosen["url"].as_str().unwrap_or_default().to_string(),
        headers: Vec::new(),
        content_length: chosen["contentLength"]
            .as_str()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        height: height(&chosen),
    })
}

/// Picks the best (or smallest) AAC audio format from a player response.
pub(crate) fn pick_aac_format(response: &Value, low_quality: bool) -> Result<AudioStream, Error> {
    let playability = &response["playabilityStatus"];
    let status = playability["status"].as_str().unwrap_or("");
    if status != "OK" {
        let reason = playability["reason"].as_str().unwrap_or(status);
        return Err(Error::Unplayable(reason.to_string()));
    }
    let formats = response["streamingData"]["adaptiveFormats"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let aac = formats.iter().filter(|f| {
        f["mimeType"]
            .as_str()
            .is_some_and(|m| m.starts_with("audio/mp4"))
            && f["url"].is_string()
    });
    let bitrate = |f: &&Value| f["bitrate"].as_u64().unwrap_or(0);
    let chosen = if low_quality {
        aac.min_by_key(bitrate)
    } else {
        aac.max_by_key(bitrate)
    }
    .ok_or_else(|| Error::Unplayable("no AAC audio format".into()))?;
    let number = |v: &Value| {
        v.as_str()
            .and_then(|s| s.parse::<u64>().ok())
            .or_else(|| v.as_u64())
    };
    let audio_config = &response["playerConfig"]["audioConfig"];
    Ok(AudioStream {
        url: chosen["url"].as_str().unwrap_or_default().to_string(),
        headers: Vec::new(),
        content_length: number(&chosen["contentLength"]).unwrap_or(0),
        bitrate: chosen["bitrate"].as_u64().unwrap_or(0),
        duration: number(&chosen["approxDurationMs"])
            .map(Duration::from_millis)
            .or_else(|| {
                number(&response["videoDetails"]["lengthSeconds"]).map(Duration::from_secs)
            }),
        loudness_db: relative_loudness(audio_config),
        source: "visionos",
    })
}

/// Runs yt-dlp hidden, with a timeout. Returns the first URL it prints.
fn run_yt_dlp(args: &[&str]) -> Option<String> {
    let mut command = Command::new("yt-dlp");
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut out = String::new();
        let _ = stdout.read_to_string(&mut out);
        out
    });
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return None,
            Ok(None) if started.elapsed() > YT_DLP_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => thread::sleep(Duration::from_millis(100)),
            Err(_) => return None,
        }
    }
    let out = reader.join().ok()?;
    out.lines()
        .map(str::trim)
        .find(|l| l.starts_with("http"))
        .map(str::to_owned)
}

/// YouTube's reference loudness (its `loudnessTargetLkfs`).
const LOUDNESS_TARGET_LKFS: f64 = -14.0;

/// How far a song is above YouTube's reference, in dB. `loudnessDb` already says that (6.89 on a
/// loud song), but `perceptualLoudnessDb` is absolute (-7.11 on the same one): read as relative,
/// a loud song that only has the second was raised 7 dB instead of lowered.
fn relative_loudness(audio_config: &Value) -> Option<f64> {
    audio_config["loudnessDb"].as_f64().or_else(|| {
        audio_config["perceptualLoudnessDb"]
            .as_f64()
            .map(|db| db - LOUDNESS_TARGET_LKFS)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_follow_client_param() {
        let h = media_headers(
            "https://rr1---sn.googlevideo.com/videoplayback?expire=1&c=VISIONOS&itag=140",
        );
        assert_eq!(h.len(), 1);
        assert!(h[0].1.contains("ios.youtube/1.02"));
        let h = media_headers("https://x.googlevideo.com/videoplayback?c=WEB_REMIX&itag=140");
        assert_eq!(
            h[1],
            (
                "Origin".to_string(),
                "https://music.youtube.com".to_string()
            )
        );
        let h = media_headers("https://x.googlevideo.com/videoplayback?itag=140");
        assert!(h[0].1.contains("iPhone"));
    }

    #[test]
    fn picks_best_and_smallest_aac() {
        let response = json!({
            "playabilityStatus": { "status": "OK" },
            "playerConfig": { "audioConfig": { "loudnessDb": -3.5 } },
            "streamingData": { "adaptiveFormats": [
                { "mimeType": "video/mp4", "url": "v", "bitrate": 900000 },
                { "mimeType": "audio/webm; codecs=\"opus\"", "url": "o", "bitrate": 160000 },
                { "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "url": "hi", "bitrate": 130000,
                  "contentLength": "3400000", "approxDurationMs": "205000" },
                { "mimeType": "audio/mp4; codecs=\"mp4a.40.5\"", "url": "lo", "bitrate": 50000 }
            ]}
        });
        let best = pick_aac_format(&response, false).unwrap();
        assert_eq!(best.url, "hi");
        assert_eq!(best.content_length, 3_400_000);
        assert_eq!(best.duration, Some(Duration::from_secs(205)));
        assert_eq!(best.loudness_db, Some(-3.5));
        assert_eq!(pick_aac_format(&response, true).unwrap().url, "lo");
    }

    #[test]
    fn absolute_loudness_becomes_relative() {
        let near = |config: Value, want: f64| {
            let got = relative_loudness(&config).unwrap();
            assert!((got - want).abs() < 1e-6, "{got} is not {want}");
        };
        near(
            json!({ "loudnessDb": 6.89, "perceptualLoudnessDb": -7.11 }),
            6.89,
        );
        near(json!({ "perceptualLoudnessDb": -7.11 }), 6.89);
        near(json!({ "perceptualLoudnessDb": -20.0 }), -6.0);
        assert_eq!(relative_loudness(&json!({})), None);
    }

    #[test]
    fn unplayable_reason_is_reported() {
        let response =
            json!({ "playabilityStatus": { "status": "LOGIN_REQUIRED", "reason": "Sign in" } });
        match pick_aac_format(&response, false) {
            Err(Error::Unplayable(reason)) => assert_eq!(reason, "Sign in"),
            other => panic!("unexpected {other:?}"),
        }
    }
}
