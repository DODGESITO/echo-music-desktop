//! ⏮ ⏯ ⏭ under the window preview that Windows shows when the mouse is over the taskbar
//! button (ITaskbarList3 thumbnail toolbar). Clicks arrive as WM_COMMAND, so the window
//! procedure is subclassed. Port of the Kotlin `TaskbarButtons`.

use super::Command;
use std::cell::RefCell;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject, HBITMAP,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Shell::{
    DefSubclassProc, ITaskbarList3, SetWindowSubclass, THB_FLAGS, THB_ICON, THB_TOOLTIP,
    THBF_ENABLED, THBN_CLICKED, THUMBBUTTON, TaskbarList,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, GetSystemMetrics, HICON, ICONINFO, RegisterWindowMessageW, SM_CXSMICON,
    WM_COMMAND,
};
use windows::core::w;

const ID_PREVIOUS: u32 = 1;
const ID_PLAY_PAUSE: u32 = 2;
const ID_NEXT: u32 = 3;

struct Buttons {
    hwnd: HWND,
    list: ITaskbarList3,
    /// previous, play, pause, next
    icons: [HICON; 4],
    playing: bool,
    added: bool,
}

thread_local! {
    // UI thread only: the window procedure runs there too.
    static BUTTONS: RefCell<Option<Buttons>> = const { RefCell::new(None) };
    static TASKBAR_CREATED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

pub fn install(hwnd: isize) -> windows::core::Result<()> {
    let hwnd = HWND(hwnd as _);
    // SAFETY: COM calls on the UI thread; the subclass lives as long as the window.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let list: ITaskbarList3 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
        list.HrInit()?;
        TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarButtonCreated")));
        let size = GetSystemMetrics(SM_CXSMICON).clamp(16, 64) as usize;
        let icons = [
            make_icon(size, Glyph::Previous)?,
            make_icon(size, Glyph::Play)?,
            make_icon(size, Glyph::Pause)?,
            make_icon(size, Glyph::Next)?,
        ];
        let _ = SetWindowSubclass(hwnd, Some(window_proc), 0xEC40, 0);
        BUTTONS.set(Some(Buttons {
            hwnd,
            list,
            icons,
            playing: false,
            added: false,
        }));
    }
    // The window already has its taskbar button: add them now.
    apply();
    Ok(())
}

pub fn set_playing(playing: bool) {
    let changed = BUTTONS.with_borrow_mut(|b| match b {
        Some(b) if b.playing != playing => {
            b.playing = playing;
            true
        }
        _ => false,
    });
    if changed {
        apply();
    }
}

fn tip(text: &str) -> [u16; 260] {
    let mut out = [0u16; 260];
    for (slot, c) in out.iter_mut().zip(text.encode_utf16().take(259)) {
        *slot = c;
    }
    out
}

