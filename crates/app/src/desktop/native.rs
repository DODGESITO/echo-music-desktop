//! Win32 helpers for the small windows (mini player and island).

use std::cell::Cell;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, SYSTEMTIME, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateRoundRectRgn, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    SetWindowRgn,
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetSystemMetrics,
    GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, SM_CXSCREEN, SPI_GETWORKAREA,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
    SetWindowLongPtrW, SetWindowPos, SystemParametersInfoW, WM_NCACTIVATE, WM_NCCALCSIZE,
    WM_NCPAINT, WS_CAPTION, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
    WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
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

/// Clicks on the window don't take the focus away from the game or program in front, and
/// the window never shows a title bar.
pub fn make_no_activate(hwnd: isize) {
    let hwnd = hwnd as HWND;
    // SAFETY: style changes and a subclass on our own window, on its thread.
    unsafe {
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(
            hwnd,
            GWL_EXSTYLE,
            ex_style | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW) as isize,
        );
        // winit keeps the caption style on frameless windows and only hides it by sizing;
        // as a tool window, Windows then paints a small title bar over the content when the
        // window is clicked. Drop the style, and paint nothing outside the content at all
        // (winit puts the style back when the window is shown again).
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let frame =
            (WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX) as isize;
        SetWindowLongPtrW(hwnd, GWL_STYLE, (style & !frame) | WS_POPUP as isize);
        SetWindowSubclass(hwnd, Some(frameless_proc), FRAMELESS_ID, 0);
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED
                | SWP_NOMOVE
                | SWP_NOSIZE
                | SWP_NOZORDER
                | SWP_NOOWNERZORDER
                | SWP_NOACTIVATE,
        );
    }
}

const FRAMELESS_ID: usize = 0x4543_4650;

/// The whole window is content: no border, no title bar, never painted by Windows.
unsafe extern "system" fn frameless_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    match msg {
        WM_NCCALCSIZE if wparam != 0 => 0,
        WM_NCPAINT => 0,
        // TRUE lets the (de)activation happen without repainting a caption.
        WM_NCACTIVATE => 1,
        // SAFETY: forwards the same message to the next handler.
        _ => unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) },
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

/// Opens a web page in the default browser.
pub fn open_url(url: &str) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    if !url.starts_with("https://") {
        return;
    }
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (verb, target) = (wide("open"), wide(url));
    // SAFETY: both strings end in NUL and live until the call returns.
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// Flashes the taskbar button until the window is used.
pub fn flash(hwnd: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FLASHW_ALL, FLASHW_TIMERNOFG, FLASHWINFO, FlashWindowEx,
    };
    let info = FLASHWINFO {
        cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
        hwnd: hwnd as _,
        dwFlags: FLASHW_ALL | FLASHW_TIMERNOFG,
        uCount: 0,
        dwTimeout: 0,
    };
    // SAFETY: the struct is filled in and lives for the call.
    unsafe {
        FlashWindowEx(&info);
    }
}
