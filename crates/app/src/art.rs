//! Cover art. The UI asks for a URL through the `Art.get` global; only covers on screen are
//! asked for, so long lists cost nothing until scrolled. Downloads run on a few threads and the
//! decoded images live in a small in-memory cache (least recently used ones are dropped).
//!
//! Everything except the download threads runs on the UI thread.

use crate::{AppWindow, Art};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer, Timer, Weak};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// Sizes asked from the image server, by use.
pub const ROW_PX: u32 = 120;
pub const CARD_PX: u32 = 226;
pub const HEADER_PX: u32 = 400;

/// Decoded images kept in memory, besides the ones on screen (never dropped).
const CACHE_BYTES: usize = 24 * 1024 * 1024;
const WORKERS: usize = 4;

type Pixels = SharedPixelBuffer<Rgba8Pixel>;

struct Cache {
    weak: Weak<AppWindow>,
    jobs: Sender<String>,
    images: HashMap<String, (Image, usize, u64)>,
    bytes: usize,
    clock: u64,
    pending: HashSet<String>,
    failed: HashSet<String>,
    refresh_scheduled: bool,
    /// Clock at the last two redraws. Every redraw asks again for each cover on screen, so
    /// covers asked for since `previous_round` are on screen and must not be dropped:
    /// dropping one makes it download again, which drops another, and covers flicker.
    round: u64,
    previous_round: u64,
    /// Other windows (mini player, island) to redraw when covers arrive, by name.
    others: HashMap<&'static str, Box<dyn Fn()>>,
}

thread_local! {
    static CACHE: RefCell<Option<Cache>> = const { RefCell::new(None) };
}

/// Starts the download threads and answers `Art.get`. Call once, on the UI thread.
pub fn init(ui: &AppWindow, agent: ureq::Agent) {
    let (jobs, rx) = mpsc::channel::<String>();
    let rx = Arc::new(Mutex::new(rx));
    for _ in 0..WORKERS {
        let (rx, agent) = (rx.clone(), agent.clone());
        thread::spawn(move || {
            loop {
                let Ok(url) = rx.lock().unwrap().recv() else {
                    break;
                };
                let result = fetch(&agent, &url);
                if let Err(error) = &result {
                    log::debug!("cover {url}: {error}");
                }
                let _ = slint::invoke_from_event_loop(move || delivered(url, result.ok()));
            }
        });
    }
    CACHE.with(|c| {
        *c.borrow_mut() = Some(Cache {
            weak: ui.as_weak(),
            jobs,
            images: HashMap::new(),
            bytes: 0,
            clock: 0,
            pending: HashSet::new(),
            failed: HashSet::new(),
            refresh_scheduled: false,
            round: 0,
            previous_round: 0,
            others: HashMap::new(),
        })
    });
    ui.global::<Art>()
        .on_get(|url, _revision| get(url.as_str()));
}

/// Lets another window show covers: `refresh` is called (on the UI thread) when new ones
/// arrive. A second call with the same `name` replaces the first.
pub fn add_window(name: &'static str, refresh: impl Fn() + 'static) {
    CACHE.with(|c| {
        if let Some(cache) = c.borrow_mut().as_mut() {
            cache.others.insert(name, Box::new(refresh));
        }
    });
}

/// The cover for `url`, or an empty image while it downloads.
pub fn get(url: &str) -> Image {
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        let Some(cache) = c.as_mut() else {
            return Image::default();
        };
        cache.clock += 1;
        let clock = cache.clock;
        if let Some((image, _, used)) = cache.images.get_mut(url) {
            *used = clock;
            return image.clone();
        }
        if !cache.failed.contains(url) && cache.pending.insert(url.to_string()) {
            let _ = cache.jobs.send(url.to_string());
        }
        Image::default()
    })
}

