//! Mini player and dynamic island: small always-on-top windows that follow the player.
//! They never take the focus when they appear (see `native::adjust_attributes`).

use super::native;
use crate::{App, AppWindow, Art, Island, IslandSong, MiniPlayer, art, lyrics_view, with_app};
use slint::{ComponentHandle, ModelRc, PhysicalPosition, PhysicalSize, Timer, VecModel};
use std::rc::Rc;
use std::time::{Duration, Instant};
use store::Flag;

/// Logical sizes, as in the Kotlin app.
const MINI_SIZE: (f32, f32) = (380.0, 100.0);
const MINI_RADIUS: f32 = 14.0;
const MINI_MARGIN: f32 = 24.0;
/// Island body (without the shoulders) and bottom corner radius per state: closed, closed
/// with lyrics, open, open with lyrics. Same sizes as the Kotlin island.
const ISLAND_BODY: [(f32, f32, f32); 4] = [
    (196.0, 34.0, 17.0),
    (420.0, 34.0, 17.0),
    (540.0, 164.0, 30.0),
    (780.0, 140.0, 30.0),
];
/// Width of the concave curves where the notch meets the screen edge.
const SHOULDER: f32 = 12.0;
/// Opens shortly after the mouse arrives and closes a moment after it leaves (no flicker
/// on the edge); after a click that resizes it, it waits longer.
const OPEN_DELAY: Duration = Duration::from_millis(90);
const CLOSE_DELAY: Duration = Duration::from_millis(350);
const HOLD_AFTER_CLICK: Duration = Duration::from_millis(1800);
/// Length of the size animation and frame interval.
const ANIM_TIME: Duration = Duration::from_millis(340);
const FRAME: Duration = Duration::from_millis(15);
/// How often the pointer is checked against the island.
const HOVER_POLL: Duration = Duration::from_millis(50);
const PAGES: i32 = 3;
/// Status ticks (200 ms) between full-screen checks.
const FULLSCREEN_EVERY: u32 = 5;

