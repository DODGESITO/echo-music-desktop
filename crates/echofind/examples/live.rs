//! Live check without a microphone: takes 12 s from the middle of a song on YouTube Music and
//! asks Shazam what it is. `cargo run -p echofind --example live -- "query"`
use rodio::Source;
use std::io::Cursor;
use ytmusic::{Locale, YtMusic, http_agent};

fn main() {
    let query = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "luis fonsi despacito".into());
    let agent = http_agent();
    let yt = YtMusic::new(agent.clone(), Locale::from_tag("es-PE"));
    let song = yt.search_songs(&query).expect("search").remove(0);
    println!("song: {} - {}", song.title, song.artists_text());
    let stream = yt
        .resolve_audio(&song.video_id, Default::default(), |_, _| {})
        .expect("stream");
    let mut request = agent.get(&stream.url).header("Range", "bytes=0-2500000");
    for (k, v) in &stream.headers {
        request = request.header(k.as_str(), v.as_str());
    }
    let bytes = request
        .call()
        .expect("download")
        .body_mut()
        .with_config()
        .limit(10_000_000)
        .read_to_vec()
        .expect("body");
    println!("downloaded {} bytes", bytes.len());
    let decoder = rodio::Decoder::new(Cursor::new(bytes)).expect("decode");
    let rate = decoder.sample_rate().get();
    let channels = usize::from(decoder.channels().get());
    let samples: Vec<f32> = decoder.collect();
    let mono: Vec<f32> = samples
        .chunks(channels)
        .map(|f| f.iter().sum::<f32>() / f.len() as f32)
        .collect();
    let start = (rate as usize * 40).min(mono.len().saturating_sub(rate as usize * 12));
    let piece = &mono[start..(start + rate as usize * 12).min(mono.len())];
    let pcm = echofind::record::to_16k(piece, rate);
    println!(
        "{} samples at 16 kHz, rms {:.0}",
        pcm.len(),
        echofind::rms(&pcm)
    );
    let signature = echofind::signature::from_samples(&pcm);
    let ms = pcm.len() as u64 * 1000 / 16_000;
    println!("{:?}", echofind::shazam::recognize(&signature, ms));
}
