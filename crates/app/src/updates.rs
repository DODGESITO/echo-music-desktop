//! Automatic updates (Ajustes → Acerca de): the installed copy looks for a newer release
//! shortly after it opens and then every few hours, downloads and checks its installer, and
//! installs it when Echo Music closes, or by itself after a while hidden in the tray with
//! nothing playing. Same behavior and files as the Kotlin version.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use slint::ComponentHandle;
use store::Flag;
use updater::{Release, Updates};

use crate::{App, AppWindow, later, show_toast};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const FIRST_CHECK: Duration = Duration::from_secs(20);
const EVERY: Duration = Duration::from_secs(3 * 60 * 60);
/// Hidden in the tray this long with nothing playing: a ready update installs by itself.
const IDLE_INSTALL: Duration = Duration::from_secs(5 * 60);

#[derive(Default)]
pub struct State {
    checking: bool,
    downloading: bool,
    available: Option<Release>,
    /// Version downloaded and verified, installed at exit.
    ready: Option<String>,
    hidden_since: Option<Instant>,
    restart: bool,
    /// The release announced in the main window's card (Kotlin's UpdateBanner) until dismissed.
    banner: Option<Release>,
}

fn exe() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

fn can_auto_install() -> bool {
    exe().is_some_and(|e| Updates::can_auto_install(&e))
}

/// A verified update downloaded earlier (Echo Music was not closed normally, or the PC shut
/// down): installs it before opening the window. True when Echo Music must exit now.
pub fn install_pending_on_start(prefs: &store::Preferences, minimized: bool) -> bool {
    if !prefs.flag(Flag::AutoInstallUpdates) || !can_auto_install() {
        return false;
    }
    let (Some(msi), Some(exe)) = (Updates::default().pending_installer(VERSION), exe()) else {
        return false;
    };
    Updates::default().install_after_exit(&msi, &exe, minimized)
}

pub fn init(app: &mut App, ui: &AppWindow) {
    let updates = Updates::default();
    if let Some((version, code)) = updates.take_last_outcome(VERSION) {
        show_toast(
            ui,
            match code {
                0 => format!("Echo Music se actualizó a la versión {version}"),
                3010 => format!("La versión {version} termina de instalarse al reiniciar Windows"),
                _ => format!(
                    "No se pudo instalar la versión {version}: {}",
                    updater::describe(code)
                ),
            },
        );
    }
    ui.set_upd_version(VERSION.into());
    ui.set_upd_can_auto(can_auto_install());
    show_settings(app, ui);
    show_failure(ui, &updates);
    if let Some(f) = updates.last_failure(VERSION) {
        set_message(
            ui,
            format!(
                "La versión {} no se pudo instalar sola ({}). Pulsa \"Buscar ahora\" para reintentar.",
                f.version,
                updater::describe(f.code)
            ),
        );
    }
    // Copies run from a build folder never check, so they do not touch the installed app's
    // update files. ECHO_MUSIC_UPDATE_FEED (tests) checks anyway.
    if !crate::desktop::is_installed() && std::env::var_os("ECHO_MUSIC_UPDATE_FEED").is_none() {
        return;
    }
    std::thread::spawn(|| {
        std::thread::sleep(FIRST_CHECK);
        let mut next = Instant::now();
        loop {
            if Instant::now() >= next {
                next = Instant::now() + EVERY;
                later(|app, ui| {
                    if app.prefs.flag(Flag::CheckUpdates) && app.update.ready.is_none() {
                        check(app, ui, false);
                    }
                });
            }
            later(idle_install);
            std::thread::sleep(Duration::from_secs(60));
        }
    });
}

pub fn show_settings(app: &App, ui: &AppWindow) {
    ui.set_upd_check(app.prefs.flag(Flag::CheckUpdates));
    ui.set_upd_auto(app.prefs.flag(Flag::AutoInstallUpdates));
}

pub fn options_changed(app: &mut App, ui: &AppWindow) {
    app.prefs.set_flag(Flag::CheckUpdates, ui.get_upd_check());
    app.prefs
        .set_flag(Flag::AutoInstallUpdates, ui.get_upd_auto());
    app.prefs_dirty = true;
}

