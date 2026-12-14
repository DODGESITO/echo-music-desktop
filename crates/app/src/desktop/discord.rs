//! "Escuchando en Echo Music" on Discord, through Discord's local pipe (`discord-ipc-N`).
//! Same app id and activity as the Kotlin `DiscordRpcClient`. Runs on its own thread; when
//! Discord is closed, nothing happens until it is open again.

use serde_json::json;
use std::fs::File;
use std::io::{Read, Write};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const CLIENT_ID: &str = "1518210534070292541";
const OP_HANDSHAKE: u32 = 0;
const OP_FRAME: u32 = 1;
/// Don't look for Discord more often than this while it is closed.
const RETRY_EVERY: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq)]
pub struct Activity {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub position: Duration,
    pub duration: Duration,
    pub art_url: Option<String>,
}

pub struct Presence {
    updates: Sender<Option<Activity>>,
}

impl Default for Presence {
    fn default() -> Self {
        let (updates, rx) = mpsc::channel();
        thread::spawn(move || run(rx));
        Presence { updates }
    }
}

impl Presence {
    /// `None` clears it.
    pub fn set(&self, activity: Option<Activity>) {
        let _ = self.updates.send(activity);
    }
}

fn run(rx: Receiver<Option<Activity>>) {
    let mut pipe: Option<File> = None;
    let mut last_try: Option<Instant> = None;
    let mut nonce = 0u64;
    while let Ok(mut activity) = rx.recv() {
        // Only the newest update matters.
        while let Ok(newer) = rx.try_recv() {
            activity = newer;
        }
        if pipe.is_none() {
            if activity.is_none() || last_try.is_some_and(|t| t.elapsed() < RETRY_EVERY) {
                continue;
            }
            last_try = Some(Instant::now());
            pipe = connect();
        }
        let Some(p) = pipe.as_mut() else { continue };
        nonce += 1;
        if send_activity(p, activity.as_ref(), nonce).is_err() {
            pipe = None;
            last_try = None;
        }
    }
}

fn connect() -> Option<File> {
    (0..10).find_map(|i| {
        let mut pipe = File::options()
            .read(true)
            .write(true)
            .open(format!(r"\\.\pipe\discord-ipc-{i}"))
            .ok()?;
        let hello = json!({ "v": 1, "client_id": CLIENT_ID });
        write_frame(&mut pipe, OP_HANDSHAKE, &hello.to_string()).ok()?;
        read_frame(&mut pipe).ok()?;
        Some(pipe)
    })
}

fn write_frame(pipe: &mut File, op: u32, body: &str) -> std::io::Result<()> {
    let mut frame = Vec::with_capacity(8 + body.len());
    frame.extend_from_slice(&op.to_le_bytes());
    frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
    frame.extend_from_slice(body.as_bytes());
    pipe.write_all(&frame)
}

fn read_frame(pipe: &mut File) -> std::io::Result<()> {
    let mut header = [0u8; 8];
    pipe.read_exact(&mut header)?;
    let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    let mut body = vec![0u8; len.min(64 * 1024)];
    pipe.read_exact(&mut body)
}

fn send_activity(pipe: &mut File, activity: Option<&Activity>, nonce: u64) -> std::io::Result<()> {
    let message = json!({
        "cmd": "SET_ACTIVITY",
        "args": { "pid": std::process::id(), "activity": activity.map(payload) },
        "nonce": nonce.to_string(),
    });
    write_frame(pipe, OP_FRAME, &message.to_string())?;
    // Discord answers every command; reading it keeps the pipe from filling up.
    read_frame(pipe)
}

fn payload(a: &Activity) -> serde_json::Value {
    let state_text = if a.playing {
        "Reproduciendo"
    } else {
        "En pausa"
    };
    let mut activity = json!({
        // 2 = "Escuchando".
        "type": 2,
        "details": a.title,
        "state": format!("{} • {state_text}", a.artist),
        "assets": {
            "large_image": a.art_url.as_deref().unwrap_or("logo"),
            "large_text": a.title,
            "small_image": if a.playing { "play" } else { "pause" },
            "small_text": state_text,
        },
    });
    if a.playing {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let start = now.saturating_sub(a.position.as_secs());
        let mut timestamps = json!({ "start": start });
        if !a.duration.is_zero() {
            timestamps["end"] = json!(start + a.duration.as_secs());
        }
        activity["timestamps"] = timestamps;
    }
    activity
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paused_activity_has_no_timestamps() {
        let mut a = Activity {
            title: "Gasolina".into(),
            artist: "Daddy Yankee".into(),
            playing: false,
            position: Duration::from_secs(30),
            duration: Duration::from_secs(190),
            art_url: None,
        };
        let p = payload(&a);
        assert_eq!(p["state"], "Daddy Yankee • En pausa");
        assert_eq!(p["assets"]["large_image"], "logo");
        assert!(p.get("timestamps").is_none());
        a.playing = true;
        let p = payload(&a);
        let t = &p["timestamps"];
        assert_eq!(
            t["end"].as_u64().unwrap() - t["start"].as_u64().unwrap(),
            190
        );
    }
}
