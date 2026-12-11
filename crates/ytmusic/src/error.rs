use std::fmt;

#[derive(Debug, Clone)]
pub enum Error {
    /// The server answered with an HTTP error code.
    Http(u16),
    /// No connection, timeout or broken transfer.
    Network(String),
    /// The answer did not have the expected shape.
    Parse(String),
    /// YouTube refused to give a stream for this song.
    Unplayable(String),
    /// Needs a signed-in account, or the saved session expired.
    NotLoggedIn,
}

impl Error {
    /// True when trying again in a moment may work (busy server or flaky connection),
    /// as opposed to a song that cannot be played at all.
    pub fn is_temporary(&self) -> bool {
        match self {
            Error::Http(code) => is_temporary_status(*code),
            Error::Network(_) => true,
            Error::Parse(_) | Error::Unplayable(_) | Error::NotLoggedIn => false,
        }
    }
}

/// HTTP codes that mean "try again later", not "this song can't be played".
pub fn is_temporary_status(code: u16) -> bool {
    code == 429 || (502..=504).contains(&code)
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Http(code) => write!(f, "HTTP {code}"),
            Error::Network(msg) => write!(f, "network error: {msg}"),
            Error::Parse(msg) => write!(f, "unexpected answer: {msg}"),
            Error::Unplayable(msg) => write!(f, "not playable: {msg}"),
            Error::NotLoggedIn => write!(f, "not signed in or session expired"),
        }
    }
}

impl std::error::Error for Error {}

impl From<ureq::Error> for Error {
    fn from(error: ureq::Error) -> Self {
        match error {
            ureq::Error::StatusCode(code) => Error::Http(code),
            other => Error::Network(other.to_string()),
        }
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Error::Parse(error.to_string())
    }
}
