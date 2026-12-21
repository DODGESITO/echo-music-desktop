//! Listening history outside the app: Last.fm and ListenBrainz (ports of the phone app's
//! `LastFM.kt` and `ListenBrainzManager.kt`, with the Kotlin desktop app's rules for when a
//! listen counts), and the local statistics for Echo Wrapped (`stats.json`).

use crate::{App, AppWindow, later, show_toast};
use serde_json::{Value, json};
use std::thread;
use std::time::Duration;
use store::{ScrobbleSettings, SongPlayRecord};
use ytmusic::Song;

const LASTFM_API: &str = "https://ws.audioscrobbler.com/2.0/";
const LISTENBRAINZ_API: &str = "https://api.listenbrainz.org/1/submit-listens";
const UNKNOWN_ARTIST: &str = "Artista desconocido";

/// Follows the song being played to know when it counts as listened.
#[derive(Default)]
pub struct Tracker {
    video_id: String,
    /// When the song started (ms since 1970).
    started_at: i64,
    listened: Duration,
    last_position: Duration,
    announced: bool,
    scrobbled: bool,
}

/// A listen counts after half the song or 4 minutes, for songs of at least 30 s (Last.fm rules,
/// as in the Kotlin app).
pub fn threshold(duration: Duration) -> Option<Duration> {
    if duration < Duration::from_secs(30) {
        return None;
    }
    Some((duration / 2).min(Duration::from_secs(180)))
}

struct Track {
    title: String,
    /// Main artist, what Last.fm matches best.
    artist: String,
    /// Every artist, for ListenBrainz.
    all_artists: String,
    album: Option<String>,
    duration_sec: u64,
}

impl Track {
    fn of(song: &Song, duration: Duration) -> Option<Track> {
        let artist = song.artists.first()?.clone();
        if artist.trim().is_empty() || artist == UNKNOWN_ARTIST {
            return None;
        }
        Some(Track {
            title: song.title.clone(),
            artist,
            all_artists: song.artists_text(),
            album: song.album.clone().filter(|a| !a.is_empty()),
            duration_sec: song.duration.unwrap_or(duration).as_secs(),
        })
    }
}

/// Called every 200 ms with the player's state.
pub fn tick(app: &mut App, position: Duration, duration: Duration, playing: bool) {
    let Some(song) = app.queue.current().cloned() else {
        return;
    };
    let tracker = &mut app.scrobble;
    // A new song, or the same one starting over (repeat one).
    let restarted = tracker.video_id == song.video_id
        && position < Duration::from_millis(1500)
        && !duration.is_zero()
        && tracker.last_position + Duration::from_secs(5) > duration;
    if tracker.video_id != song.video_id || restarted {
        *tracker = Tracker {
            video_id: song.video_id.clone(),
            started_at: store::now_millis(),
            last_position: position,
            ..Tracker::default()
        };
    }
    // Only real listening counts: seeking forward does not.
    let step = position.saturating_sub(tracker.last_position);
    if playing && position > tracker.last_position && step <= Duration::from_secs(2) {
        tracker.listened += step;
    }
    tracker.last_position = position;

    let settings = &app.scrobble_settings;
    if !settings.lastfm_on() && !settings.listenbrainz_on() {
        return;
    }
    let Some(track) = Track::of(&song, duration) else {
        return;
    };
    if playing && !tracker.announced {
        tracker.announced = true;
        let (agent, settings) = (app.agent.clone(), settings.clone());
        thread::spawn(move || now_playing(&agent, &settings, &track));
        return;
    }
    let due =
        threshold(Duration::from_secs(track.duration_sec)).is_some_and(|t| tracker.listened >= t);
    if !tracker.scrobbled && due {
        tracker.scrobbled = true;
        let (agent, settings, started) = (app.agent.clone(), settings.clone(), tracker.started_at);
        thread::spawn(move || {
            let accepted = scrobble(&agent, &settings, &track, started);
            log::info!("listen of {:?} saved in {accepted:?}", track.title);
        });
    }
}

