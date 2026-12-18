//! Test host for the app: creates a room, writes its code to the file given as argument,
//! approves anyone, then plays Despacito from 0:30, pauses, and jumps to 1:30.
//! `cargo run -p together --example host -- code.txt`
use serde_json::json;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use together::{SERVERS, Session, Start};

fn main() {
    let file = std::env::args().nth(1).unwrap_or_else(|| "code.txt".into());
    let (tx, rx) = channel();
    let host = Session::start(
        SERVERS[0].1,
        Start::Create {
            username: "Echo host".into(),
        },
        move |e| {
            let _ = tx.send(e);
        },
    );
    let mut joined: Option<Instant> = None;
    let mut step = 0;
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(120) {
        if let Ok((kind, payload)) = rx.recv_timeout(Duration::from_millis(200)) {
            println!(
                "{:>5.1}s {kind}: {payload}",
                started.elapsed().as_secs_f32()
            );
            match kind.as_str() {
                "room_created" => {
                    std::fs::write(&file, payload["room_code"].as_str().unwrap()).unwrap();
                }
                "join_request" => {
                    host.send(
                        "approve_join",
                        Some(json!({ "user_id": payload["user_id"] })),
                    );
                }
                "user_joined" => joined = Some(Instant::now()),
                _ => {}
            }
        }
        let Some(at) = joined else { continue };
        let t = at.elapsed().as_secs();
        let action = |a: &str, ms: i64| json!({ "action": a, "position": ms, "server_time": 1 });
        if step == 0 && t >= 1 {
            host.send("playback_action", Some(json!({
                "action": "change_track", "track_id": "kJQP7kiw5Fk", "position": 30000, "server_time": 1,
                "track_info": { "id": "kJQP7kiw5Fk", "title": "Despacito", "artist": "Luis Fonsi, Daddy Yankee", "duration": 229,
                    "thumbnail": "https://i.ytimg.com/vi/kJQP7kiw5Fk/hqdefault.jpg" }
            })));
            host.send("playback_action", Some(action("play", 30000)));
            host.send(
                "chat",
                Some(json!({ "message": "Hola desde el anfitrión" })),
            );
            step = 1;
        } else if step == 1 && t >= 20 {
            println!("-- pause at 0:49");
            host.send("playback_action", Some(action("pause", 49000)));
            step = 2;
        } else if step == 2 && t >= 30 {
            println!("-- play from 1:30");
            host.send("playback_action", Some(action("play", 90000)));
            step = 3;
        } else if step == 3 && t >= 45 {
            host.leave();
            step = 4;
        }
    }
}
