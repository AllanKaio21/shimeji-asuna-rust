//! Native window metadata and non-focus-stealing repositioning abstraction.
//!
//! Mirrors `NativeWindowApi.java` and `WindowsNativeWindowApi.java`.

use asuna_core::Rect;

/// Opaque native window handle wrapper (`HWND` as `isize`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WindowHandle(pub isize);

/// Snapshot of a desktop window's bounds, identity, and visibility state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    pub handle: WindowHandle,
    pub class_name: String,
    pub title: String,
    pub rect: Rect,
    pub maximized: bool,
    pub minimized: bool,
    pub visible: bool,
    pub owner_pid: u32,
}

/// Abstract window management contract enabling deterministic mock testing.
pub trait NativeWindowApi: Send + Sync {
    /// Returns metadata for the current foreground window, or `None` if unavailable.
    fn get_foreground_window_info(&self) -> Option<WindowInfo>;

    /// Returns the usable work area (excluding taskbar) of the monitor hosting `window`.
    fn get_monitor_work_area(&self, window: &WindowInfo) -> Option<Rect>;

    /// Returns the full monitor bounds hosting `window` (for fullscreen detection).
    fn get_monitor_full_bounds(&self, window: &WindowInfo) -> Option<Rect>;

    /// Repositions `handle` without resizing, changing Z-order, or stealing focus.
    fn move_window_no_focus(&self, handle: WindowHandle, x: i32, y: i32) -> bool;

    /// Returns the PID of the current process (to avoid nudging Shimeji's own windows).
    fn get_current_process_id(&self) -> u32;

    /// Reads the title of the currently focused window.
    fn read_active_window_title(&self) -> String {
        self.get_foreground_window_info()
            .map(|w| w.title)
            .unwrap_or_default()
    }
}

/// Windows implementation backed directly by `user32.dll` and `kernel32.dll`.
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsNativeWindowApi;

impl WindowsNativeWindowApi {
    /// Creates a new Windows native window API adapter.
    pub const fn new() -> Self {
        Self
    }
}

/// Enables Per-Monitor DPI Awareness v2 on Windows so screen coordinates match real pixels.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn enable_dpi_awareness() {
    use windows::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

#[cfg(not(windows))]
pub fn enable_dpi_awareness() {}