/// Counts a finished song for Echo Wrapped (not while the history is paused).
pub fn song_ended(app: &mut App, duration: Duration) {
    if app.prefs.pause_history() {
        return;
    }
    let Some(song) = app.queue.current() else {
        return;
    };
    let seconds = song.duration.unwrap_or(duration).as_secs();
    let record = SongPlayRecord {
        song_id: song.video_id.clone(),
        title: song.title.clone(),
        artist: song.artists_text(),
        thumbnail: song.thumbnail.clone().unwrap_or_default(),
        duration_seconds: seconds,
        timestamp: 0,
    };
    if let Some(stats) = app.stats.as_mut()
        && let Err(e) = stats.record(record, seconds, &date_days_ago(0))
    {
        log::warn!("stats: {e}");
    }
}

// ---- Settings ----

pub fn show_settings(app: &App, ui: &AppWindow) {
    let s = &app.scrobble_settings;
    ui.set_lb_connected(s.listenbrainz_on());
    ui.set_lf_api_key(s.lastfm_api_key.as_str().into());
    ui.set_lf_has_secret(!s.lastfm_secret.is_empty());
    ui.set_lf_user(if s.lastfm_on() {
        s.lastfm_username.as_str().into()
    } else {
        Default::default()
    });
    ui.set_lf_pending(app.lastfm_token.is_some());
}

fn save(app: &mut App, ui: &AppWindow, change: impl FnOnce(&mut ScrobbleSettings)) {
    let mut settings = app.scrobble_settings.clone();
    change(&mut settings);
    match app.prefs.set_scrobble(&settings) {
        Ok(()) => {
            app.scrobble_settings = settings;
            app.prefs_dirty = true;
        }
        Err(e) => show_toast(ui, format!("No se pudo guardar la clave: {e}")),
    }
    show_settings(app, ui);
}

pub fn listenbrainz_save(app: &mut App, ui: &AppWindow, token: String) {
    let token = token.trim().to_string();
    let connected = !token.is_empty();
    save(app, ui, |s| s.listenbrainz_token = token);
    show_toast(
        ui,
        if connected {
            "ListenBrainz conectado."
        } else {
            "ListenBrainz desconectado."
        }
        .into(),
    );
}

/// Saves the Last.fm key and secret (a blank secret keeps the saved one).
pub fn lastfm_save_keys(app: &mut App, ui: &AppWindow, key: String, secret: String) {
    let (key, secret) = (key.trim().to_string(), secret.trim().to_string());
    save(app, ui, |s| {
        if s.lastfm_api_key != key {
            s.lastfm_session_key.clear();
            s.lastfm_username.clear();
        }
        s.lastfm_api_key = key;
        if !secret.is_empty() {
            s.lastfm_secret = secret;
        }
    });
}

/// Step 1: opens last.fm in the browser so the user approves Echo Music.
pub fn lastfm_connect(app: &mut App, ui: &AppWindow) {
    let s = app.scrobble_settings.clone();
    if s.lastfm_api_key.is_empty() || s.lastfm_secret.is_empty() {
        show_toast(ui, "Primero guarda tu API key y secret de Last.fm.".into());
        return;
    }
    let agent = app.agent.clone();
    thread::spawn(move || {
        let result = lastfm_call(&agent, &s, "auth.getToken", &[], false).and_then(|v| {
            v["token"]
                .as_str()
                .map(String::from)
                .ok_or_else(|| "sin token".into())
        });
        later(move |app, ui| match result {
            Ok(token) => {
                let url = format!(
                    "https://www.last.fm/api/auth/?api_key={}&token={token}",
                    app.scrobble_settings.lastfm_api_key
                );
                app.lastfm_token = Some(token);
                crate::desktop::native::open_url(&url);
                show_toast(
                    ui,
                    "Autoriza Echo Music en Last.fm y luego pulsa «Ya lo autoricé».".into(),
                );
                show_settings(app, ui);
            }
            Err(e) => show_toast(ui, format!("Last.fm rechazó la API key o el secret: {e}")),
        });
    });
}

