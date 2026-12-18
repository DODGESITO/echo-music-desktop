//! "Escuchar juntos" (Kotlin `DesktopListenTogetherClient`): a room on a shared server where the
//! host's playback is mirrored to everyone. Messages are protobuf envelopes over a WebSocket.

pub mod proto;

use serde_json::{Value, json};
use std::net::TcpStream;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket, client::IntoClientRequest};

/// Servers of the Kotlin app; the first is the default.
pub const SERVERS: [(&str, &str); 2] = [
    ("Metrolist", "wss://metroserverx.meowery.eu/ws"),
    (
        "Hugging Face",
        "wss://devilmi-vivi-music-listen-together.hf.space",
    ),
];
/// The servers only accept this client name.
const USER_AGENT: &str = "com.nevar.nzik";
const PING_EVERY: Duration = Duration::from_secs(25);
const MAX_RECONNECTS: u32 = 5;

/// A message from the server, or `connection` events made here:
/// `("connection", {"state": "connected" | "reconnecting" | "closed", "error": …})`.
pub type Event = (String, Value);

/// The first thing to do once connected.
pub enum Start {
    Create { username: String },
    Join { code: String, username: String },
}

/// A live connection. Dropping it closes the connection after leaving the room.
pub struct Session {
    outgoing: Sender<Outgoing>,
}

enum Outgoing {
    Message(String, Option<Value>),
    Close,
}

impl Session {
    /// Connects in the background; `on_event` runs on that thread.
    pub fn start(url: &str, start: Start, on_event: impl FnMut(Event) + Send + 'static) -> Self {
        let (tx, rx) = channel();
        let url = url.to_string();
        thread::spawn(move || run(&url, start, rx, on_event));
        Session { outgoing: tx }
    }

    pub fn send(&self, message_type: &str, payload: Option<Value>) {
        let _ = self
            .outgoing
            .send(Outgoing::Message(message_type.to_string(), payload));
    }

    /// Leaves the room and disconnects.
    pub fn leave(&self) {
        self.send("leave_room", None);
        let _ = self.outgoing.send(Outgoing::Close);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.outgoing.send(Outgoing::Close);
    }
}

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

fn open(url: &str) -> Result<Socket, String> {
    let mut request = url.into_client_request().map_err(|e| e.to_string())?;
    request
        .headers_mut()
        .insert("User-Agent", USER_AGENT.parse().map_err(|_| "bad header")?);
    let (socket, _) = tungstenite::connect(request).map_err(|e| e.to_string())?;
    // Short reads, so the same thread can also send.
    let timeout = Some(Duration::from_millis(150));
    match socket.get_ref() {
        MaybeTlsStream::Plain(s) => s.set_read_timeout(timeout),
        MaybeTlsStream::NativeTls(s) => s.get_ref().set_read_timeout(timeout),
        _ => Ok(()),
    }
    .map_err(|e| e.to_string())?;
    Ok(socket)
}

fn connection(state: &str, error: Option<String>) -> Event {
    (
        "connection".into(),
        json!({ "state": state, "error": error }),
    )
}

fn run(url: &str, start: Start, rx: Receiver<Outgoing>, mut on_event: impl FnMut(Event)) {
    let mut token: Option<String> = None;
    let mut attempts = 0;
    let mut first = Some(start);
    loop {
        let mut socket = match open(url) {
            Ok(s) => s,
            Err(e) => {
                if token.is_some() && attempts < MAX_RECONNECTS {
                    attempts += 1;
                    on_event(connection("reconnecting", Some(e)));
                    thread::sleep(Duration::from_millis(1500 * u64::from(attempts)));
                    continue;
                }
                on_event(connection("closed", Some(e)));
                return;
            }
        };
        attempts = 0;
        on_event(connection("connected", None));
        let hello = match (&token, first.take()) {
            (Some(t), _) => Some(("reconnect", json!({ "session_token": t }))),
            (None, Some(Start::Create { username })) => {
                Some(("create_room", json!({ "username": username })))
            }
            (None, Some(Start::Join { code, username })) => Some((
                "join_room",
                json!({ "room_code": code.trim().to_uppercase(), "username": username }),
            )),
            (None, None) => None,
        };
        if let Some((kind, payload)) = hello {
            let _ = socket.send(Message::binary(proto::encode(kind, Some(&payload))));
        }
        let mut last_ping = Instant::now();
        let closed_by_us = loop {
            // Outgoing first.
            let mut close = false;
            loop {
                match rx.try_recv() {
                    Ok(Outgoing::Message(kind, payload)) => {
                        if kind == "leave_room" {
                            token = None;
                        }
                        let _ =
                            socket.send(Message::binary(proto::encode(&kind, payload.as_ref())));
                    }
                    Ok(Outgoing::Close) | Err(TryRecvError::Disconnected) => {
                        close = true;
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                }
            }
            if close {
                let _ = socket.close(None);
                let _ = socket.flush();
                break true;
            }
            if last_ping.elapsed() > PING_EVERY {
                last_ping = Instant::now();
                let _ = socket.send(Message::binary(proto::encode("ping", None)));
            }
            match socket.read() {
                Ok(Message::Binary(data)) => {
                    if let Some((kind, payload)) = proto::decode(&data) {
                        remember_token(&kind, &payload, &mut token);
                        on_event((kind, payload));
                    }
                }
                Ok(Message::Text(text)) => {
                    if let Some((kind, payload)) = proto::decode(text.as_bytes()) {
                        on_event((kind, payload));
                    }
                }
                Ok(Message::Close(_)) => break false,
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => break false,
            }
        };
        if closed_by_us || token.is_none() || attempts >= MAX_RECONNECTS {
            on_event(connection("closed", None));
            return;
        }
        attempts += 1;
        on_event(connection("reconnecting", None));
        thread::sleep(Duration::from_millis(1500 * u64::from(attempts)));
    }
}

/// The session token lets a dropped connection come back to the same room.
fn remember_token(kind: &str, payload: &Value, token: &mut Option<String>) {
    match kind {
        "room_created" | "join_approved" => {
            *token = payload["session_token"]
                .as_str()
                .filter(|t| !t.is_empty())
                .map(str::to_string);
        }
        "kicked" | "join_rejected" => *token = None,
        _ => {}
    }
}
