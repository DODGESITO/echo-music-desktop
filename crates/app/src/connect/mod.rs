//! Echo Connect (port of the Kotlin `EchoConnectManager`): Echo Music for Android finds this PC
//! on the same Wi-Fi, pairs with a 6-digit code, and then music moves between the PC and the
//! phone at the same second, each can control the other, and playlists (and, if allowed, the
//! YouTube Music session) sync.

mod network;
mod pairing;
mod protocol;

use crate::{App, AppWindow, later, show_toast, with_app};
use audio::PlaybackState;
use network::{Discovery, Request, Server};
use pairing::{HostPairingCode, Verdict};
use protocol::*;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::thread;
use std::time::{Duration, Instant};
use store::{ConnectSettings, ConnectStore, SavedSong, UserPlaylist};

/// The phone started pairing and shows a code to type here.
struct Incoming {
    peer: Peer,
    expires: Instant,
    busy: bool,
    error: String,
}

/// Music playing on the phone, controlled from here.
struct Remote {
    peer: Peer,
    state: Option<PeerStateDto>,
}

pub struct Connect {
    store: ConnectStore,
    pub settings: ConnectSettings,
    server: Option<Server>,
    discovery: Option<Discovery>,
    /// Phones found on the network (other PCs are left out).
    peers: Vec<Peer>,
    host_code: HostPairingCode,
    incoming: Option<Incoming>,
    remote: Option<Remote>,
    remote_polling: bool,
    remote_failures: u32,
    syncing: bool,
    log: Vec<String>,
    ticks: u64,
    timer: slint::Timer,
}

impl Connect {
    pub fn new(dir: &std::path::Path) -> Self {
        let store = ConnectStore::new(dir);
        let settings = store.load();
        Connect {
            store,
            settings,
            server: None,
            discovery: None,
            peers: Vec::new(),
            host_code: HostPairingCode::default(),
            incoming: None,
            remote: None,
            remote_polling: false,
            remote_failures: 0,
            syncing: false,
            log: Vec::new(),
            ticks: 0,
            timer: slint::Timer::default(),
        }
    }

    fn device_name(&self) -> String {
        if self.settings.device_name.trim().is_empty() {
            store::default_device_name()
        } else {
            self.settings.device_name.clone()
        }
    }

    fn update(&mut self, change: impl FnOnce(&mut ConnectSettings)) {
        change(&mut self.settings);
        if let Err(e) = self.store.save(&self.settings) {
            log::warn!("echo connect: {e}");
        }
    }

    fn add_log(&mut self, message: impl Into<String>) {
        let message = message.into();
        log::info!("echo connect: {message}");
        let time = crate::scrobble::local_time_hm();
        self.log.insert(0, format!("{time}  {message}"));
        self.log.truncate(30);
    }

    /// The paired phone: as found on the network now, or where it was last seen.
    fn paired_peer(&self) -> Option<Peer> {
        let s = &self.settings;
        let id = s.paired_peer_id.clone().filter(|i| !i.is_empty())?;
        if let Some(peer) = self.peers.iter().find(|p| p.id == id) {
            return Some(peer.clone());
        }
        Some(Peer {
            id,
            name: s
                .paired_peer_name
                .clone()
                .unwrap_or_else(|| "Celular".into()),
            platform: "android".into(),
            host: s.paired_host.clone()?,
            port: if s.paired_port > 0 {
                s.paired_port
            } else {
                PHONE_PORT
            },
        })
    }
}

// ---- On and off ----

pub fn init(app: &mut App, ui: &AppWindow) {
    if app.connect.settings.enabled {
        launch(app);
    }
    app.connect
        .timer
        .start(slint::TimerMode::Repeated, Duration::from_secs(1), || {
            with_app(tick);
        });
    show(app, ui);
}

pub fn set_enabled(app: &mut App, ui: &AppWindow, on: bool) {
    app.connect.update(|s| s.enabled = on);
    if on {
        launch(app);
    } else {
        stop(app);
    }
    show(app, ui);
}

pub fn set_share_account(app: &mut App, ui: &AppWindow, on: bool) {
    app.connect.update(|s| s.share_account = on);
    show(app, ui);
}

fn launch(app: &mut App) {
    if app.connect.server.is_some() {
        return;
    }
    let server = match Server::start(handle) {
        Ok(server) => server,
        Err(e) => {
            app.connect
                .add_log(format!("No se pudo activar Echo Connect: {e}"));
            return;
        }
    };
    let port = server.port;
    app.connect.server = Some(server);
    app.connect
        .add_log(format!("Echo Connect activado (puerto {port})"));
    let c = &app.connect;
    match Discovery::start(&c.settings.device_id, &c.device_name(), port, |peers| {
        later(move |app, ui| peers_found(app, ui, peers));
    }) {
        Ok(discovery) => app.connect.discovery = Some(discovery),
        Err(e) => app
            .connect
            .add_log(format!("No se pudo anunciar esta PC en la red: {e}")),
    }
}

