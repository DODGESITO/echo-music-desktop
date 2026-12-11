//! "Iniciar sesión con Google": opens Google's sign-in page in its own Edge/Chrome window and,
//! once the user has signed in there, reads the music.youtube.com cookies from that window
//! through the browser's local DevTools port. Port of the Kotlin `EdgeAuthService`.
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

const LOGIN_URL: &str =
    "https://accounts.google.com/ServiceLogin?continue=https%3A%2F%2Fmusic.youtube.com";
const COOKIE_URLS: [&str; 2] = ["https://music.youtube.com", "https://youtube.com"];
/// Signed in once any of these exists for YouTube.
const LOGGED_IN_COOKIES: [&str; 3] = ["LOGIN_INFO", "SAPISID", "SID"];
const TIMEOUT: Duration = Duration::from_secs(180);
const POLL: Duration = Duration::from_millis(1200);

pub enum Outcome {
    /// The `Cookie` header for music.youtube.com.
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

pub fn browser_path() -> Option<PathBuf> {
    let program_files = [
        std::env::var_os("ProgramFiles(x86)"),
        std::env::var_os("ProgramFiles"),
        std::env::var_os("LOCALAPPDATA"),
    ];
    let relative = [
        "Microsoft/Edge/Application/msedge.exe",
        "Google/Chrome/Application/chrome.exe",
    ];
    relative.iter().find_map(|rel| {
        program_files
            .iter()
            .flatten()
            .map(|base| Path::new(base).join(rel))
            .find(|p| p.is_file())
    })
}

/// Opens the sign-in window and calls `done` (on a worker thread) when it finishes.
pub fn start(profile_dir: PathBuf, done: impl FnOnce(Outcome) + Send + 'static) -> Login {
    let cancelled = Arc::new(AtomicBool::new(false));
    let flag = cancelled.clone();
    thread::spawn(move || {
        let outcome = run(&profile_dir, &flag);
        done(outcome);
    });
    Login { cancelled }
}

fn run(profile_dir: &Path, cancelled: &AtomicBool) -> Outcome {
    let Some(browser) = browser_path() else {
        return Outcome::Failed("No se encontró Microsoft Edge ni Google Chrome.".into());
    };
    if let Err(e) = std::fs::create_dir_all(profile_dir) {
        return Outcome::Failed(format!("No se pudo preparar el navegador: {e}"));
    }
    // Port 0: the browser picks a free port and writes it here, so no fixed, guessable port.
    let port_file = profile_dir.join("DevToolsActivePort");
    let _ = std::fs::remove_file(&port_file);
    let mut child = match Command::new(&browser)
        .arg("--remote-debugging-port=0")
        .arg("--remote-debugging-address=127.0.0.1")
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg(format!("--app={LOGIN_URL}"))
        .spawn()
    {
        Ok(child) => child,
        Err(e) => return Outcome::Failed(format!("No se pudo abrir el navegador: {e}")),
    };
    let outcome = wait_for_cookie(&mut child, &port_file, cancelled);
    let _ = child.kill();
    outcome
}

fn wait_for_cookie(child: &mut Child, port_file: &Path, cancelled: &AtomicBool) -> Outcome {
    let started = Instant::now();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(3)))
        .build()
        .into();
    while started.elapsed() < TIMEOUT {
        thread::sleep(POLL);
        if cancelled.load(Ordering::SeqCst) {
            return Outcome::Cancelled;
        }
        if matches!(child.try_wait(), Ok(Some(_))) {
            return Outcome::Failed(
                "Se cerró la ventana del navegador antes de terminar de iniciar sesión.".into(),
            );
        }
        let Some(port) = read_port(port_file) else {
            continue;
        };
        let Some(socket_url) = login_page_socket(&agent, port) else {
            continue;
        };
        if let Some(cookies) = read_cookies(&socket_url)
            && cookies
                .iter()
                .any(|(name, _)| LOGGED_IN_COOKIES.contains(&name.as_str()))
        {
            let header = cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; ");
            return Outcome::Cookie(header);
        }
    }
    Outcome::Failed("Se acabó el tiempo de espera. Intenta de nuevo.".into())
}

/// First line of `DevToolsActivePort` is the port the browser chose.
fn read_port(file: &Path) -> Option<u16> {
    let text = std::fs::read_to_string(file).ok()?;
    text.lines().next()?.trim().parse().ok().filter(|p| *p > 0)
}

/// DevTools socket of the Google/YouTube page we opened (never another page or host).
fn login_page_socket(agent: &ureq::Agent, port: u16) -> Option<String> {
    let text = agent
        .get(format!("http://127.0.0.1:{port}/json"))
        .call()
        .ok()?
        .body_mut()
        .read_to_string()
        .ok()?;
    let pages: Value = serde_json::from_str(&text).ok()?;
    pick_login_page(&pages, port)
}

fn pick_login_page(pages: &Value, port: u16) -> Option<String> {
    pages.as_array()?.iter().find_map(|page| {
        let url = page["url"].as_str()?;
        let socket = page["webSocketDebuggerUrl"].as_str()?;
        (page["type"] == "page"
            && is_google_host(host_of(url))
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

fn is_google_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    ["google.com", "youtube.com"]
        .iter()
        .any(|d| h == *d || h.ends_with(&format!(".{d}")))
}

/// Asks the page for its YouTube cookies with `Network.getCookies`.
fn read_cookies(socket_url: &str) -> Option<Vec<(String, String)>> {
    let (mut socket, _) = tungstenite::connect(socket_url).ok()?;
    if let tungstenite::stream::MaybeTlsStream::Plain(stream) = socket.get_ref() {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    }
    let request =
        json!({ "id": 1, "method": "Network.getCookies", "params": { "urls": COOKIE_URLS } });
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
    fn only_talks_to_the_google_page_on_our_port() {
        let pages = json!([
            { "type": "page", "url": "https://evil.example/google.com", "webSocketDebuggerUrl": "ws://127.0.0.1:9000/devtools/page/A" },
            { "type": "page", "url": "https://accounts.google.com.evil.example/", "webSocketDebuggerUrl": "ws://127.0.0.1:9000/devtools/page/B" },
            { "type": "page", "url": "https://music.youtube.com/", "webSocketDebuggerUrl": "ws://10.0.0.5:9000/devtools/page/C" },
            { "type": "page", "url": "https://accounts.google.com/signin", "webSocketDebuggerUrl": "ws://127.0.0.1:9000/devtools/page/D" }
        ]);
        assert_eq!(
            pick_login_page(&pages, 9000).as_deref(),
            Some("ws://127.0.0.1:9000/devtools/page/D")
        );
        assert!(pick_login_page(&pages, 9001).is_none());
        assert!(is_google_host("music.youtube.com"));
        assert!(!is_google_host("notyoutube.com"));
        assert_eq!(
            host_of("https://user@accounts.google.com:443/x"),
            "accounts.google.com"
        );
    }
}