/// Step 2: after approving in the browser, gets the session.
pub fn lastfm_finish(app: &mut App, _: &AppWindow) {
    let Some(token) = app.lastfm_token.clone() else {
        return;
    };
    let (agent, s) = (app.agent.clone(), app.scrobble_settings.clone());
    thread::spawn(move || {
        let result = lastfm_call(&agent, &s, "auth.getSession", &[("token", &token)], false);
        later(move |app, ui| {
            let session = result.ok().and_then(|v| {
                let name = v["session"]["name"].as_str()?.to_string();
                let key = v["session"]["key"].as_str()?.to_string();
                Some((name, key))
            });
            match session {
                Some((name, key)) => {
                    app.lastfm_token = None;
                    show_toast(ui, format!("Last.fm conectado como {name}."));
                    save(app, ui, |s| {
                        s.lastfm_session_key = key;
                        s.lastfm_username = name;
                    });
                }
                None => show_toast(
                    ui,
                    "Todavía no aparece la autorización en Last.fm. Apruébala y vuelve a intentarlo."
                        .into(),
                ),
            }
        });
    });
}

pub fn lastfm_disconnect(app: &mut App, ui: &AppWindow) {
    app.lastfm_token = None;
    save(app, ui, |s| {
        s.lastfm_session_key.clear();
        s.lastfm_username.clear();
    });
    show_toast(ui, "Last.fm desconectado.".into());
}

// ---- Echo Wrapped ----

pub fn show_wrapped(app: &mut App, ui: &AppWindow) {
    let summary = app
        .stats
        .as_ref()
        .map(|s| s.summary(date_days_ago))
        .unwrap_or_default();
    let hours = summary.total_minutes as f32 / 60.0;
    ui.set_wr_minutes(summary.total_minutes.to_string().into());
    ui.set_wr_hours(format!("{hours:.1} h").into());
    ui.set_wr_plays(summary.total_plays.to_string().into());
    ui.set_wr_songs(summary.unique_songs.to_string().into());
    ui.set_wr_artists(summary.unique_artists.to_string().into());
    ui.set_wr_streak(format!("{} d", summary.streak_days).into());
    let artists: Vec<crate::WrappedArtist> = summary
        .top_artists
        .iter()
        .map(|(name, minutes, share)| crate::WrappedArtist {
            name: name.as_str().into(),
            minutes: format!("{minutes} min").into(),
            share: *share,
        })
        .collect();
    ui.set_wr_top_artists(slint::ModelRc::new(slint::VecModel::from(artists)));
    let songs: Vec<crate::SongRow> = summary
        .top_songs
        .iter()
        .map(|(song, count)| crate::SongRow {
            video_id: song.song_id.as_str().into(),
            title: song.title.as_str().into(),
            subtitle: song.artist.as_str().into(),
            // Shown as the "N reps" badge, like the Kotlin app.
            duration: format!("{count} reps").into(),
            art_url: if song.thumbnail.is_empty() {
                Default::default()
            } else {
                crate::art::url(&song.thumbnail, crate::art::ROW_PX).into()
            },
            explicit: false,
            unavailable: false,
            has_artist: false,
        })
        .collect();
    ui.set_wr_top_songs(slint::ModelRc::new(slint::VecModel::from(songs)));
    // So "play-list(\"wrapped\", i)" can play them.
    let playable: Vec<Song> = summary
        .top_songs
        .iter()
        .map(|(song, _)| Song {
            video_id: song.song_id.clone(),
            title: song.title.clone(),
            artists: song.artist.split(", ").map(String::from).collect(),
            thumbnail: Some(song.thumbnail.clone()).filter(|t| !t.is_empty()),
            duration: Some(Duration::from_secs(song.duration_seconds)).filter(|d| !d.is_zero()),
            ..Song::default()
        })
        .collect();
    app.lists.insert("wrapped".into(), playable);
    ui.set_wrapped_open(true);
}

pub fn reset_stats(app: &mut App, ui: &AppWindow) {
    if let Some(stats) = app.stats.as_mut()
        && let Err(e) = stats.reset()
    {
        show_toast(ui, format!("No se pudieron borrar: {e}"));
        return;
    }
    show_toast(ui, "Estadísticas borradas.".into());
    show_wrapped(app, ui);
}

// ---- Services ----

/// Hex MD5 of the sorted parameters and the secret, as Last.fm asks.
fn signature(params: &[(&str, &str)], secret: &str) -> String {
    let mut sorted = params.to_vec();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let mut text: String = sorted.iter().map(|(k, v)| format!("{k}{v}")).collect();
    text.push_str(secret);
    format!("{:x}", md5::compute(text.as_bytes()))
}

