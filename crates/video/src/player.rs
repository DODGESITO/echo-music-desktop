//! Shows a video's frames at the right time on a thread of its own: following the song's clock
//! (video mode) or looping on its own (Canvas).

use crate::decoder::{Decoder, Frame};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Where the song is: the video follows it.
#[derive(Clone, Copy)]
pub struct Clock {
    pub position: Duration,
    pub playing: bool,
    pub rate: f32,
    pub sampled: Instant,
}

impl Default for Clock {
    fn default() -> Self {
        Clock {
            position: Duration::ZERO,
            playing: false,
            rate: 1.0,
            sampled: Instant::now(),
        }
    }
}

impl Clock {
    pub fn now(&self) -> Duration {
        if self.playing {
            self.position + self.sampled.elapsed().mul_f32(self.rate.max(0.1))
        } else {
            self.position
        }
    }
}

pub type SharedClock = Arc<Mutex<Clock>>;

pub enum Timing {
    /// The song's position (video mode).
    Follow(SharedClock),
    /// On its own, starting again at the end (Canvas).
    Loop,
}

/// Stops the thread when dropped.
pub struct Player {
    stop: Arc<AtomicBool>,
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Behind by more than this: frames are dropped without showing them.
const LATE: Duration = Duration::from_millis(80);
/// A jump in the song bigger than this seeks the video.
const JUMP: Duration = Duration::from_millis(1500);

impl Player {
    pub fn start(
        path: PathBuf,
        timing: Timing,
        mut on_frame: impl FnMut(Frame) + Send + 'static,
        on_error: impl FnOnce(String) + Send + 'static,
    ) -> Player {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        thread::spawn(move || {
            if let Err(e) = run(&path, &timing, &flag, &mut on_frame) {
                log::warn!("video {}: {e}", path.display());
                if !flag.load(Ordering::Relaxed) {
                    on_error(e);
                }
            }
        });
        Player { stop }
    }
}

fn run(
    path: &std::path::Path,
    timing: &Timing,
    stop: &AtomicBool,
    on_frame: &mut impl FnMut(Frame),
) -> Result<(), String> {
    let mut decoder = Decoder::open(path)?;
    let mut base = Instant::now();
    let mut pending: Option<Frame> = None;
    let mut shown: Option<Duration> = None;
    let mut ended = false;
    while !stop.load(Ordering::Relaxed) {
        let target = match timing {
            Timing::Follow(clock) => clock.lock().unwrap().now(),
            Timing::Loop => base.elapsed(),
        };
        if let (Timing::Follow(_), Some(at)) = (timing, shown) {
            let jumped = target + Duration::from_millis(300) < at || target > at + JUMP;
            if jumped && !(ended && target > at) {
                decoder.seek(target)?;
                pending = None;
                shown = None;
                ended = false;
            }
        }
        let frame = match pending.take() {
            Some(f) => f,
            None => match decoder.next_frame()? {
                Some(f) => f,
                None => {
                    if matches!(timing, Timing::Loop) {
                        decoder.seek(Duration::ZERO)?;
                        base = Instant::now();
                    } else {
                        ended = true;
                        thread::sleep(Duration::from_millis(100));
                    }
                    continue;
                }
            },
        };
        if frame.time + LATE < target && shown.is_some() {
            shown = Some(frame.time);
            continue;
        }
        if frame.time <= target || shown.is_none() {
            shown = Some(frame.time);
            on_frame(frame);
        } else {
            let wait = (frame.time - target).min(Duration::from_millis(40));
            pending = Some(frame);
            thread::sleep(wait);
        }
    }
    Ok(())
}
