//! Live check of the official video search: `cargo run -p video --example find -- "title" "artist"`.
fn main() {
    let mut args = std::env::args().skip(1);
    let title = args.next().unwrap_or_else(|| "Despacito".into());
    let artist = args.next().unwrap_or_else(|| "Luis Fonsi".into());
    let yt = ytmusic::YtMusic::new(ytmusic::http_agent(), ytmusic::Locale::from_tag("es-PE"));
    let song = ytmusic::Song {
        video_id: "test".into(),
        title,
        artists: vec![artist],
        ..Default::default()
    };
    let t = std::time::Instant::now();
    match video::music_video::prepare(&yt, &ytmusic::http_agent(), &song, |_| {}) {
        Ok(path) => println!("{} in {:?}", path.display(), t.elapsed()),
        Err(video::music_video::NoVideo::NotFound) => println!("no video"),
        Err(video::music_video::NoVideo::Failed(e)) => println!("failed: {e}"),
    }
}
