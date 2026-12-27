//! Windows integration: tray, single instance, start with Windows, closing to the tray, and
//! (in submodules) the Windows media panel, taskbar buttons, Discord, mini player and island.

mod discord;
#[cfg(windows)]
pub mod folder;
#[cfg(windows)]
pub mod headphones;
#[cfg(windows)]
mod media;
#[cfg(windows)]
pub mod native;
#[cfg(windows)]
pub mod popups;
#[cfg(windows)]
pub mod registry;
pub mod single;
pub mod startup;
#[cfg(windows)]
mod taskbar;

use crate::{App, AppWindow, Tray, with_app};
use slint::ComponentHandle;
use std::time::{Duration, Instant};
use store::Flag;

/// How often the media panel's progress is refreshed while playing (it also moves on its own).
const TIMELINE_EVERY: Duration = Duration::from_secs(5);

/// Tray icon, media panel, taskbar buttons and window state.
#[derive(Default)]
pub struct Desktop {
    tray: Option<Tray>,
    window_visible: bool,
    /// What the tray shows now, so it is only updated on changes.
    shown: Option<(String, bool, bool)>,
    /// The media panel and taskbar buttons start once the window has a native handle.
    native_tried: bool,
    #[cfg(windows)]
    media: Option<media::MediaPanel>,
    /// Song id in the media panel.
    media_song: Option<String>,
    media_playing: bool,
    /// Position last sent to the panel and when.
    media_position: Option<(Duration, Instant)>,
    /// Volume before "M" muted it.
    muted_volume: Option<f32>,
    #[cfg(windows)]
    popups: popups::Popups,
    discord: discord::Presence,
    /// Song id, playing, and when/where the position was, as last sent to Discord.
    discord_sent: Option<(String, bool, Duration, Instant)>,
    discord_cleared: bool,
}

impl Desktop {
    pub fn is_window_visible(&self) -> bool {
        self.window_visible
    }
}

/// Player actions from the tray, media panel, media keys and taskbar buttons.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Seek(Duration),
}

/// Runs a player action on the UI thread (callable from any thread).
pub fn command(command: Command) {
    let _ = slint::invoke_from_event_loop(move || run_command(command));
}

fn run_command(command: Command) {
    let Some((ui, duration)) = with_app(|app, _| {
        let duration = app
            .engine
            .status()
            .duration
            .or_else(|| app.queue.current().and_then(|s| s.duration));
        app.ui.upgrade().map(|ui| (ui, duration))
    })
    .flatten() else {
        return;
    };
    match command {
        Command::Play if !ui.get_playing() => ui.invoke_toggle_play(),
        Command::Pause if ui.get_playing() => ui.invoke_toggle_play(),
        Command::Play | Command::Pause => {}
        Command::Toggle => ui.invoke_toggle_play(),
        Command::Next => ui.invoke_next(),
        Command::Previous => ui.invoke_previous(),
        Command::Seek(at) => {
            if let Some(d) = duration.filter(|d| !d.is_zero()) {
                ui.invoke_seek(at.as_secs_f32() / d.as_secs_f32());
            }
        }
    }
}

/// True for an installed copy (not one run from a `target` build folder).
pub fn is_installed() -> bool {
    std::env::current_exe().is_ok_and(|exe| {
        !exe.components()
            .any(|c| c.as_os_str().eq_ignore_ascii_case("target"))
    })
}