fn stop(app: &mut App) {
    let c = &mut app.connect;
    c.discovery = None;
    c.server = None;
    c.peers.clear();
    c.remote = None;
    c.host_code.cancel();
    c.incoming = None;
    c.add_log("Echo Connect desactivado");
}

fn peers_found(app: &mut App, ui: &AppWindow, found: Vec<Peer>) {
    // The paired phone got a new address (DHCP): follow it.
    if let Some(paired) = found
        .iter()
        .find(|p| Some(&p.id) == app.connect.settings.paired_peer_id.as_ref())
        .cloned()
    {
        let s = &app.connect.settings;
        if s.paired_host.as_deref() != Some(paired.host.as_str()) || s.paired_port != paired.port {
            app.connect.update(|s| {
                s.paired_host = Some(paired.host.clone());
                s.paired_port = paired.port;
            });
        }
    }
    app.connect.peers = found.into_iter().filter(Peer::is_phone).collect();
    show(app, ui);
}

fn seconds_left(at: Instant) -> i32 {
    at.saturating_duration_since(Instant::now()).as_secs() as i32
}

/// Every second: keeps the pairing code fresh, follows the phone when it plays, syncs.
fn tick(app: &mut App, ui: &AppWindow) {
    let c = &mut app.connect;
    c.ticks += 1;
    if c.server.is_none() {
        return;
    }
    // A new code every minute until the phone answers or the window is closed.
    if let Some(code) = c.host_code.current()
        && Instant::now() > code.expires
    {
        let peer = code.peer.clone();
        send_pairing_code(app, ui, peer);
    }
    if app
        .connect
        .incoming
        .as_ref()
        .is_some_and(|i| Instant::now() > i.expires + Duration::from_secs(30))
    {
        app.connect.incoming = None;
        show(app, ui);
    }
    if let Some(code) = app.connect.host_code.current() {
        ui.set_cn_code_left(seconds_left(code.expires));
    }
    if let Some(incoming) = &app.connect.incoming {
        ui.set_cn_incoming_left(seconds_left(incoming.expires));
    }
    poll_remote(app);
    if app.connect.settings.is_paired() && app.connect.ticks % 300 == 15 {
        sync_now(app, ui);
    }
}

// ---- Requests from the phone ----

fn json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "{}".into())
}

