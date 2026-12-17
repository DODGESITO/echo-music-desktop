//! "Iniciar sesión con Google": opens Google's sign-in page in a window of the default browser
//! (Chrome, Edge or another Chromium browser) with its own profile. When the user closes that
//! window, the profile is opened again without a window and its music.youtube.com cookies are
//! read through the browser's local DevTools port.
//!
//! Google refuses to sign in a browser that is being driven over DevTools ("this browser may
//! not be secure"), so DevTools is only switched on after the sign-in window is closed.
//!
//! The user types their password only in Google's own page; this code never sees it. The
//! browser keeps its own profile in `~/.echomusic/browser_auth_profile`, deleted on logout.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// A site to sign in to and how to tell the user is signed in.
pub struct Site {
    login_url: &'static str,
    /// Cookies are read for these pages; the first is opened to read them.
    cookie_urls: &'static [&'static str],
    /// Signed in once any of these cookies exists.
    logged_in: &'static [&'static str],
    /// Hosts (and their subdomains) whose page we may read the cookies from.
    domains: &'static [&'static str],
    /// Name shown in "espera a ver … antes de cerrarla".
    name: &'static str,
    /// Added to errors: the other way to sign in, if there is one.
    other_way: &'static str,
}

pub const YOUTUBE: Site = Site {
    login_url: "https://accounts.google.com/ServiceLogin?continue=https%3A%2F%2Fmusic.youtube.com",
    cookie_urls: &["https://music.youtube.com", "https://youtube.com"],
    logged_in: &["LOGIN_INFO", "SAPISID", "SID"],
    domains: &["google.com", "youtube.com"],
    name: "YouTube Music",
    other_way: " o usa la opción de la cookie",
};

pub const SPOTIFY: Site = Site {
    login_url: "https://accounts.spotify.com/login?continue=https%3A%2F%2Fopen.spotify.com%2F",
    cookie_urls: &[
        "https://open.spotify.com",
        "https://accounts.spotify.com",
        "https://www.spotify.com",
    ],
    logged_in: &["sp_dc"],
    domains: &["spotify.com"],
    name: "Spotify",
    other_way: "",
};
/// How long the sign-in window may stay open.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// How long reading the cookies afterwards may take.
const READ_TIMEOUT: Duration = Duration::from_secs(25);
const POLL: Duration = Duration::from_millis(500);
/// Chromium browsers that understand the flags used here.
const CHROMIUM: [&str; 6] = [
    "chrome.exe",
    "msedge.exe",
    "brave.exe",
    "vivaldi.exe",
    "chromium.exe",
    "thorium.exe",
];

pub enum Outcome {
    /// The `Cookie` header for the site.
    Cookie(String),
    Failed(String),
    Cancelled,
}

/// A sign-in window in progress. Dropping it does not stop it; call [`Login::cancel`].
pub struct Login {
    cancelled: Arc<AtomicBool>,
}

impl Login {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }
}

/// The default browser if it is Chromium-based, else Chrome, else Edge.
pub fn browser_path() -> Option<PathBuf> {
    if let Some(default) = default_browser().filter(|p| is_chromium(p) && p.is_file()) {
        return Some(default);
    }
    let program_files = [
        std::env::var_os("ProgramFiles"),
        std::env::var_os("ProgramFiles(x86)"),
        std::env::var_os("LOCALAPPDATA"),
    ];
    let relative = [
        "Google/Chrome/Application/chrome.exe",
        "Microsoft/Edge/Application/msedge.exe",
    ];
    relative.iter().find_map(|rel| {
        program_files
            .iter()
            .flatten()
            .map(|base| Path::new(base).join(rel))
            .find(|p| p.is_file())
    })
}

fn is_chromium(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| CHROMIUM.iter().any(|c| n.eq_ignore_ascii_case(c)))
}

/// Program that opens https links, from the user's choice in Windows settings.
#[cfg(windows)]
fn default_browser() -> Option<PathBuf> {
    use crate::desktop::registry;
    let prog_id = registry::read(
        registry::CURRENT_USER,
        r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice",
        "ProgId",
    )?;
    let command = registry::read(
        registry::CLASSES_ROOT,
        &format!(r"{prog_id}\shell\open\command"),
        "",
    )?;
    command_program(&command)
}

#[cfg(not(windows))]
fn default_browser() -> Option<PathBuf> {
    None
}

/// `"C:\...\chrome.exe" --single-argument %1` → `C:\...\chrome.exe`.
fn command_program(command: &str) -> Option<PathBuf> {
    let command = command.trim();
    let program = match command.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => command.split(' ').next()?,
    };
    (!program.is_empty()).then(|| PathBuf::from(program))
}