/// The window's native handle (HWND), once it has been shown.
#[cfg(windows)]
pub fn hwnd(window: &slint::Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = window.window_handle();
    match handle.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

/// Sets up the tray and closing to the tray. `visible`: false when started in the tray.
pub fn init(app: &mut App, ui: &AppWindow, visible: bool) {
    app.desktop.window_visible = visible;
    match Tray::new() {
        Ok(tray) => {
            wire_tray(&tray, ui);
            app.desktop.tray = Some(tray);
        }
        Err(e) => log::warn!("tray: {e}"),
    }
    ui.window().on_close_requested(|| {
        with_app(|app, ui| {
            if app.prefs.flag(Flag::MinimizeToTray) && app.desktop.tray.is_some() {
                hide_window(app, ui);
            } else {
                slint::quit_event_loop().ok();
            }
        });
        slint::CloseRequestResponse::HideWindow
    });
    startup::refresh(app.prefs.flag(Flag::StartMinimized));
    #[cfg(windows)]
    popups::update_island_setting(app, ui);
    show_settings(app, ui);
    sync(app, ui);
}

fn wire_tray(tray: &Tray, ui: &AppWindow) {
    let weak = ui.as_weak();
    let call = move |f: fn(&AppWindow)| {
        let weak = weak.clone();
        move || {
            if let Some(ui) = weak.upgrade() {
                f(&ui);
            }
        }
    };
    tray.on_toggle_play(call(|ui| ui.invoke_toggle_play()));
    tray.on_next(call(|ui| ui.invoke_next()));
    tray.on_previous(call(|ui| ui.invoke_previous()));
    tray.on_show_window(|| {
        with_app(show_window);
    });
    tray.on_toggle_window(|| {
        with_app(|app, ui| {
            if app.desktop.window_visible {
                hide_window(app, ui);
            } else {
                show_window(app, ui);
            }
        });
    });
    tray.on_toggle_mini(|| {
        #[cfg(windows)]
        with_app(|app, ui| {
            popups::toggle_mini(app, ui);
            sync(app, ui);
        });
    });
    tray.on_quit(|| {
        slint::quit_event_loop().ok();
    });
}

/// Shows the window and brings it to the front (from the tray or a second launch).
pub fn show_window(app: &mut App, ui: &AppWindow) {
    app.desktop.window_visible = true;
    #[cfg(windows)]
    popups::close_mini(app);
    if let Err(e) = ui.show() {
        log::warn!("show window: {e}");
    }
    ui.window().set_minimized(false);
    #[cfg(windows)]
    if let Some(hwnd) = hwnd(ui.window()) {
        bring_to_front(hwnd);
    }
    sync(app, ui);
}

/// Something needs the user (a phone asking to pair): shows the window, but over a game or a
/// full-screen video it only flashes the taskbar button instead of taking the focus.
pub fn ask_attention(app: &mut App, ui: &AppWindow) {
    #[cfg(windows)]
    if native::fullscreen_app_running() || popups::test_mode() {
        app.desktop.window_visible = true;
        let _ = ui.show();
        if let Some(hwnd) = hwnd(ui.window()) {
            native::flash(hwnd);
        }
        sync(app, ui);
        return;
    }
    show_window(app, ui);
}

pub fn hide_window(app: &mut App, ui: &AppWindow) {
    app.desktop.window_visible = false;
    let _ = ui.hide();
    sync(app, ui);
}

#[cfg(windows)]
fn bring_to_front(hwnd: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SW_RESTORE, SetForegroundWindow, ShowWindow,
    };
    // SAFETY: plain calls on our own window handle.
    unsafe {
        ShowWindow(hwnd as _, SW_RESTORE);
        SetForegroundWindow(hwnd as _);
    }
}

/// Fills the "Ventana y sistema" switches in Ajustes.
pub fn show_settings(app: &App, ui: &AppWindow) {
    let p = &app.prefs;
    ui.set_sys_tray(p.flag(Flag::MinimizeToTray));
    ui.set_sys_startup(startup::is_enabled());
    ui.set_sys_startup_supported(startup::is_supported());
    ui.set_sys_start_minimized(p.flag(Flag::StartMinimized));
    ui.set_sys_island(p.flag(Flag::DynamicIsland));
    ui.set_sys_island_fullscreen(p.flag(Flag::IslandHideFullscreen));
    ui.set_sys_island_idle(p.flag(Flag::IslandShowIdle));
    ui.set_sys_discord(p.flag(Flag::DiscordPresence));
    ui.set_sys_media_keys(p.flag(Flag::GlobalMediaKeys));
    ui.set_sys_headphones_pause(p.flag(Flag::PauseOnHeadphonesDisconnect));
    ui.set_sys_headphones_resume(p.flag(Flag::ResumeOnHeadphonesReconnect));
    #[cfg(windows)]
    media::set_global_keys(p.flag(Flag::GlobalMediaKeys));
}

