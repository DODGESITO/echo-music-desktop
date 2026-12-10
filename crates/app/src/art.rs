//! Downloads cover thumbnails in the background and hands them over as small RGBA buffers.

use slint::{Rgba8Pixel, SharedPixelBuffer};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

/// Thumbnails are kept at this size at most, to keep memory low.
const MAX_SIDE: u32 = 120;
const WORKERS: usize = 4;

pub type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// Fetches `(id, url)` pairs on a few threads. `on_ready(id, pixels)` runs on those threads;
/// `wanted()` is checked before each download so a new search can stop an old batch.
pub fn load_all<R, W>(agent: ureq::Agent, items: Vec<(String, String)>, on_ready: R, wanted: W)
where
    R: Fn(String, Pixels) + Send + Sync + 'static,
    W: Fn() -> bool + Send + Sync + 'static,
{
    let items = Arc::new(items);
    let next = Arc::new(AtomicUsize::new(0));
    let on_ready = Arc::new(on_ready);
    let wanted = Arc::new(wanted);
    for _ in 0..WORKERS.min(items.len()) {
        let (agent, items, next, on_ready, wanted) = (
            agent.clone(),
            items.clone(),
            next.clone(),
            on_ready.clone(),
            wanted.clone(),
        );
        thread::spawn(move || {
            loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                let Some((id, url)) = items.get(i) else { break };
                if !wanted() {
                    break;
                }
                match fetch(&agent, url) {
                    Ok(pixels) => on_ready(id.clone(), pixels),
                    Err(error) => log::debug!("thumbnail {url}: {error}"),
                }
            }
        });
    }
}

fn fetch(agent: &ureq::Agent, url: &str) -> Result<Pixels, String> {
    let mut response = agent.get(url).call().map_err(|e| e.to_string())?;
    if response.status().as_u16() != 200 {
        return Err(format!("HTTP {}", response.status()));
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(4 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    let mut img = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
    if img.width() > MAX_SIDE || img.height() > MAX_SIDE {
        img = img.thumbnail(MAX_SIDE, MAX_SIDE);
    }
    let rgba = img.to_rgba8();
    Ok(SharedPixelBuffer::clone_from_slice(
        rgba.as_raw(),
        rgba.width(),
        rgba.height(),
    ))
}
