//! Live check with two people on the default server: A creates a room, B joins, A approves and
//! changes the song, B must receive it. `cargo run -p together --example live`
use serde_json::json;
use std::sync::mpsc::channel;
use std::time::Duration;
use together::{SERVERS, Session, Start};

fn main() {
    let (tx, rx) = channel();
    let ta = tx.clone();
    let a = Session::start(
        SERVERS[0].1,
        Start::Create {
            username: "Echo A".into(),
        },
        move |e| {
            let _ = ta.send(("A", e));
        },
    );
    let mut b: Option<Session> = None;
    while let Ok((who, (kind, payload))) = rx.recv_timeout(Duration::from_secs(15)) {
        println!("{who} {kind}: {payload}");
        match (who, kind.as_str()) {
            ("A", "room_created") => {
                let tb = tx.clone();
                let code = payload["room_code"].as_str().unwrap().to_string();
                b = Some(Session::start(
                    SERVERS[0].1,
                    Start::Join {
                        code,
                        username: "Echo B".into(),
                    },
                    move |e| {
                        let _ = tb.send(("B", e));
                    },
                ));
            }
            ("A", "join_request") => {
                a.send(
                    "approve_join",
                    Some(json!({ "user_id": payload["user_id"] })),
                );
            }
            ("A", "user_joined") => {
                a.send("playback_action", Some(json!({
                    "action": "change_track", "track_id": "kJQP7kiw5Fk",
                    "track_info": { "id": "kJQP7kiw5Fk", "title": "Despacito", "artist": "Luis Fonsi", "duration": 229 },
                    "server_time": 1
                })));
                a.send(
                    "playback_action",
                    Some(json!({ "action": "play", "position": 12000, "server_time": 1 })),
                );
            }
            ("B", "sync_playback") if payload["action"] == "play" => {
                a.leave();
                if let Some(b) = &b {
                    b.leave();
                }
            }
            _ => {}
        }
    }
}