/// A switch in "Ventana y sistema" changed.
pub fn options_changed(app: &mut App, ui: &AppWindow) {
    let p = &mut app.prefs;
    p.set_flag(Flag::MinimizeToTray, ui.get_sys_tray());
    p.set_flag(Flag::StartMinimized, ui.get_sys_start_minimized());
    p.set_flag(Flag::DynamicIsland, ui.get_sys_island());
    p.set_flag(Flag::IslandHideFullscreen, ui.get_sys_island_fullscreen());
    p.set_flag(Flag::IslandShowIdle, ui.get_sys_island_idle());
    p.set_flag(Flag::DiscordPresence, ui.get_sys_discord());
    p.set_flag(Flag::GlobalMediaKeys, ui.get_sys_media_keys());
    p.set_flag(
        Flag::PauseOnHeadphonesDisconnect,
        ui.get_sys_headphones_pause(),
    );
    p.set_flag(
        Flag::ResumeOnHeadphonesReconnect,
        ui.get_sys_headphones_resume(),
    );
    app.prefs_dirty = true;
    let wanted = ui.get_sys_startup();
    if wanted != startup::is_enabled()
        && !startup::set_enabled(wanted, app.prefs.flag(Flag::StartMinimized))
    {
        crate::show_toast(ui, "No se pudo cambiar el inicio con Windows.".into());
    }
    startup::refresh(app.prefs.flag(Flag::StartMinimized));
    #[cfg(windows)]
    popups::update_island_setting(app, ui);
    show_settings(app, ui);
}

/// Runs `f` with the window after the current `with_app` call ends (UI callbacks use it too).
pub fn after(ui: &AppWindow, f: impl FnOnce(&AppWindow) + Send + 'static) {
    let weak = ui.as_weak();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            f(&ui);
        }
    });
}

/// Keyboard shortcuts handled here (the rest are wired in the .slint file).
pub fn shortcut(app: &mut App, ui: &AppWindow, name: &str) {
    const STEP: f32 = 0.05;
    let seek_by = |seconds: f32| {
        let status = app.engine.status();
        if let Some(d) = status.duration.filter(|d| !d.is_zero()) {
            let at = (status.position.as_secs_f32() + seconds).clamp(0.0, d.as_secs_f32());
            let fraction = at / d.as_secs_f32();
            after(ui, move |ui| ui.invoke_seek(fraction));
        }
    };
    let set_volume = |volume: f32| {
        ui.set_volume(volume);
        after(ui, move |ui| ui.invoke_volume_changed(volume));
    };
    match name {
        "toggle" => after(ui, |ui| ui.invoke_toggle_play()),
        "forward" => seek_by(5.0),
        "rewind" => seek_by(-5.0),
        "louder" | "quieter" => {
            let step = if name == "louder" { STEP } else { -STEP };
            app.desktop.muted_volume = None;
            set_volume((ui.get_volume() + step).clamp(0.0, 1.0));
        }
        "mute" => match app.desktop.muted_volume.take() {
            Some(previous) => set_volume(previous),
            None => {
                app.desktop.muted_volume = Some(ui.get_volume());
                set_volume(0.0);
            }
        },
        "hide" => hide_window(app, ui),
        #[cfg(windows)]
        "mini" => popups::toggle_mini(app, ui),
        "quit" => {
            slint::quit_event_loop().ok();
        }
        _ => {}
    }
}

/// Keeps the tray, media panel and taskbar in step with the player. Cheap when nothing
/// changed; called from the status timer.
pub fn sync(app: &mut App, ui: &AppWindow) {
    sync_tray(app, ui);
    sync_discord(app, ui);
    #[cfg(windows)]
    {
        sync_native(app, ui);
        popups::sync(app, ui);
    }
}

