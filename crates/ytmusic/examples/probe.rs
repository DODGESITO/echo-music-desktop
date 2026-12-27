//! Live check against YouTube: `cargo run -p ytmusic --example probe -- "query"`.
use std::time::Instant;
use ytmusic::{Locale, YtMusic, http_agent};

fn main() {
    let query = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "bad bunny".into());
    let yt = YtMusic::new(http_agent(), Locale::from_tag("es-PE"));
    let t = Instant::now();
    let songs = yt.search_songs(&query).expect("search");
    println!("search: {} songs in {:?}", songs.len(), t.elapsed());
    for s in songs.iter().take(5) {
        println!(
            "  {} | {} | {} | {:?} | {:?}",
            s.video_id,
            s.title,
            s.artists_text(),
            s.album,
            s.duration
        );
    }
    let first = songs.first().expect("no songs");
    let t = Instant::now();
    let stream = yt
        .resolve_audio(&first.video_id, Default::default(), |a, w| {
            println!("retry {a} in {w:?}")
        })
        .expect("stream");
    println!(
        "stream via {} in {:?}: {} bytes, {} bps, {:?}, loudness {:?}",
        stream.source,
        t.elapsed(),
        stream.content_length,
        stream.bitrate,
        stream.duration,
        stream.loudness_db
    );
}
