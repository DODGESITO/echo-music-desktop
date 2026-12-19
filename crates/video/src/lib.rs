//! Video for the player: the song's music video (video mode) and the animated cover (Canvas),
//! decoded by Windows and drawn as images.

pub mod canvas;
#[cfg(windows)]
pub mod decoder;
pub mod download;
pub mod music_video;
#[cfg(windows)]
pub mod player;
pub mod remux;
