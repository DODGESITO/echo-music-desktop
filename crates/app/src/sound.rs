//! Sound settings (normalization, volume level, speed, fades, equalizer) and the sleep timer.
//! Same settings and files as the Kotlin app (`preferences.json`, `equalizer.json`).

use crate::{App, AppWindow, Icons, MenuEntry, show_toast};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::time::{Duration, Instant};
use store::{EQ_PRESETS, EqualizerSettings, Flag};

/// The "Nivel de volumen" choices: preference value and extra gain (dB), as in the Kotlin
/// app and the phone app.
const LOUDNESS: [(&str, f64); 4] = [
    ("QUIET", -6.0),
    ("NORMAL", 0.0),
    ("LOUD", 3.0),
    ("AGGRESSIVE", 7.0),
];

/// Sleep timer choices, in minutes.
const SLEEP_MINUTES: [u64; 6] = [5, 15, 30, 45, 60, 90];

pub enum Sleep {
    At(Instant),
    EndOfSong,
}

/// Volume factor for a song: undoes YouTube's measured loudness (when normalizing) and adds
/// the chosen level, limited to -15..+10 dB. Same formula as the Kotlin and phone apps.
pub fn gain_for(loudness_db: Option<f64>, normalize: bool, preset: &str) -> f32 {
    let normalization = match (normalize, loudness_db) {
        (true, Some(db)) => -db,
        _ => 0.0,
    };
    let offset = LOUDNESS
        .iter()
        .find(|(name, _)| *name == preset)
        .map_or(0.0, |(_, db)| *db);
    let db = (normalization + offset).clamp(-15.0, 10.0);
    10f64.powf(db / 20.0) as f32
}

/// What [`gain_for`] needs from the settings, to compute it on a worker thread.
pub fn gain_settings(app: &App) -> (bool, String) {
    (app.prefs.normalize_audio(), app.prefs.loudness_preset())
}

/// Applies the saved settings to the player and shows them. Call once at start.
pub fn init(app: &mut App, ui: &AppWindow) {
    app.equalizer = EqualizerSettings::load(&app.dir).unwrap_or_else(|e| {
        log::warn!("equalizer: {e}");
        EqualizerSettings::default()
    });
    let effects = app.engine.effects();
    effects.set_speed(app.prefs.playback_speed());
    effects.set_fade(app.prefs.crossfade_seconds());
    effects.set_smooth_skip(app.prefs.flag(Flag::SmoothSkip));
    let output = app.prefs.audio_output();
    if !output.is_empty() {
        app.engine.set_output(Some(output));
    }
    apply_equalizer(app, ui);
    ui.set_au_normalize(app.prefs.normalize_audio());
    let preset = app.prefs.loudness_preset();
    ui.set_au_loudness(
        LOUDNESS
            .iter()
            .position(|(name, _)| *name == preset)
            .unwrap_or(1) as i32,
    );
    ui.set_au_speed(app.prefs.playback_speed());
    ui.set_au_crossfade(app.prefs.crossfade_seconds() as f32);
    ui.set_au_sponsor(app.prefs.flag(Flag::SponsorBlock));
    ui.set_au_canvas(app.prefs.flag(Flag::ShowCanvas));
    let names: Vec<SharedString> = EQ_PRESETS.iter().map(|(n, _)| (*n).into()).collect();
    ui.set_eq_presets(ModelRc::new(VecModel::from(names)));
}

/// The switches and sliders of the "Sonido" section changed.
pub fn options_changed(app: &mut App, ui: &AppWindow) {
    app.prefs.set_normalize_audio(ui.get_au_normalize());
    app.prefs.set_flag(Flag::SponsorBlock, ui.get_au_sponsor());
    app.prefs.set_flag(Flag::ShowCanvas, ui.get_au_canvas());
    let level = ui.get_au_loudness().clamp(0, 3) as usize;
    app.prefs.set_loudness_preset(LOUDNESS[level].0);
    app.prefs.set_playback_speed(ui.get_au_speed());
    app.prefs
        .set_crossfade_seconds(ui.get_au_crossfade().round().max(0.0) as u32);
    let effects = app.engine.effects();
    effects.set_speed(app.prefs.playback_speed());
    effects.set_fade(app.prefs.crossfade_seconds());
    let (normalize, preset) = gain_settings(app);
    app.engine
        .set_gain(gain_for(app.loudness, normalize, &preset));
    app.prefs_dirty = true;
}

fn apply_equalizer(app: &App, ui: &AppWindow) {
    let eq = &app.equalizer;
    app.engine.effects().set_equalizer(eq.enabled, &eq.gains());
    ui.set_eq_enabled(eq.enabled);
    ui.set_eq_preset(eq.current_preset_name.as_str().into());
    ui.set_eq_gains(ModelRc::new(VecModel::from(eq.gains().to_vec())));
    ui.set_au_equalizer(
        if eq.enabled {
            format!("Activo: Preset \"{}\"", eq.current_preset_name)
        } else {
            "Desactivado (Respuesta Plana)".into()
        }
        .into(),
    );
}

