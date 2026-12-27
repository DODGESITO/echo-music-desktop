//! Live check of resuming a song at a saved position, silently:
//! `cargo run -p audio --example resume -- "query" 90`.
use audio::{AudioEngine, PlaybackState, StreamRequest};
use std::time::{Duration, Instant};
use ytmusic::{Locale, YtMusic, http_agent};

fn main() {
    let mut args = std::env::args().skip(1);
    let query = args.next().unwrap_or_else(|| "bad romance".into());
    let start: u64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(90);
    let agent = http_agent();
    let yt = YtMusic::new(agent.clone(), Locale::from_tag("es-PE"));
    let song = yt
        .search_songs(&query)
        .expect("search")
        .into_iter()
        .next()
        .expect("a result");
    let stream = yt
        .resolve_audio(&song.video_id, Default::default(), |_, _| {})
        .expect("stream");
    let engine = AudioEngine::new(agent).expect("audio");
    engine.set_volume(0.0);
    let token = engine.prepare(song.duration);
    let t = Instant::now();
    engine.load(
        token,
        StreamRequest {
            url: stream.url,
            headers: stream.headers,
            content_length: stream.content_length,
            duration: stream.duration.or(song.duration),
            start_at: Some(Duration::from_secs(start)),
        },
    );
    while engine.status().state == PlaybackState::Loading && t.elapsed() < Duration::from_secs(30) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let s = engine.status();
    println!(
        "{:?} after {:?} at {:?} (error {:?})",
        s.state,
        t.elapsed(),
        s.position,
        s.error
    );
    std::thread::sleep(Duration::from_secs(2));
    println!("2 s later at {:?}", engine.status().position);
}
