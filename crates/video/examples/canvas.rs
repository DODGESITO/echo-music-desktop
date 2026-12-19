//! Live check of the Apple Music Canvas: `cargo run -p video --example canvas -- "title" "artist" "album"`.
fn main() {
    let mut a = std::env::args().skip(1);
    let song = ytmusic::Song {
        video_id: format!("test{}", std::process::id()),
        title: a.next().unwrap_or_else(|| "Blinding Lights".into()),
        artists: vec![a.next().unwrap_or_else(|| "The Weeknd".into())],
        album: a.next(),
        ..Default::default()
    };
    let cache = std::env::temp_dir().join("echo-canvas-test");
    let t = std::time::Instant::now();
    let file = video::canvas::file_for(&ytmusic::http_agent(), &cache, None, &song);
    println!("{file:?} in {:?}", t.elapsed());
    if let Some(f) = file {
        let mut d = video::decoder::Decoder::open(&f).expect("open");
        let mut n = 0;
        while d.next_frame().unwrap().is_some() {
            n += 1;
        }
        println!("{:?}, {n} frames, {:?}", d.size(), d.duration);
    }
}
