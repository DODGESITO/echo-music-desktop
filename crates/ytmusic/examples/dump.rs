//! Saves raw InnerTube answers for writing parsers: `cargo run -p ytmusic --example dump -- <dir>`.
use ytmusic::{Locale, YtMusic, http_agent};

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).expect("output dir"));
    std::fs::create_dir_all(&dir).unwrap();
    let yt = YtMusic::new(http_agent(), Locale::from_tag("es-PE"));
    let save = |name: &str, v: serde_json::Value| {
        std::fs::write(
            dir.join(format!("{name}.json")),
            serde_json::to_string_pretty(&v).unwrap(),
        )
        .unwrap();
        println!("saved {name}");
    };
    let args: Vec<String> = std::env::args().skip(2).collect();
    for spec in args {
        let (name, what) = spec.split_once('=').unwrap();
        let v = if let Some(id) = what.strip_prefix("next:") {
            let (vid, pl) = id.split_once(':').map_or((id, None), |(v, p)| (v, Some(p)));
            yt.next_raw(Some(vid), pl, Some("wAEB"))
        } else if let Some(t) = what.strip_prefix("cont:") {
            yt.browse_continuation_raw(t)
        } else if let Some((id, params)) = what.split_once('~') {
            yt.browse_raw(id, Some(params))
        } else {
            yt.browse_raw(what, None)
        };
        match v {
            Ok(v) => save(name, v),
            Err(e) => println!("{name}: {e}"),
        }
    }
}
