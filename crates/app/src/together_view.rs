//! "Escuchar juntos" in the app (Kotlin `DesktopListenTogetherManager` and its modal): the host's
//! song, play/pause and position are sent to the room; guests follow what arrives.

use crate::{
    App, AppWindow, TogetherChat, TogetherPerson, later, show_queue, show_toast, start_current,
};
use audio::{PlaybackState, Status};
use serde_json::{Value, json};
use slint::{ModelRc, SharedString, VecModel};
use std::time::{Duration, Instant};
use together::{SERVERS, Session, Start};
use ytmusic::Song;

/// After applying something from the room, local changes are not sent back for this long.
const QUIET: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub struct State {
    session: Option<Session>,
    /// Events of older sessions are ignored.
    generation: u64,
    connecting: bool,
    code: String,
    my_id: String,
    host_id: String,
    allow_control: bool,
    people: Vec<(String, String, bool)>,
    requests: Vec<(String, String)>,
    chat: Vec<(String, String, bool)>,
    status: String,
    /// The server answered that it has no chat.
    no_chat: bool,
    /// A jump that arrived while the song was loading: (position, when, playing).
    pending: Option<(Duration, Instant, bool)>,
    // What the room last heard from us, to notice local changes.
    last_track: String,
    last_playing: bool,
    last_position: Duration,
    last_check: Option<Instant>,
    quiet_until: Option<Instant>,
}

impl State {
    fn in_room(&self) -> bool {
        !self.code.is_empty()
    }

    fn host(&self) -> bool {
        self.in_room() && self.my_id == self.host_id
    }
}

fn default_name() -> String {
    std::env::var("USERNAME")
        .ok()
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "Echo Music".into())
}

pub fn open(app: &mut App, ui: &AppWindow) {
    let (name, server, auto) = app.prefs.together();
    if !app.together.in_room() && !app.together.connecting {
        ui.set_lt_username(
            if name.is_empty() {
                default_name()
            } else {
                name
            }
            .into(),
        );
        ui.set_lt_server(
            SERVERS
                .iter()
                .position(|(_, url)| *url == server)
                .unwrap_or(0) as i32,
        );
        ui.set_lt_auto_approve(auto);
    }
    ui.set_lt_servers(ModelRc::new(VecModel::from(
        SERVERS
            .iter()
            .map(|(name, _)| SharedString::from(*name))
            .collect::<Vec<_>>(),
    )));
    ui.set_lt_open(true);
    show(app, ui);
}

fn show(app: &mut App, ui: &AppWindow) {
    let t = &app.together;
    ui.set_lt_state(if t.in_room() {
        2
    } else if t.connecting {
        1
    } else {
        0
    });
    ui.set_lt_code(t.code.as_str().into());
    ui.set_lt_label(label(app).into());
    let t = &app.together;
    ui.set_lt_host(t.host());
    ui.set_lt_guests_control(t.allow_control);
    ui.set_lt_status(t.status.as_str().into());
    ui.set_lt_chat_enabled(!t.no_chat);
    let people: Vec<TogetherPerson> = t
        .people
        .iter()
        .map(|(id, name, connected)| TogetherPerson {
            id: id.as_str().into(),
            name: if *id == t.my_id {
                format!("{name} (tú)")
            } else {
                name.clone()
            }
            .into(),
            note: if !connected {
                "Desconectado"
            } else if *id == t.host_id {
                "Anfitrión • Controla"
            } else {
                "Oyente"
            }
            .into(),
            is_host: *id == t.host_id,
            me: *id == t.my_id,
        })
        .collect();
    ui.set_lt_people(ModelRc::new(VecModel::from(people)));
    let requests: Vec<TogetherPerson> = t
        .requests
        .iter()
        .map(|(id, name)| TogetherPerson {
            id: id.as_str().into(),
            name: name.as_str().into(),
            note: SharedString::new(),
            is_host: false,
            me: false,
        })
        .collect();
    ui.set_lt_requests(ModelRc::new(VecModel::from(requests)));
    let chat: Vec<TogetherChat> = t
        .chat
        .iter()
        .map(|(name, text, mine)| TogetherChat {
            name: name.as_str().into(),
            text: text.as_str().into(),
            mine: *mine,
        })
        .collect();
    ui.set_lt_chat(ModelRc::new(VecModel::from(chat)));
}