#[derive(Default)]
pub struct Popups {
    mini: Option<MiniPlayer>,
    island: Option<Island>,
    island_shown: bool,
    island_creating: bool,
    island_open: bool,
    island_lyrics: bool,
    island_page: i32,
    /// State shown (0..=3) and the size the window has now (logical body w, h, radius).
    island_mode: usize,
    island_now: (f32, f32, f32),
    anim: Option<(Instant, (f32, f32, f32))>,
    anim_timer: Option<Timer>,
    hover_timer: Option<Timer>,
    hover_poll: Option<Timer>,
    pointer_inside: bool,
    hold_until: Option<Instant>,
    /// Up-next rows and lyric lines last sent, so unchanged lists are not rebuilt.
    up_next_key: Vec<(String, usize)>,
    lyrics_shown: lyrics_view::IslandLyrics,
    /// Cover whose color tints the lyrics card.
    color_of: String,
    /// Native style (no focus, rounded shape) applied; needs the window's handle, which
    /// only exists a moment after `show()`.
    island_styled: bool,
    mini_styled: bool,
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
pub fn update_island_setting(app: &mut App, _ui: &AppWindow) {
    let wanted = app.prefs.flag(Flag::DynamicIsland);
    match (&app.desktop.popups.island, wanted) {
        (None, true) if !app.desktop.popups.island_creating => {
            // Created outside `with_app`: making a window runs the other windows' pending
            // `changed` handlers, and those call `with_app` themselves.
            app.desktop.popups.island_creating = true;
            let _ = slint::invoke_from_event_loop(|| {
                let island = native::create_popup(Island::new);
                with_app(|app, ui| {
                    app.desktop.popups.island_creating = false;
                    if !app.prefs.flag(Flag::DynamicIsland) || app.desktop.popups.island.is_some() {
                        return;
                    }
                    match island {
                        Ok(island) => install_island(app, ui, island),
                        Err(e) => log::warn!("island: {e}"),
                    }
                });
            });
        }
        (Some(island), false) => {
            let _ = island.hide();
            app.desktop.popups.island = None;
            app.desktop.popups.island_shown = false;
        }
        _ => {}
    }
}

fn install_island(app: &mut App, ui: &AppWindow, island: Island) {
    crate::appearance::theme_window!("island", island);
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
    // Slint's hover goes false when a button inside is clicked or the page under the pointer
    // changes, which closed the island while changing pages. Ask Windows where the pointer is.
    let poll = Timer::default();
    poll.start(slint::TimerMode::Repeated, HOVER_POLL, || {
        with_app(|app, _| poll_island_hover(app));
    });
    island.on_set_page(|page| {
        with_app(|app, ui| {
            app.desktop.popups.island_page = page.rem_euclid(PAGES);
            app.desktop.popups.hold_until = Some(Instant::now() + HOLD_AFTER_CLICK);
            update_island_mode(app, ui);
        });
    });
    island.on_toggle_lyrics(|| {
        with_app(|app, ui| {
            let popups = &mut app.desktop.popups;
            popups.island_lyrics = !popups.island_lyrics;
            popups.island_page = 0;
            popups.hold_until = Some(Instant::now() + HOLD_AFTER_CLICK);
            let on = popups.island_lyrics;
            lyrics_view::island_shown(app, ui, on);
            update_island_mode(app, ui);
        });
    });
    let main = ui.as_weak();
    island.on_set_volume(move |v| {
        if let Some(ui) = main.upgrade() {
            let v = v.clamp(0.0, 1.0);
            ui.set_volume(v);
            ui.invoke_volume_changed(v);
        }
    });
    let main = ui.as_weak();
    island.on_step_volume(move |step| {
        if let Some(ui) = main.upgrade() {
            let v = (ui.get_volume() + step).clamp(0.0, 1.0);
            ui.set_volume(v);
            ui.invoke_volume_changed(v);
        }
    });
    island.on_toggle_shuffle(with_main(|ui| ui.invoke_toggle_shuffle()));
    island.on_cycle_repeat(with_main(|ui| ui.invoke_cycle_repeat()));
    island.on_cycle_sleep(|| {
        with_app(|app, ui| {
            // Off → 15 → 30 → 60 min → off, like the Kotlin island.
            let next = match &app.sleep {
                None => "15",
                Some(crate::sound::Sleep::At(at)) => {
                    let minutes = at
                        .saturating_duration_since(Instant::now())
                        .as_secs()
                        .div_ceil(60);
                    match minutes {
                        0..=15 => "30",
                        16..=30 => "60",
                        _ => "off",
                    }
                }
                Some(crate::sound::Sleep::EndOfSong) => "off",
            };
            crate::sound::sleep_action(app, ui, next);
        });
    });
    island.on_play_queue(|index| {
        with_app(|app, ui| crate::play_list(app, ui, "queue", index.max(0) as usize));
    });
    let popups = &mut app.desktop.popups;
    popups.island_mode = 0;
    popups.island_now = ISLAND_BODY[0];
    popups.island_page = 0;
    match test_mode_name() {
        Some(name) if name != "1" => {
            popups.island_open = name.starts_with("open") || name == "queue" || name == "controls";
            popups.island_lyrics = name.contains("lyrics");
            popups.island_page = match name {
                "queue" => 1,
                "controls" => 2,
                _ => 0,
            };
        }
        _ => {}
    }
    if test_mode_name().is_some() {
        island.set_on_top(false);
    }
    // ECHO_MUSIC_POPUP_TEST=anim: opens the island after a few seconds and saves every frame.
    if test_mode_name() == Some("anim") {
        let timer = Timer::default();
        timer.start(slint::TimerMode::SingleShot, Duration::from_secs(8), || {
            with_app(|app, ui| {
                app.desktop.popups.island_open = true;
                update_island_mode(app, ui);
            });
        });
        popups.hover_timer = Some(timer);
    }
    let lyrics_on = popups.island_lyrics;
    app.desktop.popups.hover_poll = Some(poll);
    app.desktop.popups.island = Some(island);
    if lyrics_on {
        lyrics_view::island_shown(app, ui, true);
    }
    update_island_mode(app, ui);
    if test_mode_name() == Some("open") {
        let _ = slint::invoke_from_event_loop(|| {
            with_app(open_mini);
        });
    }
}

/// Opens the island while the pointer is over it and closes it a moment after it leaves.
fn poll_island_hover(app: &mut App) {
    let popups = &mut app.desktop.popups;
    // Test modes pick the state themselves.
    if test_mode_name().is_some() || !popups.island_shown {
        return;
    }
    let Some(island) = &popups.island else { return };
    let Some((x, y)) = native::cursor() else {
        return;
    };
    let window = island.window();
    let (pos, size) = (window.position(), window.size());
    let scale = window.scale_factor();
    let shoulder = (SHOULDER * scale).round() as i32;
    // The body only (not the curved shoulders), and a few pixels of slack below it.
    let inside = x >= pos.x + shoulder
        && x < pos.x + size.width as i32 - shoulder
        && y >= pos.y
        && y < pos.y + size.height as i32 + (4.0 * scale) as i32;
    if inside != popups.pointer_inside {
        popups.pointer_inside = inside;
        island_hover(app, inside);
    }
}

fn island_hover(app: &mut App, inside: bool) {
    let popups = &mut app.desktop.popups;
    let delay = if inside {
        OPEN_DELAY
    } else {
        let hold = popups.hold_until.map_or(Duration::ZERO, |t| {
            t.saturating_duration_since(Instant::now())
        });
        CLOSE_DELAY.max(hold)
    };
    let timer = Timer::default();
    timer.start(slint::TimerMode::SingleShot, delay, move || {
        with_app(|app, ui| {
            app.desktop.popups.hover_timer = None;
            if app.desktop.popups.island_open != inside {
                app.desktop.popups.island_open = inside;
                update_island_mode(app, ui);
            }
        });
    });
    popups.hover_timer = Some(timer);
}

/// Works out the state (closed, lyrics, open, open with lyrics) and animates to it.
fn update_island_mode(app: &mut App, _ui: &AppWindow) {
    let has_song = app.queue.current().is_some();
    let popups = &mut app.desktop.popups;
    let Some(island) = &popups.island else { return };
    let mode = match (popups.island_open, popups.island_lyrics && has_song) {
        (true, true) if popups.island_page == 0 => 3,
        (true, _) => 2,
        (false, true) => 1,
        (false, false) => 0,
    };
    island.set_page(popups.island_page);
    if mode == popups.island_mode && popups.anim.is_none() {
        island.set_mode(mode as i32);
        return;
    }
    let (w, h, _) = ISLAND_BODY[mode];
    if mode != popups.island_mode {
        // The new content keeps its final size and fades in while the window grows.
        island.set_content_shown(false);
    }
    island.set_mode(mode as i32);
    island.set_body_width(w);
    island.set_body_height(h);
    popups.island_mode = mode;
    popups.anim = Some((Instant::now(), popups.island_now));
    if popups.anim_timer.is_none() {
        let timer = Timer::default();
        timer.start(slint::TimerMode::Repeated, FRAME, || {
            with_app(|app, _| animate_island(&mut app.desktop.popups));
        });
        popups.anim_timer = Some(timer);
    }
    animate_island(popups);
}

/// Spring-like easing (a little past the end, then back), like the Kotlin island's spring.
fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0) - 1.0;
    let c = 1.25;
    1.0 + (c + 1.0) * t * t * t + c * t * t
}