fn lastfm_call(
    agent: &ureq::Agent,
    s: &ScrobbleSettings,
    method: &str,
    extra: &[(&str, &str)],
    with_session: bool,
) -> Result<Value, String> {
    let mut params = vec![("method", method), ("api_key", s.lastfm_api_key.as_str())];
    if with_session {
        params.push(("sk", s.lastfm_session_key.as_str()));
    }
    params.extend_from_slice(extra);
    let sig = signature(&params, &s.lastfm_secret);
    params.push(("api_sig", &sig));
    params.push(("format", "json"));
    let mut response = agent
        .post(LASTFM_API)
        .config()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .send_form(params)
        .map_err(|e| e.to_string())?;
    let value: Value = serde_json::from_str(
        &response
            .body_mut()
            .read_to_string()
            .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    if let Some(message) = value.get("error").and(value["message"].as_str()) {
        return Err(message.to_string());
    }
    Ok(value)
}

fn lastfm_track<'a>(track: &'a Track, duration: &'a str) -> Vec<(&'a str, &'a str)> {
    let mut extra = vec![
        ("artist", track.artist.as_str()),
        ("track", track.title.as_str()),
    ];
    if let Some(album) = &track.album {
        extra.push(("album", album.as_str()));
    }
    if track.duration_sec > 0 {
        extra.push(("duration", duration));
    }
    extra
}

fn listenbrainz(agent: &ureq::Agent, token: &str, body: &Value) -> Result<(), String> {
    let response = agent
        .post(LISTENBRAINZ_API)
        .config()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .header("Authorization", &format!("Token {token}"))
        .content_type("application/json")
        .send(body.to_string())
        .map_err(|e| e.to_string())?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(format!("HTTP {}", response.status()))
    }
}

fn listen_metadata(track: &Track, extra: Value) -> Value {
    let mut info = json!({
        "duration_ms": track.duration_sec * 1000,
        "submission_client": "Echo Music",
        "submission_client_version": env!("CARGO_PKG_VERSION"),
    });
    if let (Some(info), Some(extra)) = (info.as_object_mut(), extra.as_object()) {
        info.extend(extra.clone());
    }
    let mut metadata = json!({
        "artist_name": track.all_artists,
        "track_name": track.title,
        "additional_info": info,
    });
    if let Some(album) = &track.album {
        metadata["release_name"] = json!(album);
    }
    metadata
}

fn now_playing(agent: &ureq::Agent, s: &ScrobbleSettings, track: &Track) {
    if s.lastfm_on() {
        let duration = track.duration_sec.to_string();
        let extra = lastfm_track(track, &duration);
        if let Err(e) = lastfm_call(agent, s, "track.updateNowPlaying", &extra, true) {
            log::warn!("last.fm now playing: {e}");
        }
    }
    if s.listenbrainz_on() {
        let body = json!({
            "listen_type": "playing_now",
            "payload": [{ "track_metadata": listen_metadata(track, json!({ "position_ms": 0 })) }],
        });
        if let Err(e) = listenbrainz(agent, &s.listenbrainz_token, &body) {
            log::warn!("listenbrainz now playing: {e}");
        }
    }
}

/// Saves a listen. Returns the services that took it.
fn scrobble(
    agent: &ureq::Agent,
    s: &ScrobbleSettings,
    track: &Track,
    started_at: i64,
) -> Vec<&'static str> {
    let mut accepted = Vec::new();
    if s.lastfm_on() {
        let duration = track.duration_sec.to_string();
        let timestamp = (started_at / 1000).to_string();
        let mut extra = lastfm_track(track, &duration);
        extra.push(("timestamp", &timestamp));
        match lastfm_call(agent, s, "track.scrobble", &extra, true) {
            Ok(_) => accepted.push("Last.fm"),
            Err(e) => log::warn!("last.fm scrobble: {e}"),
        }
    }
    if s.listenbrainz_on() {
        let now = store::now_millis();
        let body = json!({
            "listen_type": "single",
            "payload": [{
                "listened_at": started_at / 1000,
                "track_metadata": listen_metadata(track, json!({ "start_ms": started_at, "end_ms": now })),
            }],
        });
        match listenbrainz(agent, &s.listenbrainz_token, &body) {
            Ok(()) => accepted.push("ListenBrainz"),
            Err(e) => log::warn!("listenbrainz: {e}"),
        }
    }
    accepted
}

