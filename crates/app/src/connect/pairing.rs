//! Pairing codes and who may control this PC (port of the Kotlin `ConnectSecurity`).

use super::protocol::Peer;
use std::time::{Duration, Instant};

pub const LIFETIME: Duration = Duration::from_secs(60);
const MAX_WRONG: u32 = 5;

/// The 6-digit code this PC shows while pairing; the phone types it in. Unlike Android, wrong
/// guesses are limited: after 5 the code is thrown away, so the million codes can't be tried
/// within its minute.
#[derive(Default)]
pub struct HostPairingCode {
    current: Option<Code>,
    wrong: u32,
}

#[derive(Clone, Debug)]
pub struct Code {
    pub peer: Peer,
    pub code: String,
    pub expires: Instant,
}

pub enum Verdict {
    Paired(String),
    Rejected(&'static str),
}

impl HostPairingCode {
    pub fn start(&mut self, peer: Peer) -> Code {
        let code = Code {
            peer,
            code: format!("{:06}", 100_000 + random_u64() % 900_000),
            expires: Instant::now() + LIFETIME,
        };
        self.current = Some(code.clone());
        self.wrong = 0;
        code
    }

    pub fn current(&self) -> Option<&Code> {
        self.current.as_ref()
    }

    pub fn cancel(&mut self) {
        self.current = None;
        self.wrong = 0;
    }

    pub fn verify(&mut self, device_id: &str, code: &str) -> Verdict {
        let Some(session) = self
            .current
            .as_ref()
            .filter(|c| Instant::now() <= c.expires)
        else {
            return Verdict::Rejected("Code expired. Check Echo Music on the PC for the new code.");
        };
        // Only the device this PC chose to pair with may answer.
        if !device_id.is_empty() && device_id != session.peer.id {
            return Verdict::Rejected("This PC is pairing with another device.");
        }
        if code.trim() != session.code {
            self.wrong += 1;
            if self.wrong >= MAX_WRONG {
                self.cancel();
                return Verdict::Rejected("Too many wrong codes. Start pairing again on the PC.");
            }
            return Verdict::Rejected("Incorrect 6-digit code.");
        }
        self.cancel();
        Verdict::Paired(format!("{:016x}{:016x}", random_u64(), random_u64()))
    }
}

/// Random enough for a one-minute code and a token: the OS random generator.
fn random_u64() -> u64 {
    let mut bytes = [0u8; 8];
    if getrandom(&mut bytes) {
        return u64::from_le_bytes(bytes);
    }
    use std::hash::{BuildHasher, RandomState};
    RandomState::new().hash_one(Instant::now())
}

#[cfg(windows)]
fn getrandom(bytes: &mut [u8]) -> bool {
    use windows_sys::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };
    // SAFETY: the buffer is valid for its length.
    unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        ) == 0
    }
}

#[cfg(not(windows))]
fn getrandom(_: &mut [u8]) -> bool {
    false
}

/// "/192.168.1.5", "::ffff:192.168.1.5" and "192.168.1.5" are the same address.
pub fn normalize(address: &str) -> String {
    let a = address.trim().trim_start_matches('/');
    let a = a.split('%').next().unwrap_or("").to_lowercase();
    a.strip_prefix("::ffff:").map(String::from).unwrap_or(a)
}

/// Android's Echo Connect sends no token, so what tells the paired phone apart is its address on
/// the local network. Others only get pairing and a public state.
pub fn is_from_paired_peer(remote: &str, paired_host: Option<&str>) -> bool {
    match paired_host {
        Some(host) if !remote.is_empty() && !host.is_empty() => {
            normalize(remote) == normalize(host)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phone() -> Peer {
        Peer {
            id: "phone".into(),
            name: "Celular".into(),
            platform: "android".into(),
            host: "192.168.1.5".into(),
            port: 45870,
        }
    }

    #[test]
    fn five_wrong_codes_throw_the_code_away() {
        let mut host = HostPairingCode::default();
        let code = host.start(phone()).code;
        assert_eq!(code.len(), 6);
        for _ in 0..4 {
            assert!(matches!(
                host.verify("phone", "000000x"),
                Verdict::Rejected(_)
            ));
        }
        assert!(host.current().is_some());
        assert!(matches!(
            host.verify("phone", "000000x"),
            Verdict::Rejected(_)
        ));
        assert!(host.current().is_none());
        assert!(matches!(host.verify("phone", &code), Verdict::Rejected(_)));
    }

    #[test]
    fn only_the_chosen_phone_pairs() {
        let mut host = HostPairingCode::default();
        let code = host.start(phone()).code;
        assert!(matches!(host.verify("other", &code), Verdict::Rejected(_)));
        match host.verify("phone", &code) {
            Verdict::Paired(token) => assert_eq!(token.len(), 32),
            Verdict::Rejected(e) => panic!("{e}"),
        }
    }

    #[test]
    fn addresses_match_in_any_form() {
        assert!(is_from_paired_peer(
            "::ffff:192.168.1.5",
            Some("/192.168.1.5")
        ));
        assert!(!is_from_paired_peer("192.168.1.6", Some("192.168.1.5")));
        assert!(!is_from_paired_peer("192.168.1.5", None));
    }
}
