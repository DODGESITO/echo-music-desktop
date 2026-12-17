//! Spotify for Echo Music, like the Kotlin `shared/spotify` module:
//!
//! - [`Spotify`]: the signed-in user's library through the web player's own API, with the
//!   `sp_dc` cookie of the user's browser sign-in (no developer key).
//! - [`embed`]: songs of a public playlist link, without signing in.
//! - [`matching`]: how a Spotify song is found on YouTube Music.

mod auth;
mod client;
pub mod embed;
pub mod matching;

pub use client::{LIKED_ID, Playlist, Profile, Spotify, Track};

use std::fmt;
use std::time::Duration;

#[derive(Debug)]
pub enum Error {
    /// The cookie no longer works (signed out on the web or expired).
    SignedOut,
    Http(u16),
    Network(String),
    Parse(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::SignedOut => {
                write!(f, "Tu sesión de Spotify venció. Vuelve a iniciar sesión.")
            }
            Error::Http(429) => write!(f, "Spotify pidió esperar un momento. Intenta de nuevo."),
            Error::Http(code) => write!(f, "Spotify respondió con un error ({code})."),
            Error::Network(e) => write!(f, "No se pudo conectar con Spotify: {e}"),
            Error::Parse(e) => write!(f, "Spotify respondió algo inesperado: {e}"),
        }
    }
}

impl std::error::Error for Error {}

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/138.0.0.0 Safari/537.36";

/// Same TLS setup as the rest of the app (Windows certificate store).
fn http_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(20)))
        .timeout_recv_body(Some(Duration::from_secs(60)))
        .http_status_as_error(false)
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}

/// Reads a response body, turning HTTP errors into [`Error::Http`].
fn read_body(
    response: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<String, Error> {
    let mut response = response.map_err(|e| Error::Network(e.to_string()))?;
    let status = response.status().as_u16();
    if status == 401 {
        return Err(Error::SignedOut);
    }
    if !(200..300).contains(&status) {
        return Err(Error::Http(status));
    }
    response
        .body_mut()
        .with_config()
        .limit(32 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| Error::Network(e.to_string()))
}
