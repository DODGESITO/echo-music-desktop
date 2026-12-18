//! Test guest for the app: joins the room given as argument and prints what the host sends.
//! `cargo run -p together --example guest -- CODE`
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use together::{SERVERS, Session, Start};

fn main() {
    let code = std::env::args().nth(1).expect("room code");
    let (tx, rx) = channel();
    let guest = Session::start(
        SERVERS[0].1,
        Start::Join {
            code,
            username: "Echo guest".into(),
        },
        move |e| {
            let _ = tx.send(e);
        },
    );
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(90) {
        if let Ok((kind, payload)) = rx.recv_timeout(Duration::from_millis(500)) {
            println!(
                "{:>5.1}s {kind}: {payload}",
                started.elapsed().as_secs_f32()
            );
            if kind == "connection" && payload["state"] == "closed" {
                return;
            }
        }
    }
    guest.leave();
    std::thread::sleep(Duration::from_millis(300));
}
