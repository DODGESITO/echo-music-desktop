//! "Iniciar con Windows": a value under HKCU\...\Run pointing at the installed program (per
//! user, no admin). Same value name as the Kotlin version, so an update keeps the choice.

#[cfg(windows)]
use super::registry;

#[cfg(windows)]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const VALUE: &str = "EchoMusic";
pub const MINIMIZED_ARG: &str = "--minimized";

/// Only an installed copy has a stable program path to register.
pub fn is_supported() -> bool {
    cfg!(windows) && super::is_installed()
}

fn command(exe: &str, minimized: bool) -> String {
    if minimized {
        format!("\"{exe}\" {MINIMIZED_ARG}")
    } else {
        format!("\"{exe}\"")
    }
}

#[cfg(windows)]
pub fn is_enabled() -> bool {
    registry::read(registry::CURRENT_USER, RUN_KEY, VALUE).is_some()
}

#[cfg(not(windows))]
pub fn is_enabled() -> bool {
    false
}

/// Returns false when it could not be changed.
#[cfg(windows)]
pub fn set_enabled(enabled: bool, minimized: bool) -> bool {
    if !enabled {
        return !is_enabled() || registry::delete(registry::CURRENT_USER, RUN_KEY, VALUE);
    }
    if !is_supported() {
        return false;
    }
    let Some(exe) = std::env::current_exe().ok() else {
        return false;
    };
    registry::write(
        registry::CURRENT_USER,
        RUN_KEY,
        VALUE,
        &command(&exe.to_string_lossy(), minimized),
    )
}

#[cfg(not(windows))]
pub fn set_enabled(_enabled: bool, _minimized: bool) -> bool {
    false
}

/// Keeps the registered command right if the program moved or "start minimized" changed.
pub fn refresh(minimized: bool) {
    if is_supported() && is_enabled() {
        set_enabled(true, minimized);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn command_quotes_the_path() {
        assert_eq!(
            super::command(r"C:\Program Files\Echo Music\EchoMusic.exe", true),
            r#""C:\Program Files\Echo Music\EchoMusic.exe" --minimized"#
        );
    }
}
