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
    ui.set_upd_version(format!("Echo Music {VERSION}").into());
    ui.set_upd_can_auto(can_auto_install());
    show_settings(app, ui);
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
    app.update.available = Some(release);
    let Some(pkg) = installer else {
        set_message(
            ui,
            format!("Echo Music {version} está disponible. Descárgala desde su página."),
        );
        return;
    };
    if !app.prefs.flag(Flag::AutoInstallUpdates) || !can_auto_install() {
        if !manual {
            show_toast(ui, format!("Echo Music {version} está disponible"));
        }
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
                    }
                });
            }
        });
        later(move |app, ui| {
            app.update.downloading = false;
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