/// Attaches the process to its parent console (when compiled with `windows_subsystem = "windows"`).
///
/// Safe to call even when launched without a parent console (GUI / Explorer / Windows startup).
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn attach_parent_console() {
    use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

#[cfg(not(windows))]
pub fn attach_parent_console() {}

/// Convenience helper returning the active foreground window title.
pub fn read_active_window_title() -> String {
    WindowsNativeWindowApi::new().read_active_window_title()
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use super::*;
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetForegroundWindow, GetSystemMetrics, GetWindowRect, GetWindowTextW,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, SetWindowPos,
        SystemParametersInfoW, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN,
        SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_NOSIZE,
        SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };

    fn rect_from_win32(r: RECT) -> Rect {
        Rect::new(
            r.left,
            r.top,
            (r.right - r.left).max(0),
            (r.bottom - r.top).max(0),
        )
    }

    fn read_window_text(hwnd: HWND) -> String {
        let mut buf = [0u16; 512];
        let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
        if len <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..len as usize])
            .trim()
            .to_string()
    }

    fn read_class_name(hwnd: HWND) -> String {
        let mut buf = [0u16; 256];
        let len = unsafe { GetClassNameW(hwnd, &mut buf) };
        if len <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..len as usize])
            .trim()
            .to_string()
    }

    fn read_monitor_info(hwnd: HWND) -> Option<MONITORINFO> {
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        if monitor.is_invalid() {
            return None;
        }
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let ok = unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool();
        if ok {
            Some(info)
        } else {
            None
        }
    }

    fn fallback_work_area() -> Option<Rect> {
        let mut rect = RECT::default();
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some((&mut rect as *mut RECT).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        };
        if ok.is_ok() {
            let r = rect_from_win32(rect);
            if !r.is_empty() {
                return Some(r);
            }
        }
        fallback_screen_bounds()
    }

    fn fallback_screen_bounds() -> Option<Rect> {
        let w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
        let h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
        if w > 0 && h > 0 {
            Some(Rect::new(0, 0, w, h))
        } else {
            None
        }
    }

    impl WindowsNativeWindowApi {
        /// Returns the primary monitor's usable work area (excluding taskbar).
        pub fn get_primary_work_area(&self) -> Option<Rect> {
            fallback_work_area()
        }

        /// Returns the combined virtual desktop area across all monitors when `multiscreen` is enabled.
        pub fn get_virtual_work_area(&self) -> Option<Rect> {
            let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
            let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
            let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
            let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
            let pw = unsafe { GetSystemMetrics(SM_CXSCREEN) };
            let ph = unsafe { GetSystemMetrics(SM_CYSCREEN) };
            if vw <= 0 || vh <= 0 {
                return fallback_work_area();
            }
            if vw <= pw && vh <= ph {
                return fallback_work_area();
            }
            let taskbar_h = fallback_work_area()
                .map(|p| (ph - p.height).clamp(0, 120))
                .unwrap_or(40);
            Some(Rect::new(vx, vy, vw, (vh - taskbar_h).max(200)))
        }

        /// Returns either virtual multi-monitor bounds or primary monitor work area.
        pub fn get_work_area(&self, multiscreen: bool) -> Rect {
            let opt = if multiscreen {
                self.get_virtual_work_area()
            } else {
                self.get_primary_work_area()
            };
            opt.filter(|r| !r.is_empty())
                .unwrap_or_else(|| Rect::new(0, 0, 1920, 1040))
        }
    }

    impl NativeWindowApi for WindowsNativeWindowApi {
        fn get_foreground_window_info(&self) -> Option<WindowInfo> {
            let hwnd = unsafe { GetForegroundWindow() };
            if hwnd.is_invalid() {
                return None;
            }
            let mut rect = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
                return None;
            }
            let class_name = read_class_name(hwnd);
            let title = read_window_text(hwnd);
            let mut pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
            }
            let maximized = unsafe { IsZoomed(hwnd) }.as_bool();
            let minimized = unsafe { IsIconic(hwnd) }.as_bool();
            let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();

            Some(WindowInfo {
                handle: WindowHandle(hwnd.0 as isize),
                class_name,
                title,
                rect: rect_from_win32(rect),
                maximized,
                minimized,
                visible,
                owner_pid: pid,
            })
        }

        fn get_monitor_work_area(&self, window: &WindowInfo) -> Option<Rect> {
            if window.handle.0 != 0 {
                let hwnd = HWND(window.handle.0 as *mut core::ffi::c_void);
                if let Some(info) = read_monitor_info(hwnd) {
                    let r = rect_from_win32(info.rcWork);
                    if !r.is_empty() {
                        return Some(r);
                    }
                }
            }
            fallback_work_area()
        }

        fn get_monitor_full_bounds(&self, window: &WindowInfo) -> Option<Rect> {
            if window.handle.0 != 0 {
                let hwnd = HWND(window.handle.0 as *mut core::ffi::c_void);
                if let Some(info) = read_monitor_info(hwnd) {
                    let r = rect_from_win32(info.rcMonitor);
                    if !r.is_empty() {
                        return Some(r);
                    }
                }
            }
            fallback_screen_bounds()
        }

        fn move_window_no_focus(&self, handle: WindowHandle, x: i32, y: i32) -> bool {
            if handle.0 == 0 {
                return false;
            }
            let hwnd = HWND(handle.0 as *mut core::ffi::c_void);
            unsafe {
                SetWindowPos(
                    hwnd,
                    HWND::default(),
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                )
            }
            .is_ok()
        }

        fn get_current_process_id(&self) -> u32 {
            unsafe { GetCurrentProcessId() }
        }

        fn read_active_window_title(&self) -> String {
            let hwnd = unsafe { GetForegroundWindow() };
            if hwnd.is_invalid() {
                return String::new();
            }
            read_window_text(hwnd)
        }
    }
}

#[cfg(not(windows))]
impl WindowsNativeWindowApi {
    pub fn get_primary_work_area(&self) -> Option<Rect> {
        None
    }

    pub fn get_virtual_work_area(&self) -> Option<Rect> {
        None
    }

    pub fn get_work_area(&self, _multiscreen: bool) -> Rect {
        Rect::new(0, 0, 1920, 1040)
    }
}

#[cfg(not(windows))]
impl NativeWindowApi for WindowsNativeWindowApi {
    fn get_foreground_window_info(&self) -> Option<WindowInfo> {
        None
    }

    fn get_monitor_work_area(&self, _window: &WindowInfo) -> Option<Rect> {
        None
    }

    fn get_monitor_full_bounds(&self, _window: &WindowInfo) -> Option<Rect> {
        None
    }

    fn move_window_no_focus(&self, _handle: WindowHandle, _x: i32, _y: i32) -> bool {
        false
    }

    fn get_current_process_id(&self) -> u32 {
        std::process::id()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_area_queries_return_non_empty_rect() {
        let api = WindowsNativeWindowApi::new();
        assert!(!api.get_work_area(false).is_empty());
        assert!(!api.get_work_area(true).is_empty());
    }
}
