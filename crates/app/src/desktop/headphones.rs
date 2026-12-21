//! Pauses the music when the headphones (Bluetooth or wired) go away, so it doesn't jump to the
//! speakers, and goes on when the same ones come back within 30 minutes. Port of the Kotlin
//! `AudioDevices` / `HeadphoneWatcher` (Windows Core Audio).

use crate::{App, AppWindow, later, show_toast};
use audio::PlaybackState;
use std::thread;
use std::time::{Duration, Instant};
use store::Flag;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eMultimedia, eRender,
};
use windows::Win32::System::Com::StructuredStorage::{
    PropVariantClear, PropVariantToStringAlloc, PropVariantToUInt32,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, STGM_READ,
};
use windows::core::{GUID, PCWSTR};

/// One audio output of Windows.
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    id: String,
    name: String,
    /// DEVICE_STATE_*: 1 active.
    state: u32,
    /// "BTHENUM", "USB", "HDAUDIO"…
    enumerator: String,
    /// 1 speakers, 3 headphones, 5 headset…
    form_factor: u32,
}

impl Output {
    fn is_active(&self) -> bool {
        self.state == 1
    }

    /// Audio that only reaches the user's ears.
    fn is_personal(&self) -> bool {
        self.enumerator.to_uppercase().starts_with("BTH") || matches!(self.form_factor, 3 | 5)
    }
}

const DEVICE_PROPS: GUID = GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0);
const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: DEVICE_PROPS,
    pid: 14,
};
const ENUMERATOR_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: DEVICE_PROPS,
    pid: 24,
};
const FORM_FACTOR: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x1da5d803_d492_4edd_8c23_e0c0ffee7f0e),
    pid: 0,
};

/// What changed in the default output between two checks.
#[derive(Debug, PartialEq)]
enum Event {
    /// Headphones that were playing went away (not just another output picked by hand).
    PersonalGone(Output),
    Changed(Option<Output>),
}

fn track(
    last: &mut Option<Output>,
    now: Option<Output>,
    state_of: impl Fn(&str) -> u32,
) -> Option<Event> {
    if last.as_ref().map(|o| &o.id) == now.as_ref().map(|o| &o.id) {
        return None;
    }
    let previous = std::mem::replace(last, now.clone());
    match previous {
        Some(p) if p.is_personal() && state_of(&p.id) != 1 => Some(Event::PersonalGone(p)),
        _ => Some(Event::Changed(now)),
    }
}

struct Devices(IMMDeviceEnumerator);

impl Devices {
    fn new() -> Option<Self> {
        // SAFETY: plain COM setup on this worker thread.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .ok()
                .map(Devices)
        }
    }

    fn default_output(&self) -> Option<Output> {
        // SAFETY: COM calls on a live enumerator; strings are freed after copying.
        unsafe {
            let device = self.0.GetDefaultAudioEndpoint(eRender, eMultimedia).ok()?;
            describe(&device)
        }
    }

    fn state_of(&self, id: &str) -> u32 {
        let wide: Vec<u16> = id.encode_utf16().chain([0]).collect();
        // SAFETY: `wide` is a NUL-terminated id that lives through the call.
        unsafe {
            self.0
                .GetDevice(PCWSTR(wide.as_ptr()))
                .and_then(|d| d.GetState())
                .map_or(0, |s| s.0)
        }
    }
}

unsafe fn describe(device: &IMMDevice) -> Option<Output> {
    // SAFETY: the caller passes a live device; PWSTRs from COM are freed with CoTaskMemFree.
    unsafe {
        let raw = device.GetId().ok()?;
        let id = raw.to_string().ok()?;
        CoTaskMemFree(Some(raw.0 as *const _));
        let state = device.GetState().map_or(0, |s| s.0);
        let mut out = Output {
            name: id.clone(),
            id,
            state,
            enumerator: String::new(),
            form_factor: 0,
        };
        if let Ok(store) = device.OpenPropertyStore(STGM_READ) {
            let text = |key: &PROPERTYKEY| -> Option<String> {
                let mut value = store.GetValue(key).ok()?;
                let text = PropVariantToStringAlloc(&value).ok().and_then(|p| {
                    let s = p.to_string().ok();
                    CoTaskMemFree(Some(p.0 as *const _));
                    s
                });
                let _ = PropVariantClear(&mut value);
                text
            };
            if let Some(name) = text(&FRIENDLY_NAME) {
                out.name = name;
            }
            out.enumerator = text(&ENUMERATOR_NAME).unwrap_or_default();
            if let Ok(mut value) = store.GetValue(&FORM_FACTOR) {
                out.form_factor = PropVariantToUInt32(&value).unwrap_or(0);
                let _ = PropVariantClear(&mut value);
            }
        }
        Some(out)
    }
}

/// Output whose disconnection paused the music, and when.
#[derive(Default)]
pub struct Paused(Option<(String, Instant)>);

impl Paused {
    /// The user pressed play or pause: a later reconnection must not resume on its own.
    pub fn forget(&mut self) {
        self.0 = None;
    }
}

/// Watches the default output on its own thread (a check every second).
pub fn start() {
    thread::Builder::new()
        .name("headphones".into())
        .spawn(|| {
            let Some(devices) = Devices::new() else {
                log::warn!("headphones: no audio device enumerator");
                return;
            };
            let mut last = devices.default_output();
            loop {
                thread::sleep(Duration::from_secs(1));
                let now = devices.default_output();
                if let Some(event) = track(&mut last, now, |id| devices.state_of(id)) {
                    later(move |app, ui| on_event(app, ui, event));
                }
            }
        })
        .ok();
}

fn playing(app: &App) -> bool {
    app.engine.status().state == PlaybackState::Playing
}

fn on_event(app: &mut App, ui: &AppWindow, event: Event) {
    match event {
        Event::PersonalGone(device) => {
            if app.prefs.flag(Flag::PauseOnHeadphonesDisconnect) && playing(app) {
                app.engine.pause();
                app.headphones.0 = Some((device.id, Instant::now()));
                show_toast(
                    ui,
                    format!(
                        "Se desconectaron los audífonos ({}): música en pausa",
                        device.name
                    ),
                );
            }
        }
        Event::Changed(now) => {
            let Some((waiting, since)) = app.headphones.0.clone() else {
                return;
            };
            let Some(now) = now.filter(|o| o.id == waiting && o.is_active()) else {
                return;
            };
            app.headphones.0 = None;
            let recent = since.elapsed() < Duration::from_secs(30 * 60);
            if app.prefs.flag(Flag::ResumeOnHeadphonesReconnect) && recent && !playing(app) {
                app.engine.play();
                show_toast(
                    ui,
                    format!("Audífonos conectados ({}): continuando", now.name),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(id: &str, form_factor: u32) -> Output {
        Output {
            id: id.into(),
            name: id.into(),
            state: 1,
            enumerator: "USB".into(),
            form_factor,
        }
    }

    #[test]
    fn only_a_real_headphone_disconnection_pauses() {
        let mut last = Some(output("phones", 3));
        // Unplugged: the headphones are no longer active.
        let event = track(&mut last, Some(output("speakers", 1)), |_| 8);
        assert_eq!(event, Some(Event::PersonalGone(output("phones", 3))));
        // Picked the speakers by hand: the headphones are still active.
        let mut last = Some(output("phones", 3));
        let event = track(&mut last, Some(output("speakers", 1)), |_| 1);
        assert_eq!(event, Some(Event::Changed(Some(output("speakers", 1)))));
        // Same output: nothing.
        assert_eq!(track(&mut last, Some(output("speakers", 1)), |_| 1), None);
    }
}
