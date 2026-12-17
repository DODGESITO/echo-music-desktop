//! Access tokens from the `sp_dc` cookie, like the Kotlin `SpotifyAuth`: the web player's
//! `/api/token` endpoint wants a TOTP made from a secret Spotify rotates now and then. A known
//! secret ships here; when Spotify answers with an anonymous token the latest one is fetched from
//! the community list the Kotlin app also uses.

use crate::{Error, USER_AGENT, read_body};
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const TOKEN_URL: &str = "https://open.spotify.com/api/token";
const SERVER_TIME_URL: &str = "https://open.spotify.com/api/server-time";
const SECRETS_URL: &str = "https://api.github.com/gists/22ed9c6ba463899e933427f7de1f0eef";

#[derive(Clone)]
struct Secret {
    base32: String,
    version: u64,
}

fn default_secret() -> Secret {
    Secret {
        base32: "GM3TMMJTGYZTQNZVGM4DINJZHA4TGOBYGMZTCMRTGEYDSMJRHE4TEOBUG4YTCMRUGQ4DQOJUGQYTAMRRGA2TCMJSHE3TCMBY".into(),
        version: 61,
    }
}

pub struct Token {
    pub access: String,
    /// Unix milliseconds.
    pub expires_at: u64,
}

pub struct Auth {
    secret: Mutex<Secret>,
    /// Spotify's clock minus ours, in seconds.
    clock_offset: Mutex<Option<i64>>,
}

impl Auth {
    pub fn new() -> Self {
        Auth {
            secret: Mutex::new(default_secret()),
            clock_offset: Mutex::new(None),
        }
    }

    pub fn token(&self, agent: &ureq::Agent, sp_dc: &str, sp_key: &str) -> Result<Token, Error> {
        match self.try_token(agent, sp_dc, sp_key)? {
            Some(token) => Ok(token),
            None => {
                self.refresh_secret(agent);
                self.try_token(agent, sp_dc, sp_key)?
                    .ok_or(Error::SignedOut)
            }
        }
    }

    /// `None` when Spotify gave an anonymous token (old secret or a dead cookie).
    fn try_token(
        &self,
        agent: &ureq::Agent,
        sp_dc: &str,
        sp_key: &str,
    ) -> Result<Option<Token>, Error> {
        let secret = self.secret.lock().unwrap().clone();
        let code = totp(&base32_decode(&secret.base32), self.server_time(agent));
        let url = format!(
            "{TOKEN_URL}?reason=transport&productType=web-player&totp={code}&totpServer={code}&totpVer={}",
            secret.version
        );
        let mut cookie = format!("sp_dc={sp_dc}");
        if !sp_key.is_empty() {
            cookie.push_str(&format!("; sp_key={sp_key}"));
        }
        let body = read_body(
            agent
                .get(&url)
                .header("User-Agent", USER_AGENT)
                .header("Accept", "application/json")
                .header("Cookie", &cookie)
                .call(),
        )?;
        let v: Value = serde_json::from_str(&body).map_err(|e| Error::Parse(e.to_string()))?;
        let access = v["accessToken"].as_str().unwrap_or("");
        if access.is_empty() || v["isAnonymous"].as_bool() == Some(true) {
            return Ok(None);
        }
        Ok(Some(Token {
            access: access.to_string(),
            expires_at: v["accessTokenExpirationTimestampMs"].as_u64().unwrap_or(0),
        }))
    }

    fn server_time(&self, agent: &ureq::Agent) -> u64 {
        let now = unix_secs();
        let mut offset = self.clock_offset.lock().unwrap();
        if offset.is_none() {
            let server = read_body(
                agent
                    .get(SERVER_TIME_URL)
                    .header("User-Agent", USER_AGENT)
                    .call(),
            )
            .ok()
            .and_then(|b| serde_json::from_str::<Value>(&b).ok())
            .and_then(|v| v["serverTime"].as_i64());
            *offset = Some(server.map_or(0, |s| s - now as i64));
        }
        (now as i64 + offset.unwrap_or(0)).max(0) as u64
    }

    /// Takes the newest secret from the list; keeps the current one if that fails.
    fn refresh_secret(&self, agent: &ureq::Agent) {
        let latest = read_body(
            agent
                .get(SECRETS_URL)
                .header("User-Agent", USER_AGENT)
                .header("Accept", "application/vnd.github+json")
                .call(),
        )
        .ok()
        .and_then(|b| serde_json::from_str::<Value>(&b).ok())
        .and_then(|gist| {
            let content = gist["files"].as_object()?.values().next()?["content"]
                .as_str()?
                .to_string();
            let list: Value = serde_json::from_str(&content).ok()?;
            list.as_array()?
                .iter()
                .filter_map(|n| {
                    Some(Secret {
                        base32: n["s"].as_str()?.to_string(),
                        version: n["v"].as_u64()?,
                    })
                })
                .max_by_key(|s| s.version)
        });
        if let Some(secret) = latest {
            *self.secret.lock().unwrap() = secret;
        }
    }
}

pub fn unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn unix_secs() -> u64 {
    unix_millis() / 1000
}

/// RFC 6238: 6 digits, HMAC-SHA1, 30-second steps.
fn totp(key: &[u8], time_secs: u64) -> String {
    let hash = hmac_sha1(key, &(time_secs / 30).to_be_bytes());
    let offset = (hash[19] & 0x0f) as usize;
    let code = u32::from_be_bytes([
        hash[offset] & 0x7f,
        hash[offset + 1],
        hash[offset + 2],
        hash[offset + 3],
    ]) % 1_000_000;
    format!("{code:06}")
}

fn hmac_sha1(key: &[u8], message: &[u8]) -> [u8; 20] {
    const BLOCK: usize = 64;
    let mut block = [0u8; BLOCK];
    if key.len() > BLOCK {
        block[..20].copy_from_slice(&Sha1::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha1::new();
    inner.update(block.map(|b| b ^ 0x36));
    inner.update(message);
    let inner = inner.finalize();
    let mut outer = Sha1::new();
    outer.update(block.map(|b| b ^ 0x5c));
    outer.update(inner);
    outer.finalize().into()
}

fn base32_decode(input: &str) -> Vec<u8> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = Vec::new();
    let (mut buffer, mut bits) = (0u32, 0u32);
    for c in input.to_ascii_uppercase().bytes() {
        let Some(value) = ALPHABET.iter().position(|a| *a == c) else {
            continue;
        };
        buffer = (buffer << 5) | value as u32;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totp_matches_rfc_6238() {
        // RFC 6238 appendix B, SHA1 secret "12345678901234567890" (last 6 digits).
        let key = b"12345678901234567890";
        assert_eq!(totp(key, 59), "287082");
        assert_eq!(totp(key, 1_111_111_109), "081804");
        assert_eq!(totp(key, 2_000_000_000), "279037");
    }

    #[test]
    fn decodes_base32() {
        assert_eq!(base32_decode("MZXW6YTBOI======"), b"foobar");
        assert_eq!(
            base32_decode("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"),
            b"12345678901234567890"
        );
    }
}
