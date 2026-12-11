//! Live check: `cargo run -p lyrics --example fetch -- VIDEO_ID "Title" "Artist" SECONDS`
use lyrics::{LyricsClient, Provider, Request};
use std::sync::Arc;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let request = Request {
        video_id: args[0].clone(),
        title: args[1].clone(),
        artist: args[2].clone(),
        album: None,
        duration_secs: args[3].parse().unwrap_or(0),
    };
    let yt = Arc::new(ytmusic::YtMusic::new(
        ytmusic::http_agent(),
        ytmusic::Locale::from_tag("es-PE"),
    ));
    let client = LyricsClient::new(yt);
    for provider in Provider::ALL {
        let t = Instant::now();
        let got = client.fetch_from(provider, &request);
        let summary = match &got {
            Some(l) => format!(
                "{} lines, synced={}, words={} | {}",
                l.lines.len(),
                l.synced,
                l.has_word_sync(),
                l.lines
                    .iter()
                    .find(|x| !x.text.is_empty())
                    .map_or("", |x| x.text.as_str())
            ),
            None => "-".into(),
        };
        println!(
            "{:<14} {:>5} ms  {summary}",
            provider.name(),
            t.elapsed().as_millis()
        );
    }
    let t = Instant::now();
    let best = client.fetch(&request);
    println!(
        "BEST: {:?} in {} ms",
        best.map(|l| (l.provider.name(), l.synced)),
        t.elapsed().as_millis()
    );
}