/// Kotlin's "No se pudo instalar la versión X" row in Ajustes, with "Ver registro".
fn show_failure(ui: &AppWindow, updates: &Updates) {
    let Some(f) = updates.last_failure(VERSION) else {
        ui.set_upd_fail_title("".into());
        return;
    };
    let mut reason = updater::describe(f.code);
    if let Some(first) = reason.get(..1) {
        reason = first.to_uppercase() + &reason[1..];
    }
    ui.set_upd_fail_title(format!("No se pudo instalar la versión {}", f.version).into());
    ui.set_upd_fail_desc(
        format!(
            "{reason} (código {}), {}.",
            f.code,
            crate::scrobble::local_day_time(f.at)
        )
        .into(),
    );
}

/// "Ver registro": the folder with install.log and history.log.
pub fn open_folder() {
    let updates = Updates::default();
    let _ = std::fs::create_dir_all(updates.folder());
    #[cfg(windows)]
    crate::desktop::native::open_folder(updates.folder());
}

/// GitHub release notes without Markdown marks (Kotlin's `plainNotes`).
fn plain_notes(markdown: &str) -> String {
    markdown
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|line| {
            let mut out = String::new();
            let mut rest = line;
            // "[text](url)" → "text".
            while let Some(open) = rest.find('[') {
                let Some(close) = rest[open..].find("](").map(|i| open + i) else {
                    break;
                };
                let Some(end) = rest[close..].find(')').map(|i| close + i) else {
                    break;
                };
                out.push_str(&rest[..open]);
                out.push_str(&rest[open + 1..close]);
                rest = &rest[end + 1..];
            }
            out.push_str(rest);
            let out = out.replace("**", "").replace('`', "");
            match out.strip_prefix("- ").or_else(|| out.strip_prefix("* ")) {
                Some(item) => format!("• {item}"),
                None => out,
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The card in the main window: "disponible", "Descargando… N%" or "está lista".
fn show_banner(app: &App, ui: &AppWindow) {
    let Some(release) = &app.update.banner else {
        ui.set_upd_banner(false);
        return;
    };
    ui.set_upd_banner(true);
    ui.set_upd_banner_version(release.version.as_str().into());
    ui.set_upd_banner_notes(plain_notes(&release.notes).into());
    ui.set_upd_banner_ready(app.update.ready.as_deref() == Some(release.version.as_str()));
}

/// Test hook (ECHO_MUSIC_OPEN=dialog:update): the card for a made-up release, nothing downloaded.
pub fn preview_banner(app: &mut App, ui: &AppWindow) {
    app.update.banner = Some(Release {
        version: "9.9.9".into(),
        url: String::new(),
        notes: "## Novedades\n- **Echo Connect** con el celular\n- Letras más rápidas".into(),
        installer: None,
    });
    show_banner(app, ui);
}

fn set_progress(ui: &AppWindow, percent: i32) {
    ui.set_upd_banner_progress(percent);
}

/// The card's buttons: "download" (opens the page), "later", "skip" and "restart".
pub fn banner_action(app: &mut App, ui: &AppWindow, action: &str) {
    match action {
        "download" => {
            open_page(app);
            app.update.banner = None;
        }
        "skip" => {
            if let Some(r) = app.update.banner.take() {
                app.prefs.set_skipped_update(&r.version);
                app.prefs_dirty = true;
            }
        }
        "restart" => {
            restart_now(app);
            return;
        }
        _ => app.update.banner = None,
    }
    show_banner(app, ui);
}

fn set_message(ui: &AppWindow, text: String) {
    ui.set_upd_message(text.into());
}

/// Looks for a newer release. `manual` ("Buscar ahora") also retries a version whose silent
/// install failed.
pub fn check(app: &mut App, ui: &AppWindow, manual: bool) {
    if app.update.checking || app.update.downloading {
        return;
    }
    app.update.checking = true;
    ui.set_upd_checking(true);
    if manual {
        set_message(ui, "Buscando actualizaciones…".into());
    }
    std::thread::spawn(move || {
        let result = updater::check(&updater::agent(), VERSION);
        later(move |app, ui| {
            app.update.checking = false;
            ui.set_upd_checking(false);
            match result {
                Ok(Some(release)) => found(app, ui, release, manual),
                Ok(None) => {
                    app.update.available = None;
                    ui.set_upd_page(false);
                    if manual {
                        set_message(ui, format!("Tienes la última versión ({VERSION})."));
                    }
                }
                Err(e) => {
                    log::info!("update check: {e}");
                    if manual {
                        set_message(ui, e);
                    }
                }
            }
        });
    });
}

fn found(app: &mut App, ui: &AppWindow, release: Release, manual: bool) {
    let version = release.version.clone();
    set_message(ui, format!("Echo Music {version} está disponible."));
    ui.set_upd_page(!release.url.is_empty());
    let installer = release.installer.clone();
    // Like Kotlin: a version the user skipped is only announced again when asked.
    let announce = manual || version != app.prefs.skipped_update();
    if announce {
        app.update.banner = Some(release.clone());
        show_banner(app, ui);
    }
    app.update.available = Some(release);
    if !announce {
        return;
    }
    let Some(pkg) = installer else {
        set_message(
            ui,
            format!("Echo Music {version} está disponible. Descárgala desde su página."),
        );
        return;
    };
    if !app.prefs.flag(Flag::AutoInstallUpdates) || !can_auto_install() {
        return;
    }
    let updates = Updates::default();
    // A version whose silent install already failed is only retried when asked: otherwise it
    // would be downloaded and retried over and over while Echo Music sits in the tray.
    if !manual
        && updates
            .last_failure(VERSION)
            .is_some_and(|f| f.version == version)
    {
        set_message(
            ui,
            format!(
                "Echo Music {version} no se pudo instalar sola. Pulsa \"Buscar ahora\" para reintentar o descárgala."
            ),
        );
        return;
    }
    if updates.pending_version().as_deref() == Some(version.as_str())
        && updates.pending_installer(VERSION).is_some()
    {
        ready(app, ui, version);
        return;
    }
    app.update.downloading = true;
    set_progress(ui, 0);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let shown = std::cell::Cell::new(-1i32);
        let result = Updates::default().download(&updater::agent(), &version, &pkg, |p| {
            let percent = (p * 100.0) as i32;
            if percent != shown.replace(percent) {
                let (weak, version) = (weak.clone(), version.clone());
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        set_message(
                            &ui,
                            format!("Descargando Echo Music {version}: {percent} %"),
                        );
                        set_progress(&ui, percent);
                    }
                });
            }
        });
        later(move |app, ui| {
            app.update.downloading = false;
            set_progress(ui, -1);
            match result {
                Ok(_) => ready(app, ui, version),
                Err(e) => {
                    log::warn!("update download: {e}");
                    set_message(
                        ui,
                        format!("No se pudo descargar o verificar la versión {version}."),
                    );
                }
            }
        });
    });
}

