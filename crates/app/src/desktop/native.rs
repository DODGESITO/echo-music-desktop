//! Win32 helpers for the small windows (mini player and island).

use std::cell::Cell;
use windows_sys::Win32::Foundation::{HWND, RECT, SYSTEMTIME};
use windows_sys::Win32::Graphics::Gdi::{
    CreateRoundRectRgn, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    SetWindowRgn,
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetClassNameW, GetForegroundWindow, GetSystemMetrics, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, SM_CXSCREEN, SPI_GETWORKAREA, SetWindowLongPtrW,
    SystemParametersInfoW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};

thread_local! {
    /// Set while the mini player or island is created, so the window hook makes it a quiet
    /// popup (no focus stealing, no taskbar button).
    static CREATING_POPUP: Cell<bool> = const { Cell::new(false) };
}

/// Creates a popup window with `make` (see [`adjust_attributes`]).
pub fn create_popup<T>(make: impl FnOnce() -> T) -> T {
    CREATING_POPUP.set(true);
    let made = make();
    CREATING_POPUP.set(false);
    made
}

/// Slint's window hook: popups are not activated when they appear and have no taskbar button.
pub fn adjust_attributes(
    attributes: slint::winit_030::winit::window::WindowAttributes,
) -> slint::winit_030::winit::window::WindowAttributes {
    use slint::winit_030::winit::platform::windows::WindowAttributesExtWindows;
    if !CREATING_POPUP.get() {
        return attributes;
    }
    attributes.with_active(false).with_skip_taskbar(true)
}

/// Clicks on the window don't take the focus away from the game or program in front.
pub fn make_no_activate(hwnd: isize) {
    // SAFETY: style change on our own window.
    unsafe {
        let style = GetWindowLongPtrW(hwnd as HWND, GWL_EXSTYLE);
        SetWindowLongPtrW(
            hwnd as HWND,
            GWL_EXSTYLE,
            style | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW) as isize,
        );
    }
}

/// Rounds the window's corners (physical pixels). `top_square`: only the bottom ones, for
/// the island that hangs from the top of the screen.
pub fn round(hwnd: isize, width: i32, height: i32, radius: i32, top_square: bool) {
    let top = if top_square { -radius * 2 } else { 0 };
    // SAFETY: the system owns the region once it is set.
    unsafe {
        let region = CreateRoundRectRgn(0, top, width + 1, height + 1, radius * 2, radius * 2);
        SetWindowRgn(hwnd as HWND, region, 1);
    }
}

/// Width of the primary screen (physical pixels).
pub fn screen_width() -> i32 {
    // SAFETY: plain query.
    unsafe { GetSystemMetrics(SM_CXSCREEN) }
}

/// Usable area of the primary screen, without the taskbar (physical pixels).
pub fn work_area() -> (i32, i32, i32, i32) {
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: `rect` is the RECT the call fills.
    unsafe {
        SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut rect as *mut RECT).cast(), 0);
    }
    (rect.left, rect.top, rect.right, rect.bottom)
}

/// "14:05", local time.
pub fn clock() -> String {
    // SAFETY: `now` is the SYSTEMTIME the call fills.
    let now = unsafe {
        let mut now = std::mem::zeroed::<SYSTEMTIME>();
        GetLocalTime(&mut now);
        now
    };
    format!("{:02}:{:02}", now.wHour, now.wMinute)
}

/// A game, video or presentation covers a whole screen (not the desktop or the taskbar).
/// Port of the Kotlin `IslandWindowSupport.isFullScreenAppRunning`.
pub fn fullscreen_app_running() -> bool {
    // SAFETY: read-only queries on the foreground window.
    unsafe {
        let window = GetForegroundWindow();
        if window.is_null() {
            return false;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(window, &mut pid);
        if pid == GetCurrentProcessId() {
            return false;
        }
        let mut class = [0u16; 64];
        let len = GetClassNameW(window, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
        let class = String::from_utf16_lossy(&class[..len]);
        if [
            "Progman",
            "WorkerW",
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
        ]
        .contains(&class.as_str())
        {
            return false;
        }
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if GetWindowRect(window, &mut rect) == 0 {
            return false;
        }
        let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            rcMonitor: rect,
            rcWork: rect,
            dwFlags: 0,
        };
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return false;
        }
        let m = info.rcMonitor;
        rect.left <= m.left && rect.top <= m.top && rect.right >= m.right && rect.bottom >= m.bottom
    }
}
