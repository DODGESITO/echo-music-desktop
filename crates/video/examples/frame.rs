//! Saves the frame of a video at a time: `cargo run -p video --example frame -- file.mp4 secs out.png`.
use std::time::Duration;
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let at = Duration::from_secs_f64(a[1].parse().unwrap());
    let mut d = video::decoder::Decoder::open(std::path::Path::new(&a[0])).unwrap();
    d.seek(at).unwrap();
    let f = loop {
        let f = d.next_frame().unwrap().unwrap();
        if f.time >= at {
            break f;
        }
    };
    image::RgbaImage::from_raw(f.width, f.height, f.rgba)
        .unwrap()
        .save(&a[2])
        .unwrap();
}
