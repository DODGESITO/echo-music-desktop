//! Secrets at rest (the YouTube cookie, API keys), encrypted with Windows DPAPI exactly like the
//! Kotlin `SecretProtector`: only the same Windows user on the same PC can read them back.
//! Stored as `dpapi:` + base64. Values without the prefix (older files) are read as they are.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

const PREFIX: &str = "dpapi:";
const ENTROPY: &[u8] = b"EchoMusicDesktop/v1";

pub fn is_protected(value: &str) -> bool {
    value.starts_with(PREFIX)
}

/// Encrypts `plain`. Empty stays empty.
pub fn protect(plain: &str) -> Result<String, String> {
    if plain.is_empty() {
        return Ok(String::new());
    }
    let encrypted = dpapi::protect(plain.as_bytes())?;
    Ok(format!("{PREFIX}{}", STANDARD.encode(encrypted)))
}

/// Decrypts a value written by [`protect`] (or by the Kotlin app).
pub fn unprotect(stored: &str) -> Result<String, String> {
    let Some(encoded) = stored.strip_prefix(PREFIX) else {
        return Ok(stored.to_string());
    };
    let blob = STANDARD.decode(encoded).map_err(|e| e.to_string())?;
    let plain = dpapi::unprotect(&blob)?;
    String::from_utf8(plain).map_err(|e| e.to_string())
}

#[cfg(windows)]
mod dpapi {
    use super::ENTROPY;
    use std::ptr;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CryptProtectData, CryptUnprotectData,
    };

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr() as *mut u8,
        }
    }

    /// Copies the output blob and frees Windows' buffer.
    unsafe fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        // SAFETY: on success Windows hands back `cbData` bytes at `pbData`, freed with LocalFree.
        unsafe {
            let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData.cast());
            bytes
        }
    }

    pub fn protect(data: &[u8]) -> Result<Vec<u8>, String> {
        let (input, entropy) = (blob(data), blob(ENTROPY));
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };
        // SAFETY: all pointers are valid for the call; `out` is filled by Windows.
        let ok = unsafe {
            CryptProtectData(
                &input,
                ptr::null(),
                &entropy,
                ptr::null(),
                ptr::null(),
                0,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(format!(
                "DPAPI protect failed ({})",
                std::io::Error::last_os_error()
            ));
        }
        Ok(unsafe { take(out) })
    }

    pub fn unprotect(data: &[u8]) -> Result<Vec<u8>, String> {
        let (input, entropy) = (blob(data), blob(ENTROPY));
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };
        // SAFETY: as in `protect`.
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                &entropy,
                ptr::null(),
                ptr::null(),
                0,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(format!(
                "DPAPI unprotect failed ({})",
                std::io::Error::last_os_error()
            ));
        }
        Ok(unsafe { take(out) })
    }
}

#[cfg(not(windows))]
mod dpapi {
    pub fn protect(_: &[u8]) -> Result<Vec<u8>, String> {
        Err("secrets can only be stored on Windows".into())
    }
    pub fn unprotect(_: &[u8]) -> Result<Vec<u8>, String> {
        Err("secrets can only be read on Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_plain_passthrough() {
        let stored = protect("SAPISID=abc; SID=def").unwrap();
        assert!(is_protected(&stored));
        assert!(!stored.contains("abc"));
        assert_eq!(unprotect(&stored).unwrap(), "SAPISID=abc; SID=def");
        assert_eq!(unprotect("plain").unwrap(), "plain");
        assert_eq!(protect("").unwrap(), "");
    }
}
