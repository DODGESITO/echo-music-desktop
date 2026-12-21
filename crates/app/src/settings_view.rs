//! Ajustes rows that have no other home: the playback switches (Automix, glow, skip on error,
//! audio quality, Music Flow), privacy (clearing the histories), storage (library and download
//! folders, visitor session) and "Escuchar juntos". Port of the Kotlin `SettingsScreen` and
//! `PlaybackContentSettings` rows.

use crate::{App, AppWindow, echofind_view, later, show_toast};
use slint::ComponentHandle;
use std::thread;
use store::Flag;

/// Fills the rows (at start and when Ajustes opens).
pub fn show(app: &mut App, ui: &AppWindow) {
    let p = &app.prefs;
    ui.set_pb_automix(app.automix);
    ui.set_pb_glow(app.ambient_glow);
    ui.set_pb_skip_errors(p.flag(Flag::AutoSkipOnError));
    ui.set_pb_low_quality(p.low_audio_quality());
    ui.set_flow_autoplay(p.flag(Flag::FlowAutoplay));
    ui.set_flow_auto_next(p.flag(Flag::FlowAutoNext));
    ui.set_flow_lyrics(p.flag(Flag::FlowLyrics));
    ui.set_flow_hide_recent(p.flag(Flag::FlowHideRecent));
    ui.set_lt_auto_approve(p.together().2);
    ui.set_st_visitor_active(app.yt.has_visitor_data());
    crate::spotify_view::show_account(app, ui);
    show_privacy(app, ui);
    show_storage(app, ui);
}

fn show_privacy(app: &mut App, ui: &AppWindow) {
    ui.set_pv_pause_history(app.prefs.pause_history());
    let history = app.library.as_ref().map_or(0, |l| l.history().len());
    ui.set_pv_history_count(history as i32);
    ui.set_pv_find_count(echofind_view::history_len(app) as i32);
}

fn show_storage(app: &App, ui: &AppWindow) {
    ui.set_st_library_path(
        app.dir
            .join("library.json")
            .to_string_lossy()
            .as_ref()
            .into(),
    );
    let Some(downloads) = app.downloads.as_ref() else {
        return;
    };
    ui.set_st_downloads_path(downloads.folder().to_string_lossy().as_ref().into());
    ui.set_st_downloads_custom(downloads.folder() != downloads.default_folder());
    let mb = downloads.total_bytes() as f64 / (1024.0 * 1024.0);
    let size = if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{mb:.1} MB")
    };
    ui.set_st_downloads_summary(
        format!("{} ({size})", crate::songs_count(downloads.songs().len())).into(),
    );
}

/// A playback, Music Flow or privacy switch changed.
pub fn options_changed(app: &mut App, ui: &AppWindow) {
    app.automix = ui.get_pb_automix();
    app.ambient_glow = ui.get_pb_glow();
    let p = &mut app.prefs;
    p.set_flag(Flag::AutoSkipOnError, ui.get_pb_skip_errors());
    p.set_low_audio_quality(ui.get_pb_low_quality());
    p.set_flag(Flag::FlowAutoplay, ui.get_flow_autoplay());
    p.set_flag(Flag::FlowAutoNext, ui.get_flow_auto_next());
    p.set_flag(Flag::FlowLyrics, ui.get_flow_lyrics());
    p.set_flag(Flag::FlowHideRecent, ui.get_flow_hide_recent());
    p.set_pause_history(ui.get_pv_pause_history());
    app.prefs_dirty = true;
}

/// "Aprobación Automática de Invitados".
pub fn together_auto_changed(app: &mut App, ui: &AppWindow) {
    let (name, server, _) = app.prefs.together();
    app.prefs
        .set_together(&name, &server, ui.get_lt_auto_approve());
    app.prefs_dirty = true;
}

/// Buttons of Privacidad and Sistema.
pub fn action(app: &mut App, ui: &AppWindow, action: &str) {
    match action {
        "clear-listen" => {
            let result = app.library.as_mut().map(|l| l.clear_history());
            if let Some(Err(e)) = result {
                show_toast(ui, format!("No se pudo borrar el historial: {e}"));
            }
            show_privacy(app, ui);
        }
        "clear-find" => {
            if let Err(e) = echofind_view::clear_history(app) {
                show_toast(ui, format!("No se pudo borrar el historial: {e}"));
            }
            show_privacy(app, ui);
        }
        #[cfg(windows)]
        "open-library" => crate::desktop::native::open_folder(&app.dir),
        #[cfg(windows)]
        "open-update-log" => crate::updates::open_folder(),
        #[cfg(windows)]
        "open-downloads" => {
            if let Some(d) = app.downloads.as_ref() {
                let _ = std::fs::create_dir_all(d.folder());
                crate::desktop::native::open_folder(d.folder());
            }
        }
        #[cfg(windows)]
        "change-downloads" => {
            let owner = crate::desktop::hwnd(ui.window());
            thread::spawn(move || {
                if let Some(folder) =
                    crate::desktop::folder::pick(owner, "Seleccionar Carpeta de Descargas")
                {
                    later(move |app, ui| set_downloads_folder(app, ui, Some(folder)));
                }
            });
        }
        "reset-downloads" => set_downloads_folder(app, ui, None),
        "rotate-visitor" => rotate_visitor(app, ui),
        _ => {}
    }
}

fn set_downloads_folder(app: &mut App, ui: &AppWindow, folder: Option<std::path::PathBuf>) {
    let Some(downloads) = app.downloads.as_mut() else {
        return;
    };
    if let Err(e) = downloads.set_folder(folder) {
        show_toast(ui, format!("No se pudo usar esa carpeta: {e}"));
    }
    show_storage(app, ui);
}

/// "Rotar Sesión de Visitante (Anti-Bot)": asks YouTube for a new visitor id.
fn rotate_visitor(app: &mut App, ui: &AppWindow) {
    ui.set_st_visitor_status("Renovando sesión con YouTube...".into());
    let yt = app.yt.clone();
    thread::spawn(move || {
        yt.reset_visitor_data();
        let result = yt.visitor_data();
        later(move |_, ui| {
            ui.set_st_visitor_status(
                match result {
                    Ok(_) => {
                        ui.set_st_visitor_active(true);
                        "¡Sesión de visitante renovada con éxito!".to_string()
                    }
                    Err(e) => format!("Error: {e}"),
                }
                .into(),
            );
        });
    });
}