// ---- Dates ----

/// Local date `days` days ago, as "YYYY-MM-DD" (the keys of `stats.json`).
pub fn date_days_ago(days: u32) -> String {
    let (y, m, d) = today();
    let (y, m, d) = civil_from_days(days_from_civil(y, m, d) - days as i64);
    format!("{y:04}-{m:02}-{d:02}")
}

/// "d/M HH:mm" in local time for a moment in milliseconds since 1970 (Kotlin's update failure).
pub fn local_day_time(ms: i64) -> String {
    let minutes = ms.div_euclid(60_000) + local_offset_minutes();
    let (_, m, d) = civil_from_days(minutes.div_euclid(1440));
    let of_day = minutes.rem_euclid(1440);
    format!("{d}/{m} {:02}:{:02}", of_day / 60, of_day % 60)
}

/// Local time as "HH:MM", for logs shown to the user.
#[cfg(windows)]
pub fn local_time_hm() -> String {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    // SAFETY: GetLocalTime only writes the struct it is given.
    let t = unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    format!("{:02}:{:02}", t.wHour, t.wMinute)
}

/// Minutes to add to UTC to get this PC's local time.
#[cfg(windows)]
pub fn local_offset_minutes() -> i64 {
    use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
    // SAFETY: both calls only write the struct they are given.
    let (local, utc) = unsafe {
        let mut l = std::mem::zeroed();
        let mut u = std::mem::zeroed();
        GetLocalTime(&mut l);
        GetSystemTime(&mut u);
        (l, u)
    };
    let minutes = |t: &windows_sys::Win32::Foundation::SYSTEMTIME| {
        days_from_civil(i64::from(t.wYear), u32::from(t.wMonth), u32::from(t.wDay)) * 1440
            + i64::from(t.wHour) * 60
            + i64::from(t.wMinute)
    };
    let diff = minutes(&local) - minutes(&utc);
    // Round to a quarter hour (the two clocks were read a moment apart).
    (diff as f64 / 15.0).round() as i64 * 15
}

#[cfg(not(windows))]
pub fn local_offset_minutes() -> i64 {
    0
}

#[cfg(not(windows))]
pub fn local_time_hm() -> String {
    let minutes = store::now_millis().div_euclid(60_000);
    format!("{:02}:{:02}", (minutes / 60) % 24, minutes % 60)
}

#[cfg(windows)]
fn today() -> (i64, u32, u32) {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    // SAFETY: GetLocalTime only writes the struct it is given.
    let t = unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    (t.wYear as i64, t.wMonth as u32, t.wDay as u32)
}

#[cfg(not(windows))]
fn today() -> (i64, u32, u32) {
    let days = store::now_millis().div_euclid(86_400_000);
    civil_from_days(days)
}

/// Days since 1970-01-01 (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listens_count_like_lastfm() {
        assert_eq!(threshold(Duration::from_secs(20)), None);
        assert_eq!(
            threshold(Duration::from_secs(200)),
            Some(Duration::from_secs(100))
        );
        assert_eq!(
            threshold(Duration::from_secs(600)),
            Some(Duration::from_secs(180))
        );
    }

    #[test]
    fn lastfm_signature_sorts_and_appends_the_secret() {
        let sig = signature(&[("method", "auth.getToken"), ("api_key", "k")], "s");
        assert_eq!(
            sig,
            format!("{:x}", md5::compute(b"api_keykmethodauth.getTokens"))
        );
    }

    #[test]
    fn dates_go_back_across_months_and_leap_years() {
        assert_eq!(
            civil_from_days(days_from_civil(2024, 3, 1) - 1),
            (2024, 2, 29)
        );
        assert_eq!(
            civil_from_days(days_from_civil(2027, 1, 1) - 1),
            (2026, 12, 31)
        );
        assert_eq!(days_from_civil(1970, 1, 1), 0);
    }
}
