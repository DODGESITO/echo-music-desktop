//! Live check of every browse page: `cargo run -p ytmusic --example pages`.
use ytmusic::{Locale, Page, YtMusic, http_agent};

fn show(name: &str, page: Result<Page, ytmusic::Error>) {
    match page {
        Ok(p) => {
            println!(
                "== {name}: '{}' | {} | {} | by '{}' | {} songs ('{}') | thumb {}",
                p.title,
                p.subtitle,
                p.second_subtitle,
                p.author,
                p.songs.len(),
                p.songs_title,
                p.thumbnail.is_some()
            );
            for s in p.songs.iter().take(3) {
                println!(
                    "   song {} | {} | {} | {:?} | {:?} | thumb {}",
                    s.video_id,
                    s.title,
                    s.artists_text(),
                    s.album,
                    s.duration,
                    s.thumbnail.is_some()
                );
            }
            for sh in &p.shelves {
                let first = sh
                    .items
                    .first()
                    .map(|i| format!("{:?} {} '{}' / '{}'", i.kind, i.id, i.title, i.subtitle))
                    .unwrap_or_default();
                println!("   shelf '{}' x{} -> {first}", sh.title, sh.items.len());
            }
        }
        Err(e) => println!("== {name}: ERROR {e}"),
    }
}

fn main() {
    let yt = YtMusic::new(http_agent(), Locale::from_tag("es-PE"));
    show("home", yt.home());
    let explore = yt.explore();
    show("explore", explore.clone());
    let cat = explore.ok().and_then(|p| {
        p.shelves
            .into_iter()
            .flat_map(|s| s.items)
            .find(|i| i.params.is_some())
    });
    if let Some(c) = cat {
        show(
            &format!("category {}", c.title),
            yt.category(c.params.as_deref().unwrap()),
        );
    }
    show("album", yt.album("MPREb_WDFgoak9e8T"));
    show(
        "playlist",
        yt.playlist("VLPLGSUoaUVcPR-O96Ynf5FthA2XiaUSXwYl"),
    );
    show("artist", yt.artist("UCGKXb1syicud01CJOOFRykg"));
    match yt.radio("J2kPH11Z4cM") {
        Ok(songs) => {
            println!("== radio: {} songs", songs.len());
            for s in songs.iter().take(3) {
                println!(
                    "   {} | {} | {} | {:?} | {:?}",
                    s.video_id,
                    s.title,
                    s.artists_text(),
                    s.album,
                    s.duration
                );
            }
        }
        Err(e) => println!("== radio ERROR {e}"),
    }
}