fn read<T: serde::de::DeserializeOwned>(body: &str) -> Result<T, (u16, String)> {
    serde_json::from_str(if body.trim().is_empty() { "{}" } else { body })
        .map_err(|_| (400, r#"{"error":"bad json"}"#.to_string()))
}

/// Runs on the UI thread, outside `with_app`, so control commands can press the app's buttons.
fn handle(req: Request) -> (u16, String) {
    let result = (|| -> Result<(u16, String), (u16, String)> {
        let trusted = with_app(|app, _| {
            pairing::is_from_paired_peer(&req.remote, app.connect.settings.paired_host.as_deref())
        })
        .unwrap_or(false);
        if req.method == "GET" && req.path == "/v1/state" {
            return Ok((200, json(&state(!trusted))));
        }
        if req.method != "POST" {
            return Ok((405, r#"{"error":"method not allowed"}"#.into()));
        }
        match req.path.as_str() {
            "/v1/pair/start" => {
                let body: PairStartPayload = read(&req.body)?;
                with_app(|app, ui| pair_start(app, ui, body, &req.remote));
                Ok((200, r#"{"ok":true}"#.into()))
            }
            "/v1/pair/verify" => {
                let body: PairVerifyRequest = read(&req.body)?;
                let reply = with_app(|app, ui| pair_verify(app, ui, body, &req.remote));
                Ok((200, json(&reply.unwrap_or_default())))
            }
            _ if !trusted => Ok((
                403,
                r#"{"ok":false,"error":"Not paired with this PC"}"#.into(),
            )),
            "/v1/control" => {
                let body: ControlCommand = read(&req.body)?;
                control(body);
                Ok((200, json(&state(false))))
            }
            "/v1/handoff" => {
                let body: HandoffPayload = read(&req.body)?;
                with_app(|app, ui| handoff(app, ui, body));
                Ok((200, json(&state(false))))
            }
            "/v1/sync" => {
                let body: SyncBundle = read(&req.body)?;
                let reply = with_app(|app, ui| {
                    let from = if body.sender_name.is_empty() {
                        app.connect
                            .settings
                            .paired_peer_name
                            .clone()
                            .unwrap_or_else(|| "el celular".into())
                    } else {
                        body.sender_name.clone()
                    };
                    apply_bundle(app, ui, &body, &from);
                    build_bundle(app)
                });
                Ok((200, json(&reply.unwrap_or_default())))
            }
            // This PC keeps no podcast progress: nothing to merge, nothing to send back.
            "/v1/episodes/sync" => Ok((200, r#"{"episodes":[]}"#.into())),
            "/v1/pair/unpair" => {
                let body: UnpairPayload = read(&req.body)?;
                with_app(|app, ui| {
                    let paired = app.connect.settings.paired_peer_id.clone();
                    if body.device_id.is_empty() || Some(&body.device_id) == paired.as_ref() {
                        clear_pairing(app, ui, "El celular deshizo el emparejamiento");
                    }
                });
                Ok((200, r#"{"ok":true}"#.into()))
            }
            _ => Ok((404, r#"{"error":"not found"}"#.into())),
        }
    })();
    result.unwrap_or_else(|e| e)
}

/// What this PC is playing; `public_only`: just who it is.
fn state(public_only: bool) -> PeerStateDto {
    with_app(|app, ui| {
        let mut dto = PeerStateDto {
            device_id: app.connect.settings.device_id.clone(),
            device_name: app.connect.device_name(),
            updated_at: store::now_millis(),
            ..PeerStateDto::default()
        };
        if public_only {
            return dto;
        }
        let status = app.engine.status();
        let current = app.queue.current().cloned();
        dto.playing = status.state == PlaybackState::Playing;
        dto.volume = ui.get_volume() as f64;
        dto.position_ms = app.resume.unwrap_or(status.position).as_millis() as i64;
        dto.duration_ms = status
            .duration
            .or(current.as_ref().and_then(|s| s.duration))
            .map_or(0, |d| d.as_millis() as i64);
        dto.shuffle = app.shuffle;
        dto.repeat = app.repeat.as_str().to_lowercase();
        dto.current = current.as_ref().map(TrackDto::of);
        dto.queue = app.queue.songs().iter().map(TrackDto::of).collect();
        dto.index = app.queue.index().unwrap_or(0) as i64;
        dto
    })
    .unwrap_or_default()
}

/// Presses the app's own buttons, so the phone does exactly what a click would.
fn control(command: ControlCommand) {
    let Some(ui) = with_app(|_, ui| ui.as_weak()).and_then(|w| w.upgrade()) else {
        return;
    };
    let playing =
        with_app(|app, _| app.engine.status().state == PlaybackState::Playing).unwrap_or(false);
    match command.action.as_str() {
        "play" if !playing => ui.invoke_toggle_play(),
        "pause" if playing => ui.invoke_toggle_play(),
        "toggle" => ui.invoke_toggle_play(),
        "next" => ui.invoke_next(),
        "previous" => ui.invoke_previous(),
        "seek" => {
            let duration = with_app(|app, _| {
                app.engine
                    .status()
                    .duration
                    .or(app.queue.current().and_then(|s| s.duration))
            })
            .flatten()
            .unwrap_or_default();
            if !duration.is_zero() {
                let at = Duration::from_millis(command.position_ms.max(0) as u64);
                ui.invoke_seek((at.as_secs_f32() / duration.as_secs_f32()).clamp(0.0, 1.0));
            }
        }
        "volume" => {
            let v = command.volume as f32;
            let v = if v > 1.0 { v / 100.0 } else { v }.clamp(0.0, 1.0);
            ui.set_volume(v);
            ui.invoke_volume_changed(v);
        }
        "shuffle" => {
            let on = with_app(|app, _| app.shuffle).unwrap_or(false);
            if command.shuffle.is_some_and(|wanted| wanted != on) {
                ui.invoke_toggle_shuffle();
            }
        }
        "repeat" => {
            let wanted = command.repeat.clone().unwrap_or_else(|| "off".into());
            for _ in 0..3 {
                let now = with_app(|app, _| app.repeat.as_str().to_lowercase()).unwrap_or_default();
                if now.eq_ignore_ascii_case(&wanted) {
                    break;
                }
                ui.invoke_cycle_repeat();
            }
        }
        "play_index" => ui.invoke_play_list("queue".into(), command.index.max(0) as i32),
        "queue_add" => {
            if let Some(item) = command.item.filter(|i| !i.video_id.is_empty()) {
                with_app(|app, ui| {
                    app.queue.append(vec![item.song()]);
                    crate::show_queue(app, ui);
                });
            }
        }
        _ => {}
    }
    // "Move to phone": the phone paused this PC and plays now; show it here as a remote.
    if command.action == "pause" {
        with_app(|app, ui| {
            let paired = app.connect.settings.paired_peer_id.clone();
            if command.controller_peer_id.is_some()
                && command.controller_peer_id == paired
                && let Some(peer) = app.connect.paired_peer()
            {
                app.connect
                    .add_log(format!("La música siguió en {}", peer.name));
                app.connect.remote = Some(Remote { peer, state: None });
                show(app, ui);
            }
        });
    }
}

fn handoff(app: &mut App, ui: &AppWindow, payload: HandoffPayload) {
    let songs: Vec<_> = payload
        .items
        .iter()
        .filter(|t| !t.video_id.is_empty())
        .map(TrackDto::song)
        .collect();
    if songs.is_empty() {
        return;
    }
    app.connect.remote = None;
    let index = (payload.index.max(0) as usize).min(songs.len() - 1);
    let title = songs[index].title.clone();
    let position = Duration::from_millis(payload.position_ms.max(0) as u64);
    crate::play_queue_at(app, ui, songs, index, position, payload.play_immediately);
    app.connect
        .add_log(format!("Recibido del celular: {title}"));
    show(app, ui);
}

// ---- Pairing ----

fn pair_start(app: &mut App, ui: &AppWindow, request: PairStartPayload, remote: &str) {
    if !app.connect.settings.enabled {
        return;
    }
    let address = pairing::normalize(remote);
    let peer = app
        .connect
        .peers
        .iter()
        .find(|p| p.id == request.device_id)
        .cloned()
        .unwrap_or_else(|| Peer {
            id: if request.device_id.is_empty() {
                address.clone()
            } else {
                request.device_id.clone()
            },
            name: if request.device_name.is_empty() {
                "Celular".into()
            } else {
                request.device_name.clone()
            },
            platform: if request.platform.is_empty() {
                "android".into()
            } else {
                request.platform.clone()
            },
            // Where the request really came from, not an address written in it.
            host: if address.is_empty() {
                request.host.clone().unwrap_or_default()
            } else {
                address
            },
            port: if request.port > 0 {
                request.port
            } else {
                PHONE_PORT
            },
        });
    let left = request.expires_at_ms - store::now_millis();
    let expires = Instant::now()
        + if left > 0 {
            Duration::from_millis(left as u64)
        } else {
            pairing::LIFETIME
        };
    app.connect.incoming = Some(Incoming {
        peer,
        expires,
        busy: false,
        error: String::new(),
    });
    crate::desktop::ask_attention(app, ui);
    show(app, ui);
}

fn pair_verify(
    app: &mut App,
    ui: &AppWindow,
    request: PairVerifyRequest,
    remote: &str,
) -> PairVerifyResponse {
    let peer = app.connect.host_code.current().map(|c| c.peer.clone());
    let reply = match app
        .connect
        .host_code
        .verify(&request.device_id, &request.code)
    {
        Verdict::Rejected(error) => {
            if app.connect.host_code.current().is_none() {
                app.connect
                    .add_log("Emparejamiento cancelado: demasiados códigos incorrectos");
            }
            PairVerifyResponse {
                ok: false,
                pair_token: None,
                error: Some(error.into()),
            }
        }
        Verdict::Paired(token) => {
            if let Some(mut peer) = peer {
                if !request.device_name.is_empty() {
                    peer.name = request.device_name.clone();
                }
                let address = pairing::normalize(remote);
                if !address.is_empty() {
                    peer.host = address;
                }
                save_pairing(app, ui, peer, Some(token.clone()));
            }
            PairVerifyResponse {
                ok: true,
                pair_token: Some(token),
                error: None,
            }
        }
    };
    show(app, ui);
    reply
}

/// This PC shows a code and the phone types it.
pub fn start_pairing(app: &mut App, ui: &AppWindow, index: usize) {
    if let Some(peer) = app.connect.peers.get(index).cloned() {
        send_pairing_code(app, ui, peer);
    }
}

fn send_pairing_code(app: &mut App, ui: &AppWindow, peer: Peer) {
    let code = app.connect.host_code.start(peer.clone());
    let left = code.expires.saturating_duration_since(Instant::now());
    let payload = PairStartPayload {
        device_id: app.connect.settings.device_id.clone(),
        device_name: app.connect.device_name(),
        platform: "desktop".into(),
        host: app
            .connect
            .discovery
            .as_ref()
            .and_then(|d| d.address)
            .map(|a| a.to_string()),
        port: app.connect.server.as_ref().map_or(0, |s| s.port),
        expires_at_ms: store::now_millis() + left.as_millis() as i64,
    };
    let agent = app.agent.clone();
    thread::spawn(move || {
        if let Err(e) =
            network::post::<_, serde_json::Value>(&agent, &peer, "/v1/pair/start", &payload, 5)
        {
            later(move |app, ui| {
                app.connect
                    .add_log(format!("No se pudo contactar a {}: {e}", peer.name));
                show(app, ui);
            });
        }
    });
    show(app, ui);
}

pub fn cancel_pairing(app: &mut App, ui: &AppWindow) {
    app.connect.host_code.cancel();
    show(app, ui);
}

/// The code the phone shows, typed here.
pub fn submit_incoming_code(app: &mut App, ui: &AppWindow, code: String) {
    let Some(incoming) = app.connect.incoming.as_mut() else {
        return;
    };
    let digits: String = code.chars().filter(char::is_ascii_digit).collect();
    if digits.len() != 6 {
        incoming.error = "Escribe los 6 números que muestra el celular.".into();
        show(app, ui);
        return;
    }
    incoming.busy = true;
    incoming.error.clear();
    let peer = incoming.peer.clone();
    let request = PairVerifyRequest {
        device_id: app.connect.settings.device_id.clone(),
        device_name: app.connect.device_name(),
        code: digits,
    };
    let agent = app.agent.clone();
    thread::spawn(move || {
        let result: Result<PairVerifyResponse, String> =
            network::post(&agent, &peer, "/v1/pair/verify", &request, 5);
        later(move |app, ui| {
            match result {
                Ok(reply) if reply.ok => {
                    app.connect.incoming = None;
                    save_pairing(app, ui, peer, reply.pair_token);
                }
                other => {
                    let error = match other {
                        Ok(reply) => match reply.error.unwrap_or_default() {
                            e if e.to_lowercase().contains("expired") => {
                                "El código venció. Mira el código nuevo en el celular.".to_string()
                            }
                            e if e.to_lowercase().contains("incorrect") || e.is_empty() => {
                                "Código incorrecto.".to_string()
                            }
                            e => e,
                        },
                        Err(e) => format!("No se pudo contactar al celular ({e})."),
                    };
                    if let Some(incoming) = app.connect.incoming.as_mut() {
                        incoming.busy = false;
                        incoming.error = error;
                    }
                }
            }
            show(app, ui);
        });
    });
    show(app, ui);
}

pub fn dismiss_incoming(app: &mut App, ui: &AppWindow) {
    app.connect.incoming = None;
    show(app, ui);
}

fn save_pairing(app: &mut App, ui: &AppWindow, peer: Peer, token: Option<String>) {
    app.connect.update(|s| {
        s.paired_peer_id = Some(peer.id.clone());
        s.paired_peer_name = Some(peer.name.clone());
        s.paired_host = Some(peer.host.clone());
        s.paired_port = peer.port;
        s.pair_token = token;
    });
    app.connect.add_log(format!("Emparejado con {}", peer.name));
    show_toast(ui, format!("Echo Connect: emparejado con {}", peer.name));
    slint::Timer::single_shot(Duration::from_millis(800), || {
        with_app(sync_now);
    });
    show(app, ui);
}

pub fn unpair(app: &mut App, ui: &AppWindow) {
    let peer = app.connect.paired_peer();
    let name = peer
        .as_ref()
        .map_or("el celular".to_string(), |p| p.name.clone());
    clear_pairing(app, ui, &format!("Desemparejado de {name}"));
    if let Some(peer) = peer {
        let (agent, body) = (
            app.agent.clone(),
            UnpairPayload {
                device_id: app.connect.settings.device_id.clone(),
            },
        );
        thread::spawn(move || {
            let _ =
                network::post::<_, serde_json::Value>(&agent, &peer, "/v1/pair/unpair", &body, 5);
        });
    }
}

fn clear_pairing(app: &mut App, ui: &AppWindow, message: &str) {
    app.connect.update(|s| {
        s.paired_peer_id = None;
        s.paired_peer_name = None;
        s.paired_host = None;
        s.paired_port = 0;
        s.pair_token = None;
    });
    app.connect.remote = None;
    app.connect.add_log(message);
    show(app, ui);
}

// ---- Moving the music ----

/// Sends what plays here to the phone, which carries on at the same second.
pub fn play_on_phone(app: &mut App, ui: &AppWindow) {
    let Some(peer) = app.connect.paired_peer() else {
        return;
    };
    let songs: Vec<TrackDto> = app.queue.songs().iter().map(TrackDto::of).collect();
    if songs.is_empty() {
        show_toast(ui, format!("No hay nada para enviar a {}.", peer.name));
        return;
    }
    let status = app.engine.status();
    let payload = HandoffPayload {
        items: songs,
        index: app.queue.index().unwrap_or(0) as i64,
        position_ms: app.resume.unwrap_or(status.position).as_millis() as i64,
        source: Some("Echo Music PC".into()),
        play_immediately: true,
        episodes: Vec::new(),
    };
    let agent = app.agent.clone();
    thread::spawn(move || {
        let result: Result<PeerStateDto, String> =
            network::post(&agent, &peer, "/v1/handoff", &payload, 8);
        later(move |app, ui| {
            match result {
                Ok(state) => {
                    app.engine.pause();
                    app.connect
                        .add_log(format!("Reproduciendo en {}", peer.name));
                    app.connect.remote = Some(Remote {
                        peer,
                        state: Some(state),
                    });
                }
                Err(e) => {
                    app.connect
                        .add_log(format!("No se pudo enviar a {}: {e}", peer.name));
                    show_toast(ui, format!("No se pudo enviar la música a {}.", peer.name));
                }
            }
            show(app, ui);
        });
    });
}

/// Brings what the phone plays back to this PC.
pub fn play_here(app: &mut App, _: &AppWindow) {
    let Some(peer) = app
        .connect
        .remote
        .as_ref()
        .map(|r| r.peer.clone())
        .or_else(|| app.connect.paired_peer())
    else {
        return;
    };
    let (agent, my_id) = (app.agent.clone(), app.connect.settings.device_id.clone());
    thread::spawn(move || {
        let state: Result<PeerStateDto, String> = network::get(&agent, &peer, "/v1/state");
        let state = match state {
            Ok(state) => state,
            Err(e) => {
                later(move |app, ui| {
                    app.connect.remote = None;
                    app.connect
                        .add_log(format!("No se pudo leer {}: {e}", peer.name));
                    show(app, ui);
                });
                return;
            }
        };
        let mut items: Vec<TrackDto> = if state.queue.is_empty() {
            state.current.clone().into_iter().collect()
        } else {
            state.queue.clone()
        };
        items.retain(|t| !t.video_id.is_empty());
        if !items.is_empty() {
            // Pause the phone and tell it this PC plays now (it becomes the remote).
            let pause = ControlCommand {
                action: "pause".into(),
                controller_peer_id: Some(my_id),
                ..ControlCommand::default()
            };
            let _ = network::post::<_, serde_json::Value>(&agent, &peer, "/v1/control", &pause, 5);
        }
        later(move |app, ui| {
            app.connect.remote = None;
            if items.is_empty() {
                show_toast(ui, format!("{} no está reproduciendo nada.", peer.name));
            } else {
                let index = if state.queue.is_empty() {
                    0
                } else {
                    (state.index.max(0) as usize).min(items.len() - 1)
                };
                let songs = items.iter().map(TrackDto::song).collect();
                let position = Duration::from_millis(state.position_ms.max(0) as u64);
                crate::play_queue_at(app, ui, songs, index, position, true);
                app.connect
                    .add_log(format!("Continuando aquí lo que sonaba en {}", peer.name));
            }
            show(app, ui);
        });
    });
}

/// Buttons of the "Sonando en el celular" bar.
pub fn remote_action(app: &mut App, ui: &AppWindow, action: &str) {
    if action == "close" {
        app.connect.remote = None;
        show(app, ui);
        return;
    }
    if action == "here" {
        play_here(app, ui);
        return;
    }
    let Some(peer) = app.connect.remote.as_ref().map(|r| r.peer.clone()) else {
        return;
    };
    let command = ControlCommand {
        action: action.into(),
        ..ControlCommand::default()
    };
    let agent = app.agent.clone();
    thread::spawn(move || {
        let result: Result<PeerStateDto, String> =
            network::post(&agent, &peer, "/v1/control", &command, 5);
        later(move |app, ui| {
            match result {
                Ok(state) => {
                    if let Some(remote) = app.connect.remote.as_mut() {
                        remote.state = Some(state);
                    }
                }
                Err(e) => app
                    .connect
                    .add_log(format!("{} no respondió: {e}", peer.name)),
            }
            show(app, ui);
        });
    });
}

fn poll_remote(app: &mut App) {
    let c = &mut app.connect;
    let Some(peer) = c.remote.as_ref().map(|r| r.peer.clone()) else {
        c.remote_failures = 0;
        return;
    };
    if c.remote_polling {
        return;
    }
    c.remote_polling = true;
    let agent = app.agent.clone();
    thread::spawn(move || {
        let result: Result<PeerStateDto, String> = network::get(&agent, &peer, "/v1/state");
        later(move |app, ui| {
            let c = &mut app.connect;
            c.remote_polling = false;
            match result {
                Ok(state) => {
                    c.remote_failures = 0;
                    if let Some(remote) = c.remote.as_mut().filter(|r| r.peer.id == peer.id) {
                        remote.state = Some(state);
                    }
                }
                Err(_) => {
                    c.remote_failures += 1;
                    if c.remote_failures >= 6 {
                        c.remote = None;
                        c.add_log(format!("Se perdió la conexión con {}", peer.name));
                    }
                }
            }
            show(app, ui);
        });
    });
}

// ---- Sync ----

pub fn sync_now(app: &mut App, _: &AppWindow) {
    let Some(peer) = app.connect.paired_peer() else {
        return;
    };
    if app.connect.syncing {
        return;
    }
    app.connect.syncing = true;
    let bundle = build_bundle(app);
    let agent = app.agent.clone();
    thread::spawn(move || {
        let result: Result<SyncBundle, String> =
            network::post(&agent, &peer, "/v1/sync", &bundle, 30);
        later(move |app, ui| {
            app.connect.syncing = false;
            match result {
                Ok(reply) => apply_bundle(app, ui, &reply, &peer.name),
                Err(e) => app
                    .connect
                    .add_log(format!("No se pudo sincronizar con {}: {e}", peer.name)),
            }
            show(app, ui);
        });
    });
}

fn build_bundle(app: &App) -> SyncBundle {
    let s = &app.connect.settings;
    let account = if s.share_account {
        app.account.as_ref().map(|a| AccountSyncDto {
            cookie: Some(a.cookie.clone()).filter(|c| !c.is_empty()),
            name: Some(a.name.clone()),
            email: a.email.clone(),
            channel_handle: a.channel_handle.clone(),
            updated_at_ms: store::now_millis(),
        })
    } else {
        None
    };
    let now = store::now_millis();
    let playlists = app
        .playlists
        .as_ref()
        .map(|p| p.list().to_vec())
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.source_type == "LOCAL")
        .map(|p| PlaylistSyncDto {
            sync_id: format!("desktop:{}", p.id),
            title: p.title.clone(),
            thumbnail: p.thumbnail_url.clone(),
            is_spotify: false,
            updated_at_ms: now,
            tracks: p
                .saved_songs
                .iter()
                .map(|s| TrackDto {
                    video_id: s.id.clone(),
                    title: s.title.clone(),
                    artist: s.artist.clone(),
                    album: None,
                    duration_sec: s.duration.unwrap_or(0).max(0) as u64,
                    thumbnail: Some(s.thumbnail.clone()).filter(|t| !t.is_empty()),
                    is_podcast: false,
                })
                .collect(),
        })
        .collect();
    SyncBundle {
        sender_id: s.device_id.clone(),
        sender_name: app.connect.device_name(),
        sent_at_ms: now,
        google_account: account,
        local_playlists: playlists,
        ..SyncBundle::default()
    }
}

fn apply_bundle(app: &mut App, ui: &AppWindow, bundle: &SyncBundle, from: &str) {
    let mut parts = Vec::new();
    if let Some(account) = &bundle.google_account
        && let Some(cookie) = account.cookie.clone().filter(|c| !c.trim().is_empty())
    {
        match &app.account {
            None => {
                crate::account::connect(app, ui, cookie);
                parts.push("sesión de YouTube Music recibida".to_string());
            }
            Some(mine)
                if account.email.as_deref().is_some_and(|e| !e.is_empty())
                    && mine.email.as_deref().is_some_and(|e| !e.is_empty())
                    && !account
                        .email
                        .as_deref()
                        .unwrap_or_default()
                        .eq_ignore_ascii_case(mine.email.as_deref().unwrap_or_default()) =>
            {
                parts.push(format!(
                    "la cuenta de {from} es otra; se mantiene la de esta PC"
                ));
            }
            Some(_) => {}
        }
    }
    let changed = merge_playlists(app, &bundle.local_playlists, from);
    if changed > 0 {
        parts.push(format!("{changed} playlist(s) actualizadas"));
        if ui.get_page() == crate::Page::Library {
            crate::show_library(app, ui);
        }
    }
    app.connect
        .update(|s| s.last_sync_at_ms = store::now_millis());
    let detail = if parts.is_empty() {
        String::new()
    } else {
        format!(": {}", parts.join(", "))
    };
    app.connect
        .add_log(format!("Sincronizado con {from}{detail}"));
}

/// Like Android: a playlist is matched by its title and songs are only added, never removed, so
/// a sync can't make either side lose songs. Returns how many playlists changed.
fn merge_playlists(app: &mut App, incoming: &[PlaylistSyncDto], author: &str) -> usize {
    let Some(playlists) = app.playlists.as_mut() else {
        return 0;
    };
    let now = store::now_millis();
    let mut existing: Vec<UserPlaylist> = playlists
        .list()
        .iter()
        .filter(|p| p.source_type == "LOCAL")
        .cloned()
        .collect();
    let mut changed: Vec<UserPlaylist> = Vec::new();
    for (i, remote) in incoming.iter().filter(|p| !p.is_spotify).enumerate() {
        let title = remote.title.trim();
        if title.is_empty() {
            continue;
        }
        let songs: Vec<TrackDto> = dedupe_tracks(&remote.tracks)
            .into_iter()
            .filter(|t| !t.video_id.is_empty())
            .collect();
        let saved = |t: &TrackDto| SavedSong {
            id: t.video_id.clone(),
            title: t.title.clone(),
            artist: t.artist.clone(),
            thumbnail: t.thumbnail.clone().unwrap_or_default(),
            duration: Some(t.duration_sec as i64).filter(|d| *d > 0),
            timestamp: now,
            set_video_id: None,
            extra: Default::default(),
        };
        let key = title.to_lowercase();
        match existing
            .iter_mut()
            .find(|p| p.title.trim().to_lowercase() == key)
        {
            None => {
                let created = UserPlaylist {
                    id: format!("connect_{now}_{i}"),
                    title: title.to_string(),
                    author: author.to_string(),
                    thumbnail_url: remote
                        .thumbnail
                        .clone()
                        .or_else(|| songs.first().and_then(|s| s.thumbnail.clone())),
                    source_type: "LOCAL".into(),
                    saved_songs: songs.iter().map(saved).collect(),
                    extra: Default::default(),
                };
                existing.push(created.clone());
                changed.push(created);
            }
            Some(current) => {
                let added: Vec<SavedSong> = songs
                    .iter()
                    .filter(|t| !current.saved_songs.iter().any(|s| s.id == t.video_id))
                    .map(saved)
                    .collect();
                if !added.is_empty() {
                    current.saved_songs.extend(added);
                    if current.thumbnail_url.is_none() {
                        current.thumbnail_url = remote.thumbnail.clone();
                    }
                    changed.retain(|p| p.id != current.id);
                    changed.push(current.clone());
                }
            }
        }
    }
    let count = changed.len();
    if count > 0
        && let Err(e) = playlists.save_all(changed)
    {
        log::warn!("playlists: {e}");
    }
    count
}

// ---- UI ----

pub fn show(app: &App, ui: &AppWindow) {
    let c = &app.connect;
    ui.set_cn_enabled(c.settings.enabled);
    ui.set_cn_running(c.server.is_some());
    let address = match (&c.server, c.discovery.as_ref().and_then(|d| d.address)) {
        (Some(server), Some(ip)) => format!("{} · {ip}:{}", c.device_name(), server.port),
        (Some(server), None) => format!("{} · puerto {}", c.device_name(), server.port),
        _ => c.device_name(),
    };
    ui.set_cn_address(address.into());
    ui.set_cn_paired_name(
        if c.settings.is_paired() {
            c.settings
                .paired_peer_name
                .clone()
                .unwrap_or_else(|| "Celular".into())
        } else {
            String::new()
        }
        .into(),
    );
    ui.set_cn_share_account(c.settings.share_account);
    // "En esta red · Última sincronización HH:mm", like Kotlin.
    let online = c
        .peers
        .iter()
        .any(|p| Some(&p.id) == c.settings.paired_peer_id.as_ref());
    let mut note = if online {
        "En esta red".to_string()
    } else {
        "No aparece en la red ahora".to_string()
    };
    if c.settings.last_sync_at_ms > 0 {
        let local = c.settings.last_sync_at_ms / 60_000 + crate::scrobble::local_offset_minutes();
        let minute = local.rem_euclid(1440);
        note.push_str(&format!(
            " · Última sincronización {:02}:{:02}",
            minute / 60,
            minute % 60
        ));
    }
    ui.set_cn_paired_note(note.into());
    let phones: Vec<SharedString> = c.peers.iter().map(|p| p.name.as_str().into()).collect();
    ui.set_cn_phones(ModelRc::new(VecModel::from(phones)));
    let hosts: Vec<SharedString> = c
        .peers
        .iter()
        .map(|p| format!("Celular en esta red · {}", p.host).into())
        .collect();
    ui.set_cn_phone_hosts(ModelRc::new(VecModel::from(hosts)));
    ui.set_cn_device(c.device_name().into());
    ui.set_cn_log(
        c.log
            .iter()
            .take(6)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
            .into(),
    );
    ui.set_cn_syncing(c.syncing);
    match c.host_code.current() {
        Some(code) => {
            ui.set_cn_host_code(format!("{} {}", &code.code[..3], &code.code[3..]).into());
            ui.set_cn_host_peer(code.peer.name.as_str().into());
            ui.set_cn_code_left(seconds_left(code.expires));
        }
        None => ui.set_cn_host_code(SharedString::new()),
    }
    match &c.incoming {
        Some(incoming) => {
            ui.set_cn_incoming_peer(incoming.peer.name.as_str().into());
            ui.set_cn_incoming_error(incoming.error.as_str().into());
            ui.set_cn_incoming_busy(incoming.busy);
            ui.set_cn_incoming_left(seconds_left(incoming.expires));
        }
        None => ui.set_cn_incoming_peer(SharedString::new()),
    }
    match &c.remote {
        Some(remote) => {
            ui.set_cn_remote_name(remote.peer.name.as_str().into());
            let current = remote.state.as_ref().and_then(|s| s.current.as_ref());
            ui.set_cn_remote_title(
                current.map_or("Conectando…".into(), |t| t.title.as_str().into()),
            );
            ui.set_cn_remote_artist(
                current.map_or(SharedString::new(), |t| t.artist.as_str().into()),
            );
            ui.set_cn_remote_playing(remote.state.as_ref().is_some_and(|s| s.playing));
        }
        None => ui.set_cn_remote_name(SharedString::new()),
    }
}
