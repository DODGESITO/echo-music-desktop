//! Mini player and dynamic island: small always-on-top windows that follow the player.
//! They never take the focus when they appear (see `native::adjust_attributes`).

use super::native;
use crate::{App, AppWindow, Art, Island, MiniPlayer, art, with_app};
use slint::{ComponentHandle, PhysicalPosition, PhysicalSize, Timer};
use std::time::Duration;
use store::Flag;

/// Logical sizes, as in the Kotlin app.
const MINI_SIZE: (f32, f32) = (380.0, 100.0);
const MINI_RADIUS: f32 = 14.0;
const MINI_MARGIN: f32 = 24.0;
const ISLAND_CLOSED: (f32, f32) = (196.0, 34.0);
const ISLAND_OPEN: (f32, f32) = (540.0, 164.0);
const ISLAND_CLOSED_RADIUS: f32 = 17.0;
const ISLAND_OPEN_RADIUS: f32 = 30.0;
/// The island stays open this long after the mouse leaves it.
const CLOSE_DELAY: Duration = Duration::from_millis(400);
/// Status ticks (200 ms) between full-screen checks.
const FULLSCREEN_EVERY: u32 = 5;

#[derive(Default)]
pub struct Popups {
    mini: Option<MiniPlayer>,
    island: Option<Island>,
    island_shown: bool,
    island_open: bool,
    /// Native style (no focus, rounded shape) applied; needs the window's handle, which
    /// only exists a moment after `show()`.
    island_styled: bool,
    mini_styled: bool,
    close_timer: Option<Timer>,
    fullscreen: bool,
    tick: u32,
}

/// Test hook: ECHO_MUSIC_POPUP_TEST=1 draws both windows off screen, not on top and ignoring
/// full-screen programs, so they can be captured without covering anything.
/// ECHO_MUSIC_POPUP_TEST=open also opens the island and the mini player.
/// True while testing with `ECHO_MUSIC_POPUP_TEST`.
pub fn test_mode() -> bool {
    test_mode_name().is_some()
}

pub fn test_mode_name() -> Option<&'static str> {
    static MODE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    MODE.get_or_init(|| std::env::var("ECHO_MUSIC_POPUP_TEST").ok())
        .as_deref()
}

/// Off-screen shift in test mode.
fn test_offset() -> i32 {
    if test_mode_name().is_some() { -6000 } else { 0 }
}

pub fn mini_open(app: &App) -> bool {
    app.desktop.popups.mini.is_some()
}

/// Window-system call through the window's own adapter.
fn hwnd_of(window: &slint::Window) -> Option<isize> {
    super::hwnd(window)
}

// ---------------------------------------------------------------- island

/// Creates or drops the island after the setting changed (and at start).
pub fn update_island_setting(app: &mut App, ui: &AppWindow) {
    let wanted = app.prefs.flag(Flag::DynamicIsland);
    match (&app.desktop.popups.island, wanted) {
        (None, true) => create_island(app, ui),
        (Some(island), false) => {
            let _ = island.hide();
            app.desktop.popups.island = None;
            app.desktop.popups.island_shown = false;
        }
        _ => {}
    }
}

fn create_island(app: &mut App, ui: &AppWindow) {
    let island = match native::create_popup(Island::new) {
        Ok(island) => island,
        Err(e) => {
            log::warn!("island: {e}");
            return;
        }
    };
    island.global::<Art>().on_get(|url, _| art::get(&url));
    let weak = island.as_weak();
    art::add_window("island", move || {
        if let Some(island) = weak.upgrade() {
            let a = island.global::<Art>();
            a.set_revision(a.get_revision().wrapping_add(1));
        }
    });
    let main = ui.as_weak();
    let with_main = move |f: fn(&AppWindow)| {
        let main = main.clone();
        move || {
            if let Some(ui) = main.upgrade() {
                f(&ui);
            }
        }
    };
    island.on_toggle_play(with_main(|ui| ui.invoke_toggle_play()));
    island.on_next(with_main(|ui| ui.invoke_next()));
    island.on_previous(with_main(|ui| ui.invoke_previous()));
    island.on_toggle_like(with_main(|ui| ui.invoke_toggle_like()));
    let main = ui.as_weak();
    island.on_seek(move |fraction| {
        if let Some(ui) = main.upgrade() {
            ui.invoke_seek(fraction);
        }
    });
    island.on_open_app(|| {
        with_app(|app, ui| {
            close_mini(app);
            super::show_window(app, ui);
        });
    });
    island.on_hover(|inside| {
        with_app(|app, _| island_hover(app, inside));
    });
    if test_mode_name().is_some() {
        island.set_on_top(false);
        app.desktop.popups.island_open = test_mode_name() == Some("open");
    }
    app.desktop.popups.island = Some(island);
    if test_mode_name() == Some("open") {
        let _ = slint::invoke_from_event_loop(|| {
            with_app(open_mini);
        });
    }
}

