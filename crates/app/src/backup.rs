//! "Copia de seguridad" in Ajustes: saves and restores the data files as a .zip.

use crate::{App, AppWindow, desktop, later, show_toast, with_app};
use slint::ComponentHandle;
use std::path::PathBuf;
use std::thread;

pub fn export(_: &mut App, ui: &AppWindow) {
    let owner = desktop::hwnd(ui.window());
    let name = format!("echo-music-copia-{}.zip", crate::scrobble::date_days_ago(0));
    thread::spawn(move || {
        let Some(target) = desktop::folder::save_zip(owner, "Guardar copia de seguridad", &name)
        else {
            return;
        };
        later(move |app, ui| {
            save_prefs_now(app);
            match store::backup::export(&app.dir, &target) {
                Ok(files) => show_toast(
                    ui,
                    format!(
                        "Copia guardada ({} archivos) en {}.",
                        files.len(),
                        target.display()
                    ),
                ),
                Err(e) => show_toast(ui, format!("No se pudo crear la copia: {e}")),
            }
        });
    });
}

pub fn import(_: &mut App, ui: &AppWindow) {
    let owner = desktop::hwnd(ui.window());
    thread::spawn(move || {
        if let Some(source) = desktop::folder::open_zip(owner, "Restaurar copia de seguridad") {
            later(move |app, ui| restore(app, ui, source));
        }
    });
}

fn save_prefs_now(app: &mut App) {
    if let Err(e) = app.prefs.save() {
        log::warn!("preferences: {e}");
    }
    app.prefs_dirty = false;
}

fn restore(app: &mut App, ui: &AppWindow, source: PathBuf) {
    // Keeps this PC's window size and keys, which the restore merges in.
    save_prefs_now(app);
    match store::backup::import(&app.dir, &source) {
        Ok(files) => {
            reload(app);
            show_toast(
                ui,
                format!(
                    "Copia restaurada ({} archivos). Algunos ajustes se aplican al reiniciar.",
                    files.len()
                ),
            );
            // After this callback: these take the app again.
            slint::Timer::single_shot(std::time::Duration::ZERO, || {
                with_app(crate::sound::init);
                with_app(|app, ui| {
                    crate::scrobble::show_settings(app, ui);
                    crate::blocks::show_settings(app, ui);
                    crate::show_library(app, ui);
                });
            });
        }
        Err(e) => show_toast(ui, format!("No se pudo restaurar: {e}")),
    }
}

/// Reads the restored files again, so nothing older is written over them.
fn reload(app: &mut App) {
    let dir = app.dir.clone();
    match store::Preferences::load(&dir) {
        Ok(prefs) => app.prefs = prefs,
        Err(e) => log::warn!("preferences: {e}"),
    }
    app.scrobble_settings = app.prefs.scrobble();
    app.library = store::Library::load(&dir)
        .map_err(|e| log::warn!("library: {e}"))
        .ok();
    app.playlists = store::Playlists::load(&dir)
        .map_err(|e| log::warn!("playlists: {e}"))
        .ok();
    app.stats = store::Stats::load(&dir)
        .map_err(|e| log::warn!("stats: {e}"))
        .ok();
    app.blocks = store::ContentBlocks::load(&dir)
        .map_err(|e| log::warn!("blocked: {e}"))
        .ok();
}