fn save_prefs(app: &mut App, ui: &AppWindow) {
    let server = SERVERS
        .get(ui.get_lt_server().max(0) as usize)
        .map_or(SERVERS[0].1, |s| s.1);
    app.prefs.set_together(
        ui.get_lt_username().trim(),
        server,
        ui.get_lt_auto_approve(),
    );
    if let Err(e) = app.prefs.save() {
        log::warn!("preferences: {e}");
    }
}

fn connect(app: &mut App, ui: &AppWindow, start: Start) {
    save_prefs(app, ui);
    let url = SERVERS
        .get(ui.get_lt_server().max(0) as usize)
        .map_or(SERVERS[0].1, |s| s.1);
    app.together.generation += 1;
    let generation = app.together.generation;
    app.together.connecting = true;
    app.together.status.clear();
    app.together.session = Some(Session::start(url, start, move |(kind, payload)| {
        later(move |app, ui| {
            if app.together.generation == generation {
                handle(app, ui, &kind, &payload);
                show(app, ui);
            }
        });
    }));
    show(app, ui);
}

fn username(ui: &AppWindow) -> String {
    let name = ui.get_lt_username().trim().to_string();
    if name.is_empty() {
        default_name()
    } else {
        name
    }
}

pub fn create(app: &mut App, ui: &AppWindow) {
    let username = username(ui);
    connect(app, ui, Start::Create { username });
}

pub fn join(app: &mut App, ui: &AppWindow, code: &str) {
    let code = code.trim().to_uppercase();
    if code.len() < 4 {
        app.together.status = "Escribe el código de la sala.".into();
        show(app, ui);
        return;
    }
    let username = username(ui);
    connect(app, ui, Start::Join { code, username });
}

pub fn leave(app: &mut App, ui: &AppWindow) {
    if let Some(session) = app.together.session.take() {
        session.leave();
    }
    let generation = app.together.generation + 1;
    app.together = State {
        generation,
        ..State::default()
    };
    show(app, ui);
}

pub fn resync(app: &mut App, _ui: &AppWindow) {
    if let Some(s) = &app.together.session {
        s.send("request_sync", None);
    }
}

pub fn answer(app: &mut App, ui: &AppWindow, user_id: &str, accept: bool) {
    if let Some(s) = &app.together.session {
        if accept {
            s.send("approve_join", Some(json!({ "user_id": user_id })));
        } else {
            s.send(
                "reject_join",
                Some(json!({ "user_id": user_id, "reason": "El anfitrión rechazó la solicitud" })),
            );
        }
    }
    app.together.requests.retain(|(id, _)| id != user_id);
    show(app, ui);
}

/// Kotlin's "Hacer Anfitrión (Ceder control)".
pub fn make_host(app: &mut App, _ui: &AppWindow, user_id: &str) {
    if let Some(s) = &app.together.session {
        s.send("transfer_host", Some(json!({ "new_host_id": user_id })));
    }
}

/// Kotlin's "Expulsar".
pub fn kick(app: &mut App, _ui: &AppWindow, user_id: &str) {
    if let Some(s) = &app.together.session {
        s.send(
            "kick_user",
            Some(json!({ "user_id": user_id, "reason": "El anfitrión te expulsó de la sala" })),
        );
    }
}

pub fn send_chat(app: &mut App, _ui: &AppWindow, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    if let Some(s) = &app.together.session {
        s.send("chat", Some(json!({ "message": text })));
    }
}

