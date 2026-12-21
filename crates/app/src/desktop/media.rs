//! Windows media panel (title, artist, cover, ⏮ ⏯ ⏭ and progress next to the volume
//! indicator), via SystemMediaTransportControls. Once it is on, Windows also sends the
//! keyboard media keys here, even while the window is hidden. Port of `WindowsMediaControls`.

use super::Command;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::Duration;
use windows::Foundation::{TimeSpan, TypedEventHandler, Uri};
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs,
    SystemMediaTransportControls, SystemMediaTransportControlsButton,
    SystemMediaTransportControlsButtonPressedEventArgs,
    SystemMediaTransportControlsTimelineProperties,
};
use windows::Storage::Streams::RandomAccessStreamReference;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows::core::{HSTRING, Ref};

/// "Teclas Multimedia Globales": off, the media keys only work while Echo Music is in front.
static GLOBAL_KEYS: AtomicBool = AtomicBool::new(true);
/// Our window, to tell whether it is in front.
static WINDOW: AtomicIsize = AtomicIsize::new(0);

pub fn set_global_keys(on: bool) {
    GLOBAL_KEYS.store(on, Ordering::Relaxed);
}

fn keys_allowed() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    // SAFETY: a plain query with no arguments.
    GLOBAL_KEYS.load(Ordering::Relaxed)
        || unsafe { GetForegroundWindow() }.0 as isize == WINDOW.load(Ordering::Relaxed)
}

pub struct MediaPanel {
    controls: SystemMediaTransportControls,
    button_token: i64,
    seek_token: i64,
}

fn span(d: Duration) -> TimeSpan {
    TimeSpan {
        Duration: (d.as_nanos() / 100) as i64,
    }
}

impl MediaPanel {
    pub fn start(hwnd: isize) -> windows::core::Result<Self> {
        WINDOW.store(hwnd, Ordering::Relaxed);
        let interop = windows::core::factory::<
            SystemMediaTransportControls,
            ISystemMediaTransportControlsInterop,
        >()?;
        // SAFETY: `hwnd` is our live top-level window.
        let controls: SystemMediaTransportControls =
            unsafe { interop.GetForWindow(HWND(hwnd as _))? };
        controls.SetIsPlayEnabled(true)?;
        controls.SetIsPauseEnabled(true)?;
        controls.SetIsNextEnabled(true)?;
        controls.SetIsPreviousEnabled(true)?;
        controls.SetIsStopEnabled(true)?;
        controls.SetIsEnabled(false)?;
        let button_token = controls.ButtonPressed(&TypedEventHandler::new(
            |_, args: Ref<SystemMediaTransportControlsButtonPressedEventArgs>| {
                let command = match args.ok()?.Button()? {
                    SystemMediaTransportControlsButton::Play => Command::Play,
                    SystemMediaTransportControlsButton::Pause => Command::Pause,
                    SystemMediaTransportControlsButton::Next => Command::Next,
                    SystemMediaTransportControlsButton::Previous => Command::Previous,
                    SystemMediaTransportControlsButton::Stop => Command::Pause,
                    _ => return Ok(()),
                };
                if keys_allowed() {
                    super::command(command);
                }
                Ok(())
            },
        ))?;
        let seek_token = controls.PlaybackPositionChangeRequested(&TypedEventHandler::new(
            |_, args: Ref<PlaybackPositionChangeRequestedEventArgs>| {
                let ticks = args.ok()?.RequestedPlaybackPosition()?.Duration.max(0);
                super::command(Command::Seek(Duration::from_nanos(ticks as u64 * 100)));
                Ok(())
            },
        ))?;
        Ok(MediaPanel {
            controls,
            button_token,
            seek_token,
        })
    }

    /// `None` clears the panel (nothing playing).
    pub fn set_song(&self, song: Option<(&str, &str, Option<&str>)>) -> windows::core::Result<()> {
        let updater = self.controls.DisplayUpdater()?;
        let Some((title, artist, art)) = song else {
            updater.ClearAll()?;
            updater.Update()?;
            self.controls.SetIsEnabled(false)?;
            return Ok(());
        };
        updater.SetType(MediaPlaybackType::Music)?;
        let music = updater.MusicProperties()?;
        music.SetTitle(&HSTRING::from(title))?;
        music.SetArtist(&HSTRING::from(artist))?;
        match art.filter(|u| u.starts_with("https://")) {
            Some(url) => {
                let uri = Uri::CreateUri(&HSTRING::from(url))?;
                updater.SetThumbnail(&RandomAccessStreamReference::CreateFromUri(&uri)?)?;
            }
            None => updater.SetThumbnail(None)?,
        }
        updater.Update()?;
        self.controls.SetIsEnabled(true)?;
        Ok(())
    }

    pub fn set_playback(
        &self,
        playing: bool,
        position: Duration,
        duration: Duration,
    ) -> windows::core::Result<()> {
        self.controls.SetPlaybackStatus(if playing {
            MediaPlaybackStatus::Playing
        } else {
            MediaPlaybackStatus::Paused
        })?;
        if duration.is_zero() {
            return Ok(());
        }
        let timeline = SystemMediaTransportControlsTimelineProperties::new()?;
        timeline.SetStartTime(span(Duration::ZERO))?;
        timeline.SetMinSeekTime(span(Duration::ZERO))?;
        timeline.SetEndTime(span(duration))?;
        timeline.SetMaxSeekTime(span(duration))?;
        timeline.SetPosition(span(position.min(duration)))?;
        self.controls.UpdateTimelineProperties(&timeline)
    }
}

impl Drop for MediaPanel {
    fn drop(&mut self) {
        let _ = self.controls.RemoveButtonPressed(self.button_token);
        let _ = self
            .controls
            .RemovePlaybackPositionChangeRequested(self.seek_token);
        let _ = self.controls.SetIsEnabled(false);
    }
}
