//! Live check of the audio lookup for given video ids:
//! `cargo run -p ytmusic --example resolve -- ID [ID...]`.
use std::time::Instant;
use ytmusic::{Locale, YtMusic, http_agent};

fn main() {
    let yt = YtMusic::new(http_agent(), Locale::from_tag("es-PE"));
    for id in std::env::args().skip(1) {
        let t = Instant::now();
        match yt.resolve_audio(&id, Default::default(), |a, w| {
            println!("  retry {a} in {w:?}")
        }) {
            Ok(s) => println!(
                "{id}: {} in {:?}, {} bytes",
                s.source,
                t.elapsed(),
                s.content_length
            ),
            Err(e) => println!("{id}: ERROR {e} after {:?}", t.elapsed()),
        }
    }
}
