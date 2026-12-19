//! Live check: downloads the Despacito video (≤ 480p), decodes the frame at 1:00 and saves it.
//! `cargo run -p video --example live -- out.png`
use std::time::{Duration, Instant};

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "frame.png".into());
    let yt = ytmusic::YtMusic::new(ytmusic::http_agent(), ytmusic::Locale::from_tag("es-PE"));
    let stream = yt.video_stream("kJQP7kiw5Fk", 480).expect("video stream");
    println!("{}p, {} bytes", stream.height, stream.content_length);
    let path = std::env::temp_dir().join("echo-video-test.mp4");
    let t = Instant::now();
    video::download::to_file(
        &ytmusic::http_agent(),
        &stream.url,
        &stream.headers,
        &path,
        |_| {},
    )
    .expect("download");
    println!("downloaded in {:?}", t.elapsed());
    let data = std::fs::read(&path).unwrap();
    if video::remux::is_fragmented(&data) {
        let t = Instant::now();
        let plain = video::remux::remux(&data).expect("remux");
        println!(
            "remuxed {} -> {} bytes in {:?}",
            data.len(),
            plain.len(),
            t.elapsed()
        );
        std::fs::write(&path, plain).unwrap();
    }
    let mut d = video::decoder::Decoder::open(&path).expect("open");
    println!("size {:?}, duration {:?}", d.size(), d.duration);
    let first = d
        .next_frame()
        .unwrap()
        .map(|f| (f.time, f.width, f.height, f.rgba.len()));
    println!("first frame {first:?}");
    for secs in [0u64, 5] {
        d.seek(Duration::from_secs(secs)).unwrap();
        let f = d.next_frame().unwrap().map(|f| f.time);
        println!("after seek {secs}: {f:?}");
    }
    d.seek(Duration::from_secs(60)).unwrap();
    let t = Instant::now();
    let mut count = 0;
    let frame = loop {
        let f = d
            .next_frame()
            .unwrap()
            .unwrap_or_else(|| panic!("ended after {count} frames"));
        count += 1;
        if f.time >= Duration::from_secs(60) {
            break f;
        }
    };
    println!(
        "frame at {:?} after {count} frames in {:?}",
        frame.time,
        t.elapsed()
    );
    let t = Instant::now();
    for _ in 0..60 {
        d.next_frame().unwrap();
    }
    println!("60 frames in {:?}", t.elapsed());
    let rgba = frame.rgba.clone();
    image::RgbaImage::from_raw(frame.width, frame.height, rgba)
        .unwrap()
        .save(&out)
        .unwrap();
}
