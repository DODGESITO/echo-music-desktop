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

/// How good the sound should be, and how much data it uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioQuality {
    /// Opus, ~50 kbps.
    Low,
    /// Opus, ~70 kbps.
    Medium,
    /// AAC, ~128 kbps.
    #[default]
    High,
    /// Opus, ~160 kbps: the best YouTube gives without Premium.
    Max,
}

/// A verified, playable audio stream (AAC in MP4, or Opus in WebM).
#[derive(Clone, Debug)]
pub struct AudioStream {
    pub url: String,
    /// Headers the stream host expects (User-Agent, and Origin/Referer for web clients).
    pub headers: Vec<(String, String)>,
    pub content_length: u64,
    pub bitrate: u64,
    /// "AAC" or "Opus".
    pub codec: &'static str,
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
        quality: AudioQuality,
        mut on_retry: impl FnMut(usize, Duration),
    ) -> Result<AudioStream, Error> {
        let mut attempt = 0;
        loop {
            match self.resolve_once(video_id, quality) {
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

    fn resolve_once(&self, video_id: &str, quality: AudioQuality) -> Result<AudioStream, Error> {
        let mut first_error = None;
        for (client, source) in [(&VISIONOS, "visionos"), (&ANDROID_VR, "android_vr")] {
            match self.player_stream(client, source, video_id, quality) {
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
        match self.yt_dlp_stream(video_id, quality) {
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
        quality: AudioQuality,
    ) -> Result<AudioStream, Error> {
        let body = json!({ "videoId": video_id, "contentCheckOk": true, "racyCheckOk": true });
        let response = self.post("player", client, body)?;
        let mut last = Error::Unplayable("no audio format".into());
        for mut stream in pick_audio_formats(&response, quality)? {
            stream.source = source;
            stream.headers = media_headers(&stream.url);
            match self.probe(&stream.url, &stream.headers) {
                Ok(size) => {
                    if stream.content_length == 0 {
                        stream.content_length = size;
                    }
                    return Ok(stream);
                }
                Err(error) => {
                    log::info!("{video_id}: {} stream failed: {error}", stream.codec);
                    last = error;
                }
            }
        }
        Err(last)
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
        quality: AudioQuality,
    ) -> Result<Option<AudioStream>, Error> {
        let format = match quality {
            AudioQuality::Low => "wa[acodec=opus]/ba[ext=m4a]",
            AudioQuality::Medium => "ba[acodec=opus][abr<=100]/ba[ext=m4a]/wa[ext=m4a]",
            AudioQuality::High => "ba[ext=m4a]/wa[ext=m4a]",
            AudioQuality::Max => "ba[acodec=opus]/ba[ext=m4a]/wa[ext=m4a]",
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
            codec: if url.contains("mime=audio%2Fwebm") {
                "Opus"
            } else {
                "AAC"
            },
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

/// Picks the audio formats to try from a player response, the wanted one first. High only
/// gives AAC (downloads are saved as .m4a); the Opus ones fall back to it.
pub(crate) fn pick_audio_formats(
    response: &Value,
    quality: AudioQuality,
) -> Result<Vec<AudioStream>, Error> {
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
    let of_type = |mime: &'static str, codec: &'static str| {
        formats.iter().filter(move |f| {
            f["mimeType"]
                .as_str()
                .is_some_and(|m| m.starts_with(mime) && m.contains(codec))
                && f["url"].is_string()
        })
    };
    // Plain AAC only: the ~48 kbps one is HE-AAC, which the player cannot read.
    let aac = || of_type("audio/mp4", "mp4a.40.2");
    let opus = || of_type("audio/webm", "opus");
    let bitrate = |f: &&Value| f["bitrate"].as_u64().unwrap_or(0);
    let chosen: Vec<(&Value, &'static str)> = match quality {
        AudioQuality::Low => [
            (opus().min_by_key(bitrate), "Opus"),
            (aac().max_by_key(bitrate), "AAC"),
        ],
        AudioQuality::Medium => [
            (
                opus().min_by_key(|f| bitrate(f).abs_diff(MEDIUM_BITRATE)),
                "Opus",
            ),
            (aac().max_by_key(bitrate), "AAC"),
        ],
        AudioQuality::High => [(aac().max_by_key(bitrate), "AAC"), (None, "")],
        AudioQuality::Max => [
            (opus().max_by_key(bitrate), "Opus"),
            (aac().max_by_key(bitrate), "AAC"),
        ],
    }
    .into_iter()
    .filter_map(|(format, codec)| Some((format?, codec)))
    .collect();
    if chosen.is_empty() {
        return Err(Error::Unplayable("no AAC audio format".into()));
    }
    let number = |v: &Value| {
        v.as_str()
            .and_then(|s| s.parse::<u64>().ok())
            .or_else(|| v.as_u64())
    };
    let audio_config = &response["playerConfig"]["audioConfig"];
    Ok(chosen
        .into_iter()
        .map(|(format, codec)| AudioStream {
            url: format["url"].as_str().unwrap_or_default().to_string(),
            headers: Vec::new(),
            content_length: number(&format["contentLength"]).unwrap_or(0),
            bitrate: format["bitrate"].as_u64().unwrap_or(0),
            codec,
            duration: number(&format["approxDurationMs"])
                .map(Duration::from_millis)
                .or_else(|| {
                    number(&response["videoDetails"]["lengthSeconds"]).map(Duration::from_secs)
                }),
            loudness_db: relative_loudness(audio_config),
            source: "visionos",
        })
        .collect())
}

/// The Opus format nearest to this is the "Media" quality.
const MEDIUM_BITRATE: u64 = 75_000;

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
    fn picks_the_format_of_each_quality() {
        let response = json!({
            "playabilityStatus": { "status": "OK" },
            "playerConfig": { "audioConfig": { "loudnessDb": -3.5 } },
            "streamingData": { "adaptiveFormats": [
                { "mimeType": "video/mp4", "url": "v", "bitrate": 900000 },
                { "mimeType": "audio/webm; codecs=\"opus\"", "url": "o", "bitrate": 160000 },
                { "mimeType": "audio/webm; codecs=\"opus\"", "url": "om", "bitrate": 74000 },
                { "mimeType": "audio/webm; codecs=\"opus\"", "url": "ol", "bitrate": 56000 },
                { "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "url": "hi", "bitrate": 130000,
                  "contentLength": "3400000", "approxDurationMs": "205000" },
                { "mimeType": "audio/mp4; codecs=\"mp4a.40.5\"", "url": "lo", "bitrate": 50000 }
            ]}
        });
        let urls = |quality| -> Vec<String> {
            let formats = pick_audio_formats(&response, quality).unwrap();
            formats.into_iter().map(|f| f.url).collect()
        };
        assert_eq!(urls(AudioQuality::Low), ["ol", "hi"]);
        assert_eq!(urls(AudioQuality::Medium), ["om", "hi"]);
        assert_eq!(urls(AudioQuality::High), ["hi"]);
        assert_eq!(urls(AudioQuality::Max), ["o", "hi"]);
        let best = &pick_audio_formats(&response, AudioQuality::High).unwrap()[0];
        assert_eq!(best.url, "hi");
        assert_eq!(best.content_length, 3_400_000);
        assert_eq!(best.duration, Some(Duration::from_secs(205)));
        assert_eq!(best.loudness_db, Some(-3.5));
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
        match pick_audio_formats(&response, AudioQuality::High) {
            Err(Error::Unplayable(reason)) => assert_eq!(reason, "Sign in"),
            other => panic!("unexpected {other:?}"),
        }
    }
}