#[cfg(windows)]
fn sync_native(app: &mut App, ui: &AppWindow) {
    if !app.desktop.native_tried {
        let Some(hwnd) = hwnd(ui.window()) else {
            return;
        };
        app.desktop.native_tried = true;
        match media::MediaPanel::start(hwnd) {
            Ok(panel) => app.desktop.media = Some(panel),
            Err(e) => log::warn!("media panel: {e}"),
        }
        if let Err(e) = taskbar::install(hwnd) {
            log::warn!("taskbar buttons: {e}");
        }
    }
    let playing = ui.get_playing();
    taskbar::set_playing(playing);
    let Some(panel) = &app.desktop.media else {
        return;
    };

    let song = app.queue.current();
    let id = song.map(|s| s.video_id.clone());
    if id != app.desktop.media_song {
        let art = song
            .and_then(|s| s.thumbnail.as_deref())
            .map(|u| ytmusic::resize_thumbnail(u, 544));
        let shown = song.map(|s| (s.title.as_str(), s.artists.join(", "), art));
        let result = panel.set_song(
            shown
                .as_ref()
                .map(|(t, a, art)| (*t, a.as_str(), art.as_deref())),
        );
        if let Err(e) = result {
            log::warn!("media panel: {e}");
        }
        app.desktop.media_song = id;
        app.desktop.media_position = None;
    }
    if app.desktop.media_song.is_none() {
        return;
    }
    let status = app.engine.status();
    let position = app.resume.unwrap_or(status.position);
    let duration = status
        .duration
        .or_else(|| song.and_then(|s| s.duration))
        .unwrap_or_default();
    // Send on play/pause, a jump (seek) or every few seconds.
    let due = match app.desktop.media_position {
        None => true,
        Some((sent, at)) => {
            let expected = if app.desktop.media_playing {
                sent + at.elapsed()
            } else {
                sent
            };
            let drift = position.abs_diff(expected);
            playing != app.desktop.media_playing
                || drift > Duration::from_secs(2)
                || (playing && at.elapsed() > TIMELINE_EVERY)
        }
    };
    if due {
        if let Err(e) = panel.set_playback(playing, position, duration) {
            log::warn!("media panel: {e}");
        }
        app.desktop.media_playing = playing;
        app.desktop.media_position = Some((position, Instant::now()));
    }
}

fn sync_discord(app: &mut App, ui: &AppWindow) {
    let desktop = &mut app.desktop;
    let song = app
        .queue
        .current()
        .filter(|_| app.prefs.flag(Flag::DiscordPresence));
    let Some(song) = song else {
        if !desktop.discord_cleared {
            desktop.discord.set(None);
            desktop.discord_cleared = true;
            desktop.discord_sent = None;
        }
        return;
    };
    let playing = ui.get_playing();
    let status = app.engine.status();
    let position = app.resume.unwrap_or(status.position);
    // Send on a new song, play/pause, or a seek (the timer in Discord runs on its own).
    let due = match &desktop.discord_sent {
        None => true,
        Some((id, was_playing, at, when)) => {
            let expected = if *was_playing {
                *at + when.elapsed()
            } else {
                *at
            };
            *id != song.video_id
                || *was_playing != playing
                || position.abs_diff(expected) > Duration::from_secs(3)
        }
    };
    if !due {
        return;
    }
    desktop.discord.set(Some(discord::Activity {
        title: song.title.clone(),
        artist: song.artists.join(", "),
        playing,
        position,
        duration: status.duration.or(song.duration).unwrap_or_default(),
        art_url: song
            .thumbnail
            .as_deref()
            .filter(|u| u.starts_with("https://"))
            .map(|u| ytmusic::resize_thumbnail(u, 512)),
    }));
    desktop.discord_sent = Some((song.video_id.clone(), playing, position, Instant::now()));
    desktop.discord_cleared = false;
}

fn sync_tray(app: &mut App, ui: &AppWindow) {
    let song = app
        .queue
        .current()
        .map(|s| crate::short(&s.title, 60))
        .unwrap_or_default();
    let playing = ui.get_playing();
    let state = (song, playing, app.desktop.window_visible);
    #[cfg(windows)]
    let mini = popups::mini_open(app);
    #[cfg(not(windows))]
    let mini = false;
    if let Some(tray) = &app.desktop.tray {
        tray.set_mini_open(mini);
    }
    if app.desktop.shown.as_ref() == Some(&state) {
        return;
    }
    if let Some(tray) = &app.desktop.tray {
        tray.set_song(state.0.as_str().into());
        tray.set_has_song(app.queue.current().is_some());
        tray.set_playing(state.1);
        tray.set_window_visible(state.2);
    }
    app.desktop.shown = Some(state);
}