/// One frame of the size animation.
fn animate_island(popups: &mut Popups) {
    let target = ISLAND_BODY[popups.island_mode];
    let Some((start, from)) = popups.anim else {
        popups.anim_timer = None;
        return;
    };
    let t = start.elapsed().as_secs_f32() / ANIM_TIME.as_secs_f32();
    let k = ease(t);
    let lerp = |a: f32, b: f32| a + (b - a) * k;
    popups.island_now = (
        lerp(from.0, target.0),
        lerp(from.1, target.1),
        lerp(from.2, target.2),
    );
    if let Some(island) = &popups.island
        && t >= 0.3
    {
        island.set_content_shown(true);
    }
    if t >= 1.0 {
        popups.island_now = target;
        popups.anim = None;
        popups.anim_timer = None;
    }
    place_island(popups);
    if test_mode_name() == Some("anim")
        && let Some(Ok(shot)) = popups.island.as_ref().map(|i| i.window().take_snapshot())
        && let Some(image) =
            image::RgbaImage::from_raw(shot.width(), shot.height(), shot.as_bytes().to_vec())
    {
        let n = (t.min(1.0) * 100.0) as u32;
        let _ = image.save(std::env::temp_dir().join(format!("echo-island-anim-{n:03}.png")));
    }
}

/// Size, place (top center of the main screen) and shape the island.
fn place_island(popups: &Popups) {
    let Some(island) = &popups.island else { return };
    let window = island.window();
    let scale = window.scale_factor();
    let (w, h, radius) = popups.island_now;
    let px = |v: f32| (v * scale).round() as i32;
    let (w, h, shoulder) = (px(w + SHOULDER * 2.0).max(1), px(h).max(1), px(SHOULDER));
    island.set_shoulder(SHOULDER);
    window.set_size(PhysicalSize::new(w as u32, h as u32));
    window.set_position(PhysicalPosition::new(
        (native::screen_width() - w) / 2 + test_offset(),
        0,
    ));
    if let Some(hwnd) = hwnd_of(window) {
        native::notch(hwnd, w, h, shoulder, px(radius));
    }
}

