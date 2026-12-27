//! Ajustes rows that have no other home: the playback switches (Automix, glow, skip on error,
//! audio quality, Music Flow), privacy (clearing the histories), storage (library and download
//! folders, visitor session) and "Escuchar juntos". Port of the Kotlin `SettingsScreen` and
//! `PlaybackContentSettings` rows.

use crate::{App, AppWindow, echofind_view, later, show_toast};
use audio::OutputDevice;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::thread;
use store::Flag;
use ytmusic::AudioQuality;

/// The "Calidad de audio" choices, in the order of their buttons.
const QUALITIES: [(&str, AudioQuality); 4] = [
    ("LOW", AudioQuality::Low),
    ("MEDIUM", AudioQuality::Medium),
    ("HIGH", AudioQuality::High),
    ("MAX", AudioQuality::Max),
];

fn quality_index(app: &App) -> usize {
    let saved = app.prefs.audio_quality();
    QUALITIES
        .iter()
        .position(|(name, _)| *name == saved)
        .unwrap_or(2)
}

pub fn audio_quality(app: &App) -> AudioQuality {
    QUALITIES[quality_index(app)].1
}

/// Fills the rows (at start and when Ajustes opens).
pub fn show(app: &mut App, ui: &AppWindow) {
    let p = &app.prefs;
    ui.set_pb_automix(app.automix);
    ui.set_pb_glow(app.ambient_glow);
    ui.set_pb_skip_errors(p.flag(Flag::AutoSkipOnError));
    ui.set_pb_quality(quality_index(app) as i32);
    ui.set_pb_keep_awake(p.flag(Flag::KeepAwake));
    ui.set_pb_smooth_skip(p.flag(Flag::SmoothSkip));
    ui.set_flow_autoplay(p.flag(Flag::FlowAutoplay));
    ui.set_flow_auto_next(p.flag(Flag::FlowAutoNext));
    ui.set_flow_lyrics(p.flag(Flag::FlowLyrics));
    ui.set_flow_hide_recent(p.flag(Flag::FlowHideRecent));
    ui.set_lt_auto_approve(p.together().2);
    ui.set_st_visitor_active(app.yt.has_visitor_data());
    crate::spotify_view::show_account(app, ui);
    show_privacy(app, ui);
    show_storage(app, ui);
    load_outputs();
}

/// Looks for the audio devices and fills "Salida de audio".
fn load_outputs() {
    thread::spawn(|| {
        let devices = audio::outputs();
        later(move |app, ui| {
            app.outputs = devices;
            show_outputs(app, ui);
        });
    });
}

fn show_outputs(app: &App, ui: &AppWindow) {
    let chosen = app.prefs.audio_output();
    let found = app.outputs.iter().position(|d| d.id == chosen);
    let mut names: Vec<SharedString> = vec!["La de Windows".into()];
    names.extend(app.outputs.iter().map(|d| d.name.as_str().into()));
    let mut index = found.map_or(0, |i| i + 1);
    if found.is_none() && !chosen.is_empty() {
        // Kept for when it is plugged in again.
        names.push("La elegida (no conectada)".into());
        index = names.len() - 1;
    }
    ui.set_pb_outputs(ModelRc::new(VecModel::from(names)));
    ui.set_pb_output(index as i32);
}

pub fn output_picked(app: &mut App, ui: &AppWindow, index: i32) {
    let device: Option<OutputDevice> = match index {
        0 => None,
        i => match app.outputs.get(i as usize - 1) {
            Some(device) => Some(device.clone()),
            None => return,
        },
    };
    let id = device.map(|d| d.id);
    app.prefs.set_audio_output(id.as_deref().unwrap_or(""));
    app.prefs_dirty = true;
    app.engine.set_output(id);
    show_outputs(app, ui);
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
    let quality = ui.get_pb_quality().clamp(0, 3) as usize;
    p.set_audio_quality(QUALITIES[quality].0);
    p.set_flag(Flag::KeepAwake, ui.get_pb_keep_awake());
    p.set_flag(Flag::SmoothSkip, ui.get_pb_smooth_skip());
    app.engine
        .effects()
        .set_smooth_skip(ui.get_pb_smooth_skip());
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