pub fn settings_changed(app: &mut App, ui: &AppWindow) {
    save_prefs(app, ui);
    let allow = ui.get_lt_guests_control();
    if app.together.host() && allow != app.together.allow_control {
        app.together.allow_control = allow;
        if let Some(s) = &app.together.session {
            s.send(
                "update_room_settings",
                Some(json!({ "allow_participant_control": allow })),
            );
        }
    }
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn handle(app: &mut App, ui: &AppWindow, kind: &str, p: &Value) {
    let t = &mut app.together;
    match kind {
        "connection" => match p["state"].as_str() {
            Some("connected") => t.status.clear(),
            Some("reconnecting") => t.status = "Reconectando…".into(),
            _ => {
                let was = t.in_room() || t.connecting;
                let error = p["error"].as_str().map(str::to_string);
                let generation = t.generation;
                *t = State {
                    generation,
                    ..State::default()
                };
                if was {
                    t.status = match error {
                        Some(e) => format!("No se pudo conectar con el servidor: {e}"),
                        None => "Se cerró la conexión con la sala.".into(),
                    };
                }
            }
        },
        "room_created" => {
            t.connecting = false;
            t.code = text(&p["room_code"]);
            t.my_id = text(&p["user_id"]);
            t.host_id = t.my_id.clone();
            t.people = vec![(t.my_id.clone(), username(ui), true)];
            t.last_track.clear();
            // tick() sends the current song right away.
        }
        "join_request" => {
            let (id, name) = (text(&p["user_id"]), text(&p["username"]));
            if !t.host() {
                return;
            }
            if ui.get_lt_auto_approve() {
                if let Some(s) = &t.session {
                    s.send("approve_join", Some(json!({ "user_id": id })));
                }
            } else {
                t.requests.retain(|(i, _)| *i != id);
                t.requests.push((id, name.clone()));
                show_toast(ui, format!("{name} quiere unirse a tu sala"));
            }
        }
        "join_approved" => {
            t.connecting = false;
            t.code = text(&p["room_code"]);
            t.my_id = text(&p["user_id"]);
            apply_room(app, ui, &p["state"]);
        }
        "reconnected" => {
            t.my_id = text(&p["user_id"]);
            t.code = text(&p["room_code"]);
            let host = p["is_host"].as_bool() == Some(true);
            apply_room(app, ui, &p["state"]);
            if host {
                app.together.host_id = app.together.my_id.clone();
            }
        }
        "join_rejected" | "kicked" => {
            let reason = p["reason"].as_str().filter(|r| !r.is_empty()).map_or_else(
                || {
                    if kind == "kicked" {
                        "Te sacaron de la sala.".to_string()
                    } else {
                        "El anfitrión rechazó tu solicitud.".to_string()
                    }
                },
                str::to_string,
            );
            leave(app, ui);
            app.together.status = reason;
        }
        "user_joined" => {
            let (id, name) = (text(&p["user_id"]), text(&p["username"]));
            t.requests.retain(|(i, _)| *i != id);
            t.people.retain(|(i, _, _)| *i != id);
            t.people.push((id, name.clone(), true));
            show_toast(ui, format!("{name} se unió a la sala"));
            if t.host() {
                // Send the song again so the new guest starts where we are.
                t.last_track.clear();
            }
        }
        "user_left" => {
            let id = text(&p["user_id"]);
            t.people.retain(|(i, _, _)| *i != id);
        }
        "user_disconnected" | "user_reconnected" => {
            let id = text(&p["user_id"]);
            for person in t.people.iter_mut().filter(|(i, _, _)| *i == id) {
                person.2 = kind == "user_reconnected";
            }
        }
        "host_changed" => {
            t.host_id = text(&p["new_host_id"]);
            show_toast(
                ui,
                format!("Ahora el anfitrión es {}", text(&p["new_host_name"])),
            );
        }
        "room_settings_changed" => {
            t.allow_control = p["allow_participant_control"].as_bool() == Some(true);
        }
        "chat" => {
            let mine = text(&p["user_id"]) == t.my_id;
            t.chat
                .push((text(&p["username"]), text(&p["message"]), mine));
            let extra = t.chat.len().saturating_sub(200);
            t.chat.drain(..extra);
        }
        "error" if p["message"].as_str().is_some_and(|m| m.ends_with(": chat")) => {
            t.no_chat = true;
        }
        "error" => t.status = text(&p["message"]),
        "sync_playback" => {
            // The host gets its own actions back; only follow others' when they may control.
            if !t.host() || t.allow_control {
                apply_action(app, ui, p);
            }
        }
        "sync_state" if !t.host() => {
            apply_track(
                app,
                ui,
                &p["current_track"],
                p["position"].as_i64().unwrap_or(0),
                p["is_playing"].as_bool() == Some(true),
            );
        }
        _ => {}
    }
}

fn apply_room(app: &mut App, ui: &AppWindow, state: &Value) {
    let t = &mut app.together;
    t.host_id = text(&state["host_id"]);
    t.allow_control = state["allow_participant_control"].as_bool() == Some(true);
    t.people = state["users"]
        .as_array()
        .map(|users| {
            users
                .iter()
                .map(|u| {
                    (
                        text(&u["user_id"]),
                        text(&u["username"]),
                        u["is_connected"].as_bool() != Some(false),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    if !t.host() {
        apply_track(
            app,
            ui,
            &state["current_track"],
            state["position"].as_i64().unwrap_or(0),
            state["is_playing"].as_bool() == Some(true),
        );
    }
}

fn track_to_song(track: &Value) -> Option<Song> {
    let id = track["id"].as_str().filter(|s| !s.is_empty())?;
    let secs = track["duration"].as_u64().unwrap_or(0);
    Some(Song {
        video_id: id.to_string(),
        title: text(&track["title"]),
        artists: vec![text(&track["artist"])],
        album: track["album"]
            .as_str()
            .filter(|a| !a.is_empty())
            .map(str::to_string),
        duration: (secs > 0).then(|| Duration::from_secs(secs)),
        thumbnail: track["thumbnail"]
            .as_str()
            .filter(|a| !a.is_empty())
            .map(str::to_string),
        ..Default::default()
    })
}

fn song_to_track(song: &Song) -> Value {
    json!({
        "id": song.video_id,
        "title": song.title,
        "artist": if song.artists.is_empty() { "Artista desconocido".to_string() } else { song.artists.join(", ") },
        "album": song.album.clone().unwrap_or_default(),
        "duration": song.duration.map_or(0, |d| d.as_secs()),
        "thumbnail": song.thumbnail.clone().unwrap_or_default(),
    })
}

fn quiet(app: &mut App) {
    app.together.quiet_until = Some(Instant::now() + QUIET);
}

/// Plays the room's song from `position_ms` (or just fixes play/pause if it is already on).
fn apply_track(app: &mut App, ui: &AppWindow, track: &Value, position_ms: i64, playing: bool) {
    let Some(song) = track_to_song(track) else {
        return;
    };
    quiet(app);
    let position = Duration::from_millis(position_ms.max(0) as u64);
    let current = app.queue.current().map(|s| s.video_id.clone());
    let status = app.engine.status();
    // A restored or finished song is not loaded: start it like a new one.
    let loaded =
        app.resume.is_none() && !matches!(status.state, PlaybackState::Idle | PlaybackState::Ended);
    if current.as_deref() != Some(song.video_id.as_str()) || !loaded {
        if current.as_deref() != Some(song.video_id.as_str()) {
            app.queue.set(vec![song], 0, false);
            app.autoplay = false;
            app.radio_loading = None;
            show_queue(app, ui);
        }
        app.resume = None;
        start_current(app, ui, (!position.is_zero()).then_some(position));
        if !playing {
            app.engine.pause();
        }
        return;
    }
    if status.position.abs_diff(position) > Duration::from_secs(2) {
        app.engine.seek(position);
    }
    set_playing(app, &status, playing);
}

fn set_playing(app: &mut App, status: &Status, playing: bool) {
    let now = status.state == PlaybackState::Playing;
    if playing && !now {
        app.engine.play();
    } else if !playing && now {
        app.engine.pause();
    }
}

fn apply_action(app: &mut App, ui: &AppWindow, p: &Value) {
    let position = Duration::from_millis(p["position"].as_i64().unwrap_or(0).max(0) as u64);
    let status = app.engine.status();
    let action = p["action"].as_str().unwrap_or("");
    if status.state == PlaybackState::Loading && matches!(action, "play" | "pause" | "seek") {
        // A seek now would be lost: apply it once the song is ready.
        let playing = match action {
            "play" => true,
            "pause" => false,
            _ => app.together.pending.is_none_or(|p| p.2),
        };
        app.together.pending = Some((position, Instant::now(), playing));
        quiet(app);
        return;
    }
    match action {
        "change_track" => {
            let playing = status.state == PlaybackState::Playing;
            apply_track(
                app,
                ui,
                &p["track_info"],
                position.as_millis() as i64,
                playing,
            );
        }
        "play" => {
            quiet(app);
            if status.position.abs_diff(position) > Duration::from_millis(2500) {
                app.engine.seek(position);
            }
            set_playing(app, &status, true);
        }
        "pause" => {
            quiet(app);
            set_playing(app, &status, false);
            if status.position.abs_diff(position) > Duration::from_secs(2) {
                app.engine.seek(position);
            }
        }
        "seek" => {
            quiet(app);
            if status.position.abs_diff(position) > Duration::from_millis(1500) {
                app.engine.seek(position);
            }
        }
        _ => {}
    }
}

fn send(app: &App, action: &str, extra: Value) {
    let Some(session) = &app.together.session else {
        return;
    };
    let mut payload = json!({ "action": action, "server_time": store::now_millis() });
    if let (Some(map), Some(more)) = (payload.as_object_mut(), extra.as_object()) {
        map.extend(more.clone());
    }
    session.send("playback_action", Some(payload));
}

/// Every status poll: sends the host's song, play/pause and jumps to the room.
pub fn tick(app: &mut App, status: &Status) {
    if status.state != PlaybackState::Loading
        && let Some((position, when, playing)) = app.together.pending.take()
    {
        let position = if playing {
            position + when.elapsed()
        } else {
            position
        };
        quiet(app);
        app.engine.seek(position);
        set_playing(app, status, playing);
        return;
    }
    let t = &app.together;
    if !t.in_room() || !(t.host() || t.allow_control) {
        return;
    }
    let now = Instant::now();
    let playing = status.state == PlaybackState::Playing;
    let position = status.position;
    let quiet = t.quiet_until.is_some_and(|q| now < q);
    let current = app.queue.current().cloned();
    let id = current
        .as_ref()
        .map(|s| s.video_id.clone())
        .unwrap_or_default();
    if quiet {
        let t = &mut app.together;
        t.last_track = id;
        t.last_playing = playing;
        t.last_position = position;
        t.last_check = Some(now);
        return;
    }
    let ms = |d: Duration| d.as_millis() as i64;
    if id != t.last_track {
        // Wait until the new song is loaded so the position is right.
        if status.state == PlaybackState::Loading {
            return;
        }
        if let Some(song) = &current {
            send(
                app,
                "change_track",
                json!({ "track_id": song.video_id, "track_info": song_to_track(song), "position": ms(position) }),
            );
            send(
                app,
                if playing { "play" } else { "pause" },
                json!({ "position": ms(position) }),
            );
        }
    } else if playing != t.last_playing {
        send(
            app,
            if playing { "play" } else { "pause" },
            json!({ "position": ms(position) }),
        );
    } else if let Some(before) = t.last_check {
        let expected = if playing {
            t.last_position + now.duration_since(before)
        } else {
            t.last_position
        };
        if position.abs_diff(expected) > Duration::from_secs(3) {
            send(app, "seek", json!({ "position": ms(position) }));
        }
    }
    let t = &mut app.together;
    t.last_track = id;
    t.last_playing = playing;
    t.last_position = position;
    t.last_check = Some(now);
}

/// Name shown in the menu: with the room code while in one.
pub fn label(app: &App) -> String {
    if app.together.in_room() {
        format!("Juntos · {}", app.together.code)
    } else {
        "Escuchar juntos".into()
    }
}

/// Leaves the room when the app closes.
pub fn shutdown(app: &mut App) {
    if let Some(session) = app.together.session.take() {
        session.leave();
        std::thread::sleep(Duration::from_millis(150));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn songs_and_room_tracks_convert_both_ways() {
        let song = Song {
            video_id: "kJQP7kiw5Fk".into(),
            title: "Despacito".into(),
            artists: vec!["Luis Fonsi".into(), "Daddy Yankee".into()],
            duration: Some(Duration::from_secs(229)),
            ..Default::default()
        };
        let track = song_to_track(&song);
        assert_eq!(track["artist"], "Luis Fonsi, Daddy Yankee");
        assert_eq!(track["duration"], 229);
        let back = track_to_song(&track).unwrap();
        assert_eq!(back.video_id, song.video_id);
        assert_eq!(back.duration, song.duration);
        assert!(track_to_song(&json!({ "id": "" })).is_none());
    }
}
