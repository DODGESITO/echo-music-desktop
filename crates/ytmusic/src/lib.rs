//! Minimal YouTube Music (InnerTube) client, ported from the Kotlin app's `com.music.innertube`.
//!
//! Only what the first milestone needs: a guest session (visitorData), song search and
//! resolving a playable audio stream.

mod client;
mod error;
mod search;
mod stream;

pub use client::{Locale, YtMusic, http_agent};
pub use error::{Error, is_temporary_status};
pub use search::Song;
pub use stream::{AudioStream, RETRY_DELAYS, media_headers};