/// Average of the cover's most colorful pixels, darkened to sit behind white text (the
/// Kotlin island's `dominantColor`). None until the cover has loaded.
fn cover_color(url: &str) -> Option<slint::Color> {
    let pixels = art::get(url).to_rgba8()?;
    let (w, h) = (pixels.width() as usize, pixels.height() as usize);
    if w == 0 || h == 0 {
        return None;
    }
    let data = pixels.as_slice();
    let steps = 24;
    let (mut r, mut g, mut b, mut weight) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for yi in 0..steps {
        for xi in 0..steps {
            let p = data[(yi * (h - 1) / (steps - 1)) * w + xi * (w - 1) / (steps - 1)];
            let (pr, pg, pb) = (p.r as f64 / 255.0, p.g as f64 / 255.0, p.b as f64 / 255.0);
            let max = pr.max(pg).max(pb);
            let min = pr.min(pg).min(pb);
            let saturation = if max == 0.0 { 0.0 } else { (max - min) / max };
            let wgt = 0.05 + saturation * saturation * max;
            r += pr * wgt;
            g += pg * wgt;
            b += pb * wgt;
            weight += wgt;
        }
    }
    if weight == 0.0 {
        return None;
    }
    let scale = (0.55 / (r / weight).max(g / weight).max(b / weight).max(0.01)).min(1.6);
    let c = |v: f64| ((v / weight * scale).clamp(0.0, 0.6) * 255.0).round() as u8;
    Some(slint::Color::from_rgb_u8(c(r), c(g), c(b)))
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
    crate::appearance::theme_window!("mini", mini);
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

    if popups.island.is_none() {
        style_mini(popups);
        return;
    }
    if popups.tick % FULLSCREEN_EVERY == 1 {
        popups.fullscreen = test_mode_name().is_none()
            && app.prefs.flag(Flag::IslandHideFullscreen)
            && native::fullscreen_app_running();
    }
    let has_song = song.is_some();
    let visible = !popups.fullscreen && (has_song || app.prefs.flag(Flag::IslandShowIdle));
    let subtitle = song.map_or(String::new(), |s| {
        let artists = s.artists.join(", ");
        let second = s
            .album
            .clone()
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| s.title.clone());
        [artists, second]
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join(" - ")
    });
    let status = app.engine.status();
    let duration = status
        .duration
        .or_else(|| song.and_then(|s| s.duration))
        .unwrap_or_default();
    let position = duration.mul_f32(progress.clamp(0.0, 1.0));
    let up_next: Vec<(String, usize)> = match app.queue.index() {
        Some(i) => (i + 1..app.queue.songs().len())
            .take(3)
            .map(|n| (app.queue.songs()[n].video_id.clone(), n))
            .collect(),
        None => Vec::new(),
    };
    let lyrics = if popups.island_lyrics {
        lyrics_view::island_lines(app, status.position)
    } else {
        Default::default()
    };
    let popups = &mut app.desktop.popups;
    let Some(island) = &popups.island else { return };
    island.set_has_song(has_song);
    island.set_clock(native::clock().into());
    island.set_date(native::date().into());
    island.set_song_title(title.into());
    island.set_subtitle(subtitle.into());
    island.set_art_url(art_url.as_str().into());
    island.set_playing(playing);
    island.set_liked(ui.get_liked());
    island.set_progress(progress);
    island.set_position_text(crate::format_time(position).into());
    island.set_remaining_text(
        format!("-{}", crate::format_time(duration.saturating_sub(position))).into(),
    );
    island.set_volume(ui.get_volume());
    island.set_shuffle(ui.get_shuffle());
    island.set_repeat(ui.get_repeat());
    island.set_sleep_text(ui.get_sleep_text());
    if playing {
        island.set_beat(popups.tick as i32);
    }
    if up_next != popups.up_next_key {
        let rows: Vec<IslandSong> = up_next
            .iter()
            .filter_map(|(_, n)| {
                let s = app.queue.songs().get(*n)?;
                Some(IslandSong {
                    title: s.title.as_str().into(),
                    artist: s.artists.join(", ").into(),
                    art: s
                        .thumbnail
                        .as_deref()
                        .map(|u| art::url(u, art::ROW_PX))
                        .unwrap_or_default()
                        .into(),
                    index: *n as i32,
                })
            })
            .collect();
        island.set_up_next(ModelRc::from(Rc::new(VecModel::from(rows))));
        popups.up_next_key = up_next;
    }
    if lyrics != popups.lyrics_shown {
        island.set_lyric_prev(lyrics.prev.as_str().into());
        island.set_lyric_line(lyrics.line.as_str().into());
        island.set_lyric_next(lyrics.next.as_str().into());
        island.set_lyric_index(lyrics.index);
        island.set_lyric_dim(lyrics.dim);
        popups.lyrics_shown = lyrics;
    }
    if popups.color_of != art_url
        && let Some(color) = cover_color(&art_url)
    {
        island.set_cover_color(color);
        popups.color_of = art_url.clone();
    }
    // A song started or ended: the lyrics pill may appear or go.
    let want_lyrics_pill = popups.island_lyrics && has_song;
    if !popups.island_open && (popups.island_mode == 1) != want_lyrics_pill {
        update_island_mode(app, ui);
    }
    let popups = &mut app.desktop.popups;
    let Some(island) = &popups.island else { return };
    let mut closed = false;
    if visible != popups.island_shown {
        popups.island_shown = visible;
        if visible {
            if island.show().is_ok() {
                popups.island_styled = false;
                place_island(popups);
            }
        } else {
            let _ = island.hide();
            closed = popups.island_open;
            popups.island_open = false;
            popups.pointer_inside = false;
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
    if closed {
        update_island_mode(app, ui);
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
