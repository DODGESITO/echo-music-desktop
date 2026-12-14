//! Text values in the Windows registry (HKCU and HKCR only).

use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ, RegCloseKey,
    RegDeleteKeyValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
};

pub const CURRENT_USER: HKEY = HKEY_CURRENT_USER;
pub const CLASSES_ROOT: HKEY = HKEY_CLASSES_ROOT;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A text value; `name` "" is the key's default value.
pub fn read(root: HKEY, key: &str, name: &str) -> Option<String> {
    let key = wide(key);
    let name = wide(name);
    let mut buffer = vec![0u16; 1024];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: the strings are NUL-terminated and `size` is the buffer's size in bytes.
    let status = unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != 0 {
        return None;
    }
    let len = (size as usize / 2).min(buffer.len());
    let text = String::from_utf16_lossy(&buffer[..len]);
    let text = text.trim_end_matches('\0').to_string();
    (!text.is_empty()).then_some(text)
}

/// Writes a text value in an existing key. Returns false on failure.
pub fn write(root: HKEY, key: &str, name: &str, value: &str) -> bool {
    let key = wide(key);
    let name = wide(name);
    let data = wide(value);
    let mut handle: HKEY = std::ptr::null_mut();
    // SAFETY: NUL-terminated strings; the key is closed below.
    unsafe {
        if RegOpenKeyExW(root, key.as_ptr(), 0, KEY_SET_VALUE, &mut handle) != 0 {
            return false;
        }
        let status = RegSetValueExW(
            handle,
            name.as_ptr(),
            0,
            REG_SZ,
            data.as_ptr().cast(),
            (data.len() * 2) as u32,
        );
        RegCloseKey(handle);
        status == 0
    }
}

pub fn delete(root: HKEY, key: &str, name: &str) -> bool {
    let key = wide(key);
    let name = wide(name);
    // SAFETY: NUL-terminated strings.
    unsafe { RegDeleteKeyValueW(root, key.as_ptr(), name.as_ptr()) == 0 }
}
