//! Live check of Explorar → Descubrir: `cargo run -p ytmusic --example discover`.
use ytmusic::{Locale, YtMusic, http_agent};

fn main() {
    let yt = YtMusic::new(http_agent(), Locale::from_tag("es-CO"));
    match yt.new_releases() {
        Ok(items) => println!(
            "new releases x{} -> {:?}",
            items.len(),
            items.first().map(|i| (&i.kind, &i.title, &i.subtitle))
        ),
        Err(e) => println!("new releases ERROR {e}"),
    }
    match yt.charts() {
        Ok(shelves) => {
            for s in shelves {
                println!(
                    "chart '{}' x{} -> {:?}",
                    s.title,
                    s.items.len(),
                    s.items.first().map(|i| (&i.kind, &i.title))
                );
            }
        }
        Err(e) => println!("charts ERROR {e}"),
    }
    match yt.moods_and_genres() {
        Ok(p) => {
            for s in p.shelves {
                println!(
                    "moods '{}' x{} -> {:?}",
                    s.title,
                    s.items.len(),
                    s.items.first().map(|i| (&i.kind, &i.title, i.color))
                );
            }
        }
        Err(e) => println!("moods ERROR {e}"),
    }
}
