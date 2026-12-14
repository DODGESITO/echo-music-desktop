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

/// Decoded images kept in memory. Covers on screen stay alive anyway; this only limits the rest.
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
            let oldest = cache
                .images
                .iter()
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

fn fetch(agent: &ureq::Agent, url: &str) -> Result<Pixels, String> {
    let mut response = agent.get(url).call().map_err(|e| e.to_string())?;
    let bytes = response
        .body_mut()
        .with_config()
        .limit(4 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    let mut img = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
    if img.width() > HEADER_PX || img.height() > HEADER_PX {
        img = img.thumbnail(HEADER_PX, HEADER_PX);
    }
    let rgba = img.to_rgba8();
    Ok(SharedPixelBuffer::clone_from_slice(
        rgba.as_raw(),
        rgba.width(),
        rgba.height(),
    ))
}