/// Opens the sign-in window and calls `done` (on a worker thread) when it finishes.
pub fn start(
    site: &'static Site,
    profile_dir: PathBuf,
    done: impl FnOnce(Outcome) + Send + 'static,
) -> Login {
    let cancelled = Arc::new(AtomicBool::new(false));
    let flag = cancelled.clone();
    thread::spawn(move || {
        let outcome = run(site, &profile_dir, &flag);
        done(outcome);
    });
    Login { cancelled }
}

fn run(site: &Site, profile_dir: &Path, cancelled: &AtomicBool) -> Outcome {
    let Some(browser) = browser_path() else {
        return Outcome::Failed(format!(
            "No se encontró Chrome, Edge ni otro navegador compatible{}.",
            site.other_way
        ));
    };
    // Fresh profile each time: one left by another browser (Edge, then Chrome) can fail to open.
    let _ = std::fs::remove_dir_all(profile_dir);
    if let Err(e) = std::fs::create_dir_all(profile_dir) {
        return Outcome::Failed(format!("No se pudo preparar el navegador: {e}"));
    }

    // 1. A normal window (no DevTools) where the user signs in, until they close it.
    let mut window = match Command::new(&browser)
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg(format!("--app={}", site.login_url))
        .spawn()
    {
        Ok(child) => child,
        Err(e) => return Outcome::Failed(format!("No se pudo abrir el navegador: {e}")),
    };
    let started = Instant::now();
    loop {
        thread::sleep(POLL);
        if cancelled.load(Ordering::SeqCst) {
            let _ = window.kill();
            return Outcome::Cancelled;
        }
        if matches!(window.try_wait(), Ok(Some(_))) {
            break;
        }
        if started.elapsed() > SIGN_IN_TIMEOUT {
            let _ = window.kill();
            return Outcome::Failed("Se acabó el tiempo de espera. Intenta de nuevo.".into());
        }
    }

    // 2. The same profile without a window, with DevTools on, just to read the cookies.
    // Port 0: the browser picks a free port and writes it here, so no fixed, guessable port.
    let port_file = profile_dir.join("DevToolsActivePort");
    let _ = std::fs::remove_file(&port_file);
    let mut reader = match Command::new(&browser)
        .arg("--headless=new")
        .arg("--remote-debugging-port=0")
        .arg("--remote-debugging-address=127.0.0.1")
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--mute-audio")
        .arg(site.cookie_urls[0])
        .spawn()
    {
        Ok(child) => child,
        Err(e) => return Outcome::Failed(format!("No se pudo abrir el navegador: {e}")),
    };
    let outcome = read_saved_cookie(site, &mut reader, &port_file, cancelled);
    let _ = reader.kill();
    let _ = reader.wait();
    outcome
}

fn read_saved_cookie(
    site: &Site,
    child: &mut Child,
    port_file: &Path,
    cancelled: &AtomicBool,
) -> Outcome {
    let started = Instant::now();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(3)))
        .build()
        .into();
    let mut signed_out = false;
    while started.elapsed() < READ_TIMEOUT {
        thread::sleep(POLL);
        if cancelled.load(Ordering::SeqCst) {
            return Outcome::Cancelled;
        }
        if matches!(child.try_wait(), Ok(Some(_))) {
            break;
        }
        let Some(port) = read_port(port_file) else {
            continue;
        };
        let Some(socket_url) = login_page_socket(site, &agent, port) else {
            continue;
        };
        let Some(cookies) = read_cookies(site, &socket_url) else {
            continue;
        };
        if cookies
            .iter()
            .any(|(name, _)| site.logged_in.contains(&name.as_str()))
        {
            let header = cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; ");
            return Outcome::Cookie(header);
        }
        signed_out = true;
        // The page may still be loading; give it a few more tries.
        if started.elapsed() > Duration::from_secs(8) {
            break;
        }
    }
    Outcome::Failed(if signed_out {
        format!(
            "No se completó el inicio de sesión en la ventana. Intenta de nuevo y espera a ver {} antes de cerrarla.",
            site.name
        )
    } else {
        format!(
            "No se pudo leer la sesión del navegador. Intenta de nuevo{}.",
            site.other_way
        )
    })
}

/// First line of `DevToolsActivePort` is the port the browser chose.
fn read_port(file: &Path) -> Option<u16> {
    let text = std::fs::read_to_string(file).ok()?;
    text.lines().next()?.trim().parse().ok().filter(|p| *p > 0)
}

