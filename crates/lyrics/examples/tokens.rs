//! Debug: `cargo run -p lyrics --example tokens -- "日本語"` prints IPADIC tokens.
use std::borrow::Cow;
fn main() {
    let text = std::env::args().nth(1).unwrap_or_default();
    let dictionary = lindera::dictionary::load_dictionary("embedded://ipadic").unwrap();
    let segmenter =
        lindera::segmenter::Segmenter::new(lindera::mode::Mode::Normal, dictionary, None);
    let mut tokens = segmenter.segment(Cow::Borrowed(text.as_str())).unwrap();
    for t in tokens.iter_mut() {
        let surface = t.surface.as_ref().to_string();
        let chars: Vec<String> = surface
            .chars()
            .map(|c| format!("{:04X}", c as u32))
            .collect();
        println!("{surface} [{}] -> {:?}", chars.join(" "), t.details());
    }
    println!(
        "romanized: {:?}",
        lyrics::romanize::romanize(std::slice::from_ref(&text))
    );
}