/// Adds the buttons, or updates them once added.
fn apply() {
    BUTTONS.with_borrow_mut(|state| {
        let Some(b) = state else { return };
        let button = |id, icon, text: &str| THUMBBUTTON {
            dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
            iId: id,
            iBitmap: 0,
            hIcon: icon,
            szTip: tip(text),
            dwFlags: THBF_ENABLED,
        };
        let buttons = [
            button(ID_PREVIOUS, b.icons[0], "Anterior"),
            if b.playing {
                button(ID_PLAY_PAUSE, b.icons[2], "Pausar")
            } else {
                button(ID_PLAY_PAUSE, b.icons[1], "Reproducir")
            },
            button(ID_NEXT, b.icons[3], "Siguiente"),
        ];
        // SAFETY: valid window and icons.
        unsafe {
            if !b.added {
                b.added = b.list.ThumbBarAddButtons(b.hwnd, &buttons).is_ok();
            } else if b.list.ThumbBarUpdateButtons(b.hwnd, &buttons).is_err() {
                b.added = false;
            }
        }
    });
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if msg == WM_COMMAND && ((wparam.0 >> 16) & 0xFFFF) as u32 == THBN_CLICKED {
        let command = match (wparam.0 & 0xFFFF) as u32 {
            ID_PREVIOUS => Some(Command::Previous),
            ID_PLAY_PAUSE => Some(Command::Toggle),
            ID_NEXT => Some(Command::Next),
            _ => None,
        };
        if let Some(command) = command {
            super::command(command);
            return LRESULT(0);
        }
    }
    if msg != 0 && msg == TASKBAR_CREATED.get() {
        // The taskbar button was (re)created, e.g. the window was shown again: add them again.
        BUTTONS.with_borrow_mut(|b| {
            if let Some(b) = b {
                b.added = false;
            }
        });
        let _ = slint::invoke_from_event_loop(apply);
    }
    // SAFETY: forwarding to the original window procedure.
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

#[derive(Clone, Copy)]
enum Glyph {
    Previous,
    Play,
    Pause,
    Next,
}

/// Convex shapes in a 0..1 square.
fn shapes(glyph: Glyph) -> Vec<Vec<(f32, f32)>> {
    let rect = |x0: f32, y0: f32, x1: f32, y1: f32| vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
    match glyph {
        Glyph::Play => vec![vec![(0.3, 0.18), (0.82, 0.5), (0.3, 0.82)]],
        Glyph::Pause => vec![rect(0.26, 0.2, 0.42, 0.8), rect(0.58, 0.2, 0.74, 0.8)],
        Glyph::Next => vec![
            vec![(0.2, 0.22), (0.62, 0.5), (0.2, 0.78)],
            rect(0.64, 0.22, 0.78, 0.78),
        ],
        Glyph::Previous => vec![
            vec![(0.8, 0.22), (0.8, 0.78), (0.38, 0.5)],
            rect(0.22, 0.22, 0.36, 0.78),
        ],
    }
}

fn inside(poly: &[(f32, f32)], x: f32, y: f32) -> bool {
    let mut sign = 0.0f32;
    for i in 0..poly.len() {
        let (ax, ay) = poly[i];
        let (bx, by) = poly[(i + 1) % poly.len()];
        let cross = (bx - ax) * (y - ay) - (by - ay) * (x - ax);
        if cross != 0.0 {
            if sign != 0.0 && cross.signum() != sign {
                return false;
            }
            sign = cross.signum();
        }
    }
    true
}

/// White glyph on transparent, anti-aliased with 4×4 samples per pixel. BGRA, top-down.
fn draw(size: usize, glyph: Glyph) -> Vec<u8> {
    let polys = shapes(glyph);
    let mut pixels = vec![0u8; size * size * 4];
    for py in 0..size {
        for px in 0..size {
            let mut hits = 0;
            for sy in 0..4 {
                for sx in 0..4 {
                    let x = (px as f32 + (sx as f32 + 0.5) / 4.0) / size as f32;
                    let y = (py as f32 + (sy as f32 + 0.5) / 4.0) / size as f32;
                    if polys.iter().any(|p| inside(p, x, y)) {
                        hits += 1;
                    }
                }
            }
            let i = (py * size + px) * 4;
            pixels[i..i + 3].fill(255);
            pixels[i + 3] = (hits * 255 / 16) as u8;
        }
    }
    pixels
}

unsafe fn make_icon(size: usize, glyph: Glyph) -> windows::core::Result<HICON> {
    let pixels = draw(size, glyph);
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size as i32,
            biHeight: -(size as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    // SAFETY: the DIB holds size×size BGRA pixels, the copy fits exactly; bitmaps are freed
    // after the icon (which keeps its own copy) is made.
    unsafe {
        let color: HBITMAP = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast(), pixels.len());
        let mask = CreateBitmap(size as i32, size as i32, 1, 1, None);
        let icon = CreateIconIndirect(&ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        });
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn play_glyph_is_filled_in_the_middle_only() {
        let px = super::draw(16, super::Glyph::Play);
        let alpha = |x: usize, y: usize| px[(y * 16 + x) * 4 + 3];
        assert_eq!(alpha(8, 8), 255);
        assert_eq!(alpha(0, 0), 0);
        assert_eq!(alpha(15, 15), 0);
    }
}
