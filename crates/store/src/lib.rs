//! Echo Music's data files in `~/.echomusic`, in the same format the Kotlin app (1.3.x) uses,
//! so both versions read each other's favorites, history, playlists, session and settings.
//!
//! Rules that keep the user's data safe:
//! - Fields this version does not know are kept when the file is written back.
//! - Writes go to a temporary file that then replaces the old one, so a crash never leaves
//!   half a file.
//! - A file that cannot be read is renamed to `<name>.broken-<time>` instead of being overwritten.

mod account;
mod equalizer;
mod files;
mod library;
mod playlists;
mod preferences;
pub mod secret;
mod session;

pub use account::{Account, clear_account, load_account, save_account};
pub use equalizer::{CUSTOM as EQ_CUSTOM, EqualizerSettings, PRESETS as EQ_PRESETS};
pub use files::data_dir;
pub use library::{Library, SavedSong};
pub use playlists::{Playlists, UserPlaylist};
pub use preferences::{Flag, Preferences, RepeatMode, TranslationSettings};
pub use session::{PlaybackSession, SessionArtist, SessionSong, load_session, save_session};

/// Milliseconds since 1970, as the Kotlin app stores times.
pub fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