fn save_equalizer(app: &App) {
    if let Err(e) = app.equalizer.save(&app.dir) {
        log::warn!("equalizer: {e}");
    }
}

pub fn show_equalizer(_app: &mut App, ui: &AppWindow) {
    ui.set_eq_open(true);
}

pub fn eq_toggled(app: &mut App, ui: &AppWindow, on: bool) {
    app.equalizer.enabled = on;
    apply_equalizer(app, ui);
    save_equalizer(app);
}

pub fn eq_preset(app: &mut App, ui: &AppWindow, name: &str) {
    app.equalizer.apply_preset(name);
    app.equalizer.enabled = true;
    apply_equalizer(app, ui);
    save_equalizer(app);
}

pub fn eq_band(app: &mut App, ui: &AppWindow, band: usize, gain: f32) {
    if !app.equalizer.enabled {
        return;
    }
    app.equalizer.set_band(band, gain);
    apply_equalizer(app, ui);
    save_equalizer(app);
}

/// The timer button's menu.
pub fn open_sleep_menu(app: &mut App, ui: &AppWindow, x: f32, y: f32) {
    let icons = ui.global::<Icons>();
    let entry = |label: String, action: String| MenuEntry {
        label: label.into(),
        icon: icons.get_timer(),
        action: action.into(),
    };
    let mut items: Vec<MenuEntry> = SLEEP_MINUTES
        .iter()
        .map(|m| entry(format!("En {m} minutos"), format!("sleep:{m}")))
        .collect();
    items.push(entry("Al terminar esta canción".into(), "sleep:end".into()));
    if app.sleep.is_some() {
        items.push(MenuEntry {
            label: "Cancelar el temporizador".into(),
            icon: icons.get_close(),
            action: "sleep:off".into(),
        });
    }
    ui.set_menu_title("Pausar la música…".into());
    ui.set_menu_items(ModelRc::new(VecModel::from(items)));
    ui.set_menu_x(x);
    ui.set_menu_y(y);
    ui.set_menu_open(true);
    app.menu = None;
}

pub fn sleep_action(app: &mut App, ui: &AppWindow, action: &str) {
    let message = match action {
        "off" => {
            app.sleep = None;
            "Temporizador cancelado.".to_string()
        }
        "end" => {
            app.sleep = Some(Sleep::EndOfSong);
            "La música se pausará al terminar esta canción.".to_string()
        }
        minutes => {
            let Ok(minutes) = minutes.parse::<u64>() else {
                return;
            };
            app.sleep = Some(Sleep::At(
                Instant::now() + Duration::from_secs(minutes * 60),
            ));
            format!("La música se pausará en {minutes} minutos.")
        }
    };
    tick(app, ui);
    show_toast(ui, message);
}

/// Shows the time left and pauses when it runs out. Called a few times per second.
pub fn tick(app: &mut App, ui: &AppWindow) {
    let text = match &app.sleep {
        None => String::new(),
        Some(Sleep::EndOfSong) => "Fin".into(),
        Some(Sleep::At(at)) => {
            let left = at.saturating_duration_since(Instant::now());
            if left.is_zero() {
                app.sleep = None;
                app.engine.pause();
                show_toast(ui, "Temporizador: música en pausa.".into());
                String::new()
            } else {
                let secs = left.as_secs() + u64::from(left.subsec_millis() > 0);
                format!("{}:{:02}", secs / 60, secs % 60)
            }
        }
    };
    if ui.get_sleep_text().as_str() != text {
        ui.set_sleep_text(text.into());
    }
}

/// A song just ended: true if the timer says to stop here instead of playing the next one.
pub fn stop_at_song_end(app: &mut App, ui: &AppWindow) -> bool {
    if matches!(app.sleep, Some(Sleep::EndOfSong)) {
        app.sleep = None;
        tick(app, ui);
        show_toast(ui, "Temporizador: música en pausa.".into());
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gain_follows_the_kotlin_formula() {
        assert_eq!(gain_for(None, true, "NORMAL"), 1.0);
        // A song 6 dB louder than the reference is halved.
        assert!((gain_for(Some(6.0), true, "NORMAL") - 0.501).abs() < 0.01);
        assert_eq!(gain_for(Some(6.0), false, "NORMAL"), 1.0);
        // Limited to +10 dB.
        assert!((gain_for(Some(-20.0), true, "AGGRESSIVE") - 3.162).abs() < 0.01);
        assert!((gain_for(None, true, "QUIET") - 0.501).abs() < 0.01);
    }
}
