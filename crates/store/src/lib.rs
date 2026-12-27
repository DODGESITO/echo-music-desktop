//! Echo Music's data files in `~/.echomusic`, in the same format the Kotlin app (1.3.x) uses,
//! so both versions read each other's favorites, history, playlists, session and settings.
//!
//! Rules that keep the user's data safe:
//! - Fields this version does not know are kept when the file is written back.
//! - Writes go to a temporary file that then replaces the old one, so a crash never leaves
//!   half a file.
//! - A file that cannot be read is renamed to `<name>.broken-<time>` instead of being overwritten.

mod account;
pub mod backup;
mod blocks;
mod connect;
mod downloads;
mod equalizer;
mod files;
mod library;
mod local;
mod lyrics_offset;
mod playlists;
mod preferences;
mod recognition;
pub mod secret;
mod session;
mod spotify;
mod stats;

pub use account::{Account, clear_account, load_account, save_account};
pub use blocks::{BlockedArtist, ContentBlocks, DislikedSong};
pub use connect::{ConnectSettings, ConnectStore, default_device_name};
pub use downloads::{DownloadedSong, Downloads};
pub use equalizer::{CUSTOM as EQ_CUSTOM, EqualizerSettings, PRESETS as EQ_PRESETS};
pub use files::data_dir;
pub use library::{Library, SavedSong};
pub use local::{LOCAL_PREFIX, LocalLibrary, LocalTrack, id_for as local_id, is_local};
pub use lyrics_offset::LyricsOffsets;
pub use playlists::{Playlists, UserPlaylist};
pub use preferences::{Flag, Preferences, RepeatMode, ScrobbleSettings, TranslationSettings};
pub use recognition::{RecognitionHistory, RecognizedSong};
pub use session::{PlaybackSession, SessionArtist, SessionSong, load_session, save_session};
pub use spotify::{
    SpotifyAccount, clear_spotify, load_spotify, save_spotify, spotify_browser_profile,
};
pub use stats::{SongPlayRecord, Stats, WrappedSummary};

/// Milliseconds since 1970, as the Kotlin app stores times.
pub fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