fn island_hover(app: &mut App, inside: bool) {
    let popups = &mut app.desktop.popups;
    if inside {
        popups.close_timer = None;
        if !popups.island_open {
            popups.island_open = true;
            place_island(popups);
        }
        return;
    }
    let timer = Timer::default();
    timer.start(slint::TimerMode::SingleShot, CLOSE_DELAY, || {
        with_app(|app, _| {
            let popups = &mut app.desktop.popups;
            popups.close_timer = None;
            if popups.island_open {
                popups.island_open = false;
                place_island(popups);
            }
        });
    });
    popups.close_timer = Some(timer);
}

/// Size, place (top center of the main screen) and shape the island.
fn place_island(popups: &Popups) {
    let Some(island) = &popups.island else { return };
    island.set_open(popups.island_open);
    let window = island.window();
    let scale = window.scale_factor();
    let ((w, h), radius) = if popups.island_open {
        (ISLAND_OPEN, ISLAND_OPEN_RADIUS)
    } else {
        (ISLAND_CLOSED, ISLAND_CLOSED_RADIUS)
    };
    let (w, h) = ((w * scale).round() as i32, (h * scale).round() as i32);
    window.set_size(PhysicalSize::new(w as u32, h as u32));
    window.set_position(PhysicalPosition::new(
        (native::screen_width() - w) / 2 + test_offset(),
        0,
    ));
    if let Some(hwnd) = hwnd_of(window) {
        native::round(hwnd, w, h, (radius * scale).round() as i32, true);
    }
}

// ---------------------------------------------------------------- mini player

pub fn toggle_mini(app: &mut App, ui: &AppWindow) {
    if mini_open(app) {
        close_mini(app);
    } else {
        open_mini(app, ui);
    }
}

fn open_mini(app: &mut App, ui: &AppWindow) {
    let mini = match native::create_popup(MiniPlayer::new) {
        Ok(mini) => mini,
        Err(e) => {
            log::warn!("mini player: {e}");
            return;
        }
    };
    mini.set_on_top(test_mode_name().is_none());
    mini.global::<Art>().on_get(|url, _| art::get(&url));
    let weak = mini.as_weak();
    art::add_window("mini", move || {
        if let Some(mini) = weak.upgrade() {
            let a = mini.global::<Art>();
            a.set_revision(a.get_revision().wrapping_add(1));
        }
    });
    let main = ui.as_weak();
    let with_main = move |f: fn(&AppWindow)| {
        let main = main.clone();
        move || {
            if let Some(ui) = main.upgrade() {
                f(&ui);
            }
        }
    };
    mini.on_toggle_play(with_main(|ui| ui.invoke_toggle_play()));
    mini.on_next(with_main(|ui| ui.invoke_next()));
    mini.on_previous(with_main(|ui| ui.invoke_previous()));
    mini.on_open_main(|| {
        with_app(|app, ui| {
            close_mini(app);
            super::show_window(app, ui);
        });
    });
    mini.on_close(|| {
        with_app(|app, ui| {
            close_mini(app);
            super::sync(app, ui);
        });
    });
    let weak = mini.as_weak();
    mini.on_drag(move |dx, dy| {
        if let Some(mini) = weak.upgrade() {
            let window = mini.window();
            let scale = window.scale_factor();
            let at = window.position();
            window.set_position(PhysicalPosition::new(
                at.x + (dx * scale).round() as i32,
                at.y + (dy * scale).round() as i32,
            ));
        }
    });
    mini.on_drag_end(|| {
        with_app(|app, _| {
            let Some(mini) = &app.desktop.popups.mini else {
                return;
            };
            let window = mini.window();
            let (scale, at) = (window.scale_factor(), window.position());
            app.prefs.set_mini_player_position(
                (at.x as f32 / scale).round() as i32,
                (at.y as f32 / scale).round() as i32,
            );
            app.prefs_dirty = true;
        });
    });
    if let Err(e) = mini.show() {
        log::warn!("mini player: {e}");
        return;
    }
    let window = mini.window();
    let scale = window.scale_factor();
    let (w, h) = (
        (MINI_SIZE.0 * scale).round() as i32,
        (MINI_SIZE.1 * scale).round() as i32,
    );
    let position = match app.prefs.mini_player_position() {
        Some((x, y)) => (
            (x as f32 * scale).round() as i32,
            (y as f32 * scale).round() as i32,
        ),
        // Bottom right, above the taskbar.
        None => {
            let (_, _, right, bottom) = native::work_area();
            let margin = (MINI_MARGIN * scale).round() as i32;
            (right - w - margin, bottom - h - margin)
        }
    };
    window.set_position(PhysicalPosition::new(
        position.0 + test_offset(),
        position.1,
    ));
    app.desktop.popups.mini = Some(mini);
    app.desktop.popups.mini_styled = false;
    style_mini(&mut app.desktop.popups);
    // Like the Kotlin app: the mini player replaces the window.
    if test_mode_name().is_none() {
        super::hide_window(app, ui);
    }
}

