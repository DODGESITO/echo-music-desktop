//! Minimal YouTube Music (InnerTube) client, ported from the Kotlin app's `com.music.innertube`.
//!
//! Guest session (visitorData), search, browse pages (home, explore, categories, album,
//! artist, playlist), radio and resolving a playable audio stream.

mod account;
mod best_part;
mod client;
mod comments;
mod error;
mod models;
mod pages;
mod search;
mod stream;

pub use account::AccountInfo;
pub use best_part::{BestPart, Heatmap};
pub use client::{Locale, YtMusic, http_agent};
pub use comments::{Comment, CommentPage};
pub use error::{Error, is_temporary_status};
pub use models::{Item, ItemKind, SHOW_PREFIX, Shelf, Song, resize_thumbnail};
pub use pages::Page;
pub use stream::{AudioQuality, AudioStream, RETRY_DELAYS, VideoStream, media_headers};
