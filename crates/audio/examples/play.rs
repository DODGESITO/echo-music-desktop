//! Live check: plays a few seconds of a song, seeks, pauses.
//! `cargo run -p audio --example play -- "query"`
use audio::{AudioEngine, StreamRequest};
use std::thread::sleep;
use std::time::{Duration, Instant};
use ytmusic::{Locale, YtMusic, http_agent};

fn main() {
    let query = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "daft punk get lucky".into());
    let yt = YtMusic::new(http_agent(), Locale::from_tag("es-PE"));
    let song = yt
        .search_songs(&query)
        .expect("search")
        .into_iter()
        .next()
        .expect("no songs");
    println!("playing {} - {}", song.title, song.artists_text());
    let stream = yt
        .resolve_audio(&song.video_id, Default::default(), |_, _| {})
        .expect("stream");
    let engine = AudioEngine::new(http_agent()).expect("audio device");
    engine.set_volume(0.5);
    let t = Instant::now();
    let token = engine.prepare(song.duration);
    engine.load(
        token,
        StreamRequest {
            url: stream.url,
            headers: stream.headers,
            content_length: stream.content_length,
            duration: stream.duration.or(song.duration),
            start_at: None,
        },
    );
    let mut started = false;
    for i in 0..60 {
        let s = engine.status();
        if !started && s.state == audio::PlaybackState::Playing {
            started = true;
            println!("started after {:?}", t.elapsed());
        }
        if i % 5 == 0 {
            println!(
                "{:?} pos {:?} / {:?} err {:?}",
                s.state, s.position, s.duration, s.error
            );
        }
        if i == 20 {
            println!("seek to 60s");
            engine.seek(Duration::from_secs(60));
        }
        if i == 40 {
            println!("pause");
            engine.pause();
        }
        if i == 50 {
            println!("play");
            engine.play();
        }
        sleep(Duration::from_millis(200));
    }
    let duration = engine.status().duration.expect("duration");
    println!("seek to 3 s before the end");
    engine.seek(duration - Duration::from_secs(3));
    for _ in 0..30 {
        sleep(Duration::from_millis(200));
        if engine.status().state == audio::PlaybackState::Ended {
            println!("ended at {:?}", engine.status().position);
            return;
        }
    }
    panic!("did not report the end: {:?}", engine.status());
}