/// No focus stealing and rounded corners, once the mini player has its native handle.
fn style_mini(popups: &mut Popups) {
    let Some(mini) = &popups.mini else { return };
    if popups.mini_styled {
        return;
    }
    let window = mini.window();
    let Some(hwnd) = hwnd_of(window) else { return };
    let size = window.size();
    native::make_no_activate(hwnd);
    native::round(
        hwnd,
        size.width as i32,
        size.height as i32,
        (MINI_RADIUS * window.scale_factor()).round() as i32,
        false,
    );
    popups.mini_styled = true;
}

pub fn close_mini(app: &mut App) {
    if let Some(mini) = app.desktop.popups.mini.take() {
        let _ = mini.hide();
    }
}

// ---------------------------------------------------------------- sync

/// Keeps both windows in step with the player (every status tick).
pub fn sync(app: &mut App, ui: &AppWindow) {
    let popups = &mut app.desktop.popups;
    popups.tick = popups.tick.wrapping_add(1);
    if popups.island.is_none() && popups.mini.is_none() {
        return;
    }
    let song = app.queue.current();
    let title = song.map(|s| s.title.as_str()).unwrap_or_default();
    let artist = song.map(|s| s.artists.join(", ")).unwrap_or_default();
    let art_url = song
        .and_then(|s| s.thumbnail.as_deref())
        .map(|u| art::url(u, art::CARD_PX))
        .unwrap_or_default();
    let playing = ui.get_playing();
    let progress = ui.get_progress();

    if let Some(mini) = &popups.mini {
        mini.set_song_title(title.into());
        mini.set_artist(artist.as_str().into());
        mini.set_art_url(art_url.as_str().into());
        mini.set_playing(playing);
        mini.set_progress(progress);
    }

    let Some(island) = &popups.island else { return };
    if popups.tick % FULLSCREEN_EVERY == 1 {
        popups.fullscreen = test_mode_name().is_none()
            && app.prefs.flag(Flag::IslandHideFullscreen)
            && native::fullscreen_app_running();
    }
    let has_song = song.is_some();
    let visible = !popups.fullscreen && (has_song || app.prefs.flag(Flag::IslandShowIdle));
    island.set_has_song(has_song);
    island.set_clock(native::clock().into());
    island.set_song_title(title.into());
    island.set_artist(artist.as_str().into());
    island.set_art_url(art_url.as_str().into());
    island.set_playing(playing);
    island.set_liked(ui.get_liked());
    island.set_progress(progress);
    island.set_position_text(ui.get_position_text());
    island.set_duration_text(ui.get_duration_text());
    if playing {
        island.set_beat(popups.tick as i32);
    }
    if visible != popups.island_shown {
        popups.island_shown = visible;
        if visible {
            if island.show().is_ok() {
                popups.island_styled = false;
                place_island(popups);
            }
        } else {
            let _ = island.hide();
            popups.island_open = false;
        }
    }
    if popups.island_shown
        && !popups.island_styled
        && let Some(hwnd) = hwnd_of(island.window())
    {
        native::make_no_activate(hwnd);
        popups.island_styled = true;
        place_island(popups);
    }
    style_mini(popups);
    if test_mode_name().is_some() && popups.tick == 40 {
        save_snapshots(popups);
    }
}

/// Test mode: pictures of both windows in the temp folder (the window system doesn't paint
/// windows off screen, so they can't be captured from outside).
fn save_snapshots(popups: &Popups) {
    let windows: [(&str, Option<&slint::Window>); 2] = [
        (
            "echo-island.png",
            popups.island.as_ref().map(|i| i.window()),
        ),
        ("echo-mini.png", popups.mini.as_ref().map(|m| m.window())),
    ];
    for (name, window) in windows {
        let Some(Ok(shot)) = window.map(|w| w.take_snapshot()) else {
            continue;
        };
        if let Some(image) =
            image::RgbaImage::from_raw(shot.width(), shot.height(), shot.as_bytes().to_vec())
        {
            let _ = image.save(std::env::temp_dir().join(name));
        }
    }
}