fn ready(app: &mut App, ui: &AppWindow, version: String) {
    set_message(ui, format!("Echo Music {version} se instalará al cerrar."));
    if app.update.ready.is_none() {
        show_toast(ui, format!("Echo Music {version} se instalará al cerrar"));
    }
    app.update.ready = Some(version);
    ui.set_upd_ready(true);
    show_banner(app, ui);
}

/// "Reiniciar y actualizar": closes, installs and opens again.
pub fn restart_now(app: &mut App) {
    if app.update.ready.is_some() {
        app.update.restart = true;
        slint::quit_event_loop().ok();
    }
}

pub fn open_page(app: &App) {
    if let Some(r) = &app.update.available {
        #[cfg(windows)]
        crate::desktop::native::open_url(&r.url);
    }
}

fn idle_install(app: &mut App, _ui: &AppWindow) {
    if app.desktop.is_window_visible() {
        app.update.hidden_since = None;
        return;
    }
    let since = *app.update.hidden_since.get_or_insert_with(Instant::now);
    if app.update.ready.is_some()
        && app.prefs.flag(Flag::AutoInstallUpdates)
        && app.engine.status().state != audio::PlaybackState::Playing
        && since.elapsed() >= IDLE_INSTALL
    {
        restart_now(app);
    }
}

/// At exit: a downloaded update installs now, while Echo Music is closed, and opens it again.
pub fn on_exit(app: &App) {
    if !(app.update.restart || app.prefs.flag(Flag::AutoInstallUpdates)) || !can_auto_install() {
        return;
    }
    let updates = Updates::default();
    if let (Some(msi), Some(exe)) = (updates.pending_installer(VERSION), exe()) {
        let minimized = !app.desktop.is_window_visible();
        if !updates.install_after_exit(&msi, &exe, minimized) {
            log::warn!("could not start the update helper");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_notes_lose_their_markdown() {
        let notes = "## Novedades\n\n- **Echo Connect** con el [celular](https://x.y)\n* Arreglos en `letras`\nTexto normal";
        assert_eq!(
            plain_notes(notes),
            "• Echo Connect con el celular\n• Arreglos en letras\nTexto normal"
        );
    }
}