fn delivered(url: String, pixels: Option<Pixels>) {
    let refresh = CACHE.with(|c| {
        let mut c = c.borrow_mut();
        let cache = c.as_mut()?;
        cache.pending.remove(&url);
        let Some(pixels) = pixels else {
            cache.failed.insert(url);
            return None;
        };
        let size = pixels.as_bytes().len();
        cache.clock += 1;
        cache.bytes += size;
        cache
            .images
            .insert(url, (Image::from_rgba8(pixels), size, cache.clock));
        while cache.bytes > CACHE_BYTES && cache.images.len() > 1 {
            let since = cache.previous_round;
            let oldest = cache
                .images
                .iter()
                .filter(|(_, (_, _, used))| *used <= since)
                .min_by_key(|(_, (_, _, used))| *used)
                .map(|(k, _)| k.clone());
            let Some(oldest) = oldest else { break };
            if let Some((_, size, _)) = cache.images.remove(&oldest) {
                cache.bytes -= size;
            }
        }
        if cache.refresh_scheduled {
            return None;
        }
        cache.refresh_scheduled = true;
        Some(cache.weak.clone())
    });
    // Covers often arrive in bursts: redraw once for all that came in the next moment.
    if let Some(weak) = refresh {
        Timer::single_shot(Duration::from_millis(40), move || {
            CACHE.with(|c| {
                if let Some(cache) = c.borrow_mut().as_mut() {
                    cache.refresh_scheduled = false;
                    cache.previous_round = cache.round;
                    cache.round = cache.clock;
                }
            });
            if let Some(ui) = weak.upgrade() {
                let art = ui.global::<Art>();
                art.set_revision(art.get_revision().wrapping_add(1));
            }
            CACHE.with(|c| {
                if let Some(cache) = c.borrow().as_ref() {
                    for refresh in cache.others.values() {
                        refresh();
                    }
                }
            });
        });
    }
}

/// The cover URL to give the UI for an image shown at most `px` pixels wide: asks the server
/// for that size when it can, and tells the decoder (after `#`) to shrink it to that size, so
/// a small row doesn't keep a big picture in memory.
pub fn url(raw: &str, px: u32) -> String {
    format!("{}#{px}", ytmusic::resize_thumbnail(raw, px))
}

/// A blurred, softly enlarged copy of a cover for a background (Music Flow, like Kotlin's
/// `blur(70.dp)`): the renderer only has to stretch an already soft picture.
pub fn blurred_url(raw: &str) -> String {
    format!("{}#blur", ytmusic::resize_thumbnail(raw, 120))
}

/// Address of a picture on this PC, for covers taken from music files.
pub fn file_url(path: &str) -> String {
    format!("file:///{}", path.replace('\\', "/"))
}

/// Splits [`url`]'s result into the address to download and the size to decode to.
fn split_size(url: &str) -> (&str, u32) {
    match url
        .rsplit_once('#')
        .map(|(base, px)| (base, px.parse::<u32>()))
    {
        Some((base, Ok(px))) if px > 0 => (base, px.min(HEADER_PX)),
        _ => (url, HEADER_PX),
    }
}

fn fetch(agent: &ureq::Agent, url: &str) -> Result<Pixels, String> {
    if let Some(base) = url.strip_suffix("#blur") {
        return blur(&download(agent, base)?);
    }
    let (url, px) = split_size(url);
    let bytes = match url.strip_prefix("file:///") {
        Some(path) => std::fs::read(path).map_err(|e| e.to_string())?,
        None => download(agent, url)?,
    };
    decode(&bytes, px)
}

fn download(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>, String> {
    let mut response = agent.get(url).call().map_err(|e| e.to_string())?;
    response
        .body_mut()
        .with_config()
        .limit(4 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| e.to_string())
}

const BLUR_PX: u32 = 360;

fn blur(bytes: &[u8]) -> Result<Pixels, String> {
    let img = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    let img = img.resize_to_fill(BLUR_PX, BLUR_PX, image::imageops::FilterType::Triangle);
    let rgba = image::imageops::fast_blur(&img.to_rgba8(), 18.0);
    Ok(SharedPixelBuffer::clone_from_slice(
        rgba.as_raw(),
        rgba.width(),
        rgba.height(),
    ))
}

fn decode(bytes: &[u8], px: u32) -> Result<Pixels, String> {
    let mut img = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    // Covers are shown square and cropped: shrink until the short side is `px`.
    let short = img.width().min(img.height()).max(1);
    if short > px {
        let scale = px as f32 / short as f32;
        let w = ((img.width() as f32 * scale).round() as u32).max(1);
        let h = ((img.height() as f32 * scale).round() as u32).max(1);
        img = img.resize_exact(w, h, image::imageops::FilterType::Triangle);
    }
    let rgba = img.to_rgba8();
    Ok(SharedPixelBuffer::clone_from_slice(
        rgba.as_raw(),
        rgba.width(),
        rgba.height(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_travels_after_the_hash() {
        assert_eq!(
            split_size("https://i.ytimg.com/vi/x/hqdefault.jpg#120"),
            ("https://i.ytimg.com/vi/x/hqdefault.jpg", 120)
        );
        assert_eq!(
            split_size("https://a/b.jpg"),
            ("https://a/b.jpg", HEADER_PX)
        );
        assert_eq!(split_size("https://a/b.jpg#9999").1, HEADER_PX);
        assert!(
            url("https://lh3.googleusercontent.com/abc=w60-h60", 120)
                .ends_with("=w120-h120-l90-rj#120")
        );
    }
}