/// DevTools socket of the site's page we opened (never another page or host).
fn login_page_socket(site: &Site, agent: &ureq::Agent, port: u16) -> Option<String> {
    let text = agent
        .get(format!("http://127.0.0.1:{port}/json"))
        .call()
        .ok()?
        .body_mut()
        .read_to_string()
        .ok()?;
    let pages: Value = serde_json::from_str(&text).ok()?;
    pick_login_page(site, &pages, port)
}

fn pick_login_page(site: &Site, pages: &Value, port: u16) -> Option<String> {
    pages.as_array()?.iter().find_map(|page| {
        let url = page["url"].as_str()?;
        let socket = page["webSocketDebuggerUrl"].as_str()?;
        (page["type"] == "page"
            && is_site_host(site, host_of(url))
            && socket.starts_with(&format!("ws://127.0.0.1:{port}/")))
        .then(|| socket.to_string())
    })
}

fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    host.rsplit_once('@')
        .map_or(host, |(_, h)| h)
        .split(':')
        .next()
        .unwrap_or("")
}

fn is_site_host(site: &Site, host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    site.domains
        .iter()
        .any(|d| h == *d || h.ends_with(&format!(".{d}")))
}

/// Asks the page for the site's cookies with `Network.getCookies`.
fn read_cookies(site: &Site, socket_url: &str) -> Option<Vec<(String, String)>> {
    let (mut socket, _) = tungstenite::connect(socket_url).ok()?;
    if let tungstenite::stream::MaybeTlsStream::Plain(stream) = socket.get_ref() {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    }
    let request =
        json!({ "id": 1, "method": "Network.getCookies", "params": { "urls": site.cookie_urls } });
    socket
        .send(tungstenite::Message::text(request.to_string()))
        .ok()?;
    let mut answer = None;
    for _ in 0..20 {
        match socket.read() {
            Ok(tungstenite::Message::Text(text)) => {
                let value: Value = serde_json::from_str(text.as_str()).ok()?;
                if value["id"] == 1 {
                    answer = Some(value);
                    break;
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    let _ = socket.close(None);
    let cookies = answer?["result"]["cookies"]
        .as_array()?
        .iter()
        .filter_map(|c| {
            let name = c["name"].as_str().filter(|s| !s.is_empty())?;
            let value = c["value"].as_str().filter(|s| !s.is_empty())?;
            Some((name.to_string(), value.to_string()))
        })
        .collect();
    Some(cookies)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_program_of_a_command() {
        assert_eq!(
            command_program(
                r#""C:\Program Files\Google\Chrome\Application\chrome.exe" --single-argument %1"#
            ),
            Some(PathBuf::from(
                r"C:\Program Files\Google\Chrome\Application\chrome.exe"
            ))
        );
        assert_eq!(
            command_program(r"C:\Brave\brave.exe %1"),
            Some(PathBuf::from(r"C:\Brave\brave.exe"))
        );
        assert!(is_chromium(Path::new(r"C:\x\MSEDGE.EXE")));
        assert!(!is_chromium(Path::new(r"C:\x\firefox.exe")));
    }

    #[test]
    fn only_talks_to_the_google_page_on_our_port() {
        let pages = json!([
            { "type": "page", "url": "https://evil.example/google.com", "webSocketDebuggerUrl": "ws://127.0.0.1:9000/devtools/page/A" },
            { "type": "page", "url": "https://accounts.google.com.evil.example/", "webSocketDebuggerUrl": "ws://127.0.0.1:9000/devtools/page/B" },
            { "type": "page", "url": "https://music.youtube.com/", "webSocketDebuggerUrl": "ws://10.0.0.5:9000/devtools/page/C" },
            { "type": "page", "url": "https://accounts.google.com/signin", "webSocketDebuggerUrl": "ws://127.0.0.1:9000/devtools/page/D" }
        ]);
        assert_eq!(
            pick_login_page(&YOUTUBE, &pages, 9000).as_deref(),
            Some("ws://127.0.0.1:9000/devtools/page/D")
        );
        assert!(pick_login_page(&YOUTUBE, &pages, 9001).is_none());
        assert!(pick_login_page(&SPOTIFY, &pages, 9000).is_none());
        assert!(is_site_host(&YOUTUBE, "music.youtube.com"));
        assert!(!is_site_host(&YOUTUBE, "notyoutube.com"));
        assert!(is_site_host(&SPOTIFY, "accounts.spotify.com"));
        assert!(!is_site_host(&SPOTIFY, "spotify.com.evil.example"));
        assert_eq!(
            host_of("https://user@accounts.google.com:443/x"),
            "accounts.google.com"
        );
    }
}
