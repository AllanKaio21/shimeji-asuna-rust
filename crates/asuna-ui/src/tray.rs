//! Native Windows system tray icon (`Shell_NotifyIconW`) with guaranteed `Drop` cleanup.

use std::path::Path;
use std::sync::mpsc::Sender;

use crate::error::UiError;
use crate::menu::UiCommand;

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use super::*;
    use asuna_core::Point;
    use std::sync::Once;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
        NOTIFYICONDATAW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, GetCursorPos,
        GetWindowLongPtrW, LoadIconW, LoadImageW, RegisterClassW, SetWindowLongPtrW, GWLP_USERDATA,
        HICON, HWND_MESSAGE, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTSIZE, LR_LOADFROMFILE,
        WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW,
    };

    const WM_TRAY_CALLBACK: u32 = WM_APP + 1;
    const TRAY_CLASS: &str = "AsunaTrayMessageClass\0";
    static TRAY_ONCE: Once = Once::new();

    struct TrayUserData {
        tx: Sender<UiCommand>,
    }

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_TRAY_CALLBACK {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TrayUserData;
            if !ptr.is_null() {
                let mouse_msg = (lparam.0 & 0xFFFF) as u32;
                if mouse_msg == WM_RBUTTONUP {
                    let mut pt = POINT::default();
                    let pos = if GetCursorPos(&mut pt).is_ok() {
                        Point::new(pt.x, pt.y)
                    } else {
                        Point::default()
                    };
                    let _ = (*ptr).tx.send(UiCommand::TrayMenuRequested(pos));
                    return LRESULT(0);
                } else if mouse_msg == WM_LBUTTONUP {
                    let mut pt = POINT::default();
                    let pos = if GetCursorPos(&mut pt).is_ok() {
                        Point::new(pt.x, pt.y)
                    } else {
                        Point::default()
                    };
                    let _ = (*ptr).tx.send(UiCommand::OpenTrayPanel(pos));
                    return LRESULT(0);
                }
            }
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    fn ensure_class() {
        TRAY_ONCE.call_once(|| {
            let class_w: Vec<u16> = TRAY_CLASS.encode_utf16().collect();
            let hinst: HMODULE = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(tray_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(class_w.as_ptr()),
                ..Default::default()
            };
            let _ = unsafe { RegisterClassW(&wc) };
        });
    }

    fn load_icon(icon_path: &Path) -> (HICON, Option<HICON>) {
        if icon_path.is_file() {
            let mut wide: Vec<u16> = icon_path.to_string_lossy().encode_utf16().collect();
            wide.push(0);
            if let Ok(handle) = unsafe {
                LoadImageW(
                    None,
                    PCWSTR(wide.as_ptr()),
                    IMAGE_ICON,
                    0,
                    0,
                    LR_LOADFROMFILE | LR_DEFAULTSIZE,
                )
            } {
                if !handle.is_invalid() {
                    let h = HICON(handle.0);
                    return (h, Some(h));
                }
            }
        }
        let hinst: HMODULE = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
        if let Ok(h) = unsafe { LoadIconW(hinst, PCWSTR(1 as *const u16)) } {
            if !h.is_invalid() {
                return (h, None);
            }
        }
        let fallback = unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default();
        (fallback, None)
    }

    fn write_tooltip(dst: &mut [u16], tooltip: &str) {
        dst.fill(0);
        let tip_utf16: Vec<u16> = tooltip.encode_utf16().take(dst.len() - 1).collect();
        dst[..tip_utf16.len()].copy_from_slice(&tip_utf16);
    }

    pub struct TrayIcon {
        hwnd: HWND,
        userdata_ptr: *mut TrayUserData,
        nid: NOTIFYICONDATAW,
        owned_hicon: Option<HICON>,
        added: bool,
    }

    impl TrayIcon {
        pub fn create(
            icon_path: &Path,
            tooltip: &str,
            tx: Sender<UiCommand>,
        ) -> Result<Self, UiError> {
            ensure_class();
            let class_w: Vec<u16> = TRAY_CLASS.encode_utf16().collect();
            let title_w: Vec<u16> = "ShimejiTray\0".encode_utf16().collect();
            let hinst: HMODULE = unsafe { GetModuleHandleW(None) }.unwrap_or_default();

            let hwnd = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    PCWSTR(class_w.as_ptr()),
                    PCWSTR(title_w.as_ptr()),
                    WINDOW_STYLE(0),
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    None,
                    hinst,
                    None,
                )
            }
            .map_err(|e| UiError::Win32(format!("tray message window failed: {e}")))?;

            let userdata_ptr = Box::into_raw(Box::new(TrayUserData { tx }));
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, userdata_ptr as isize);
            }

            let (hicon, owned_hicon) = load_icon(icon_path);
            let mut nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: 1,
                uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
                uCallbackMessage: WM_TRAY_CALLBACK,
                hIcon: hicon,
                ..Default::default()
            };

            write_tooltip(&mut nid.szTip, tooltip);

            let added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool();
            Ok(Self {
                hwnd,
                userdata_ptr,
                nid,
                owned_hicon,
                added,
            })
        }

        pub fn update(&mut self, icon_path: &Path, tooltip: &str) {
            if let Some(prev) = self.owned_hicon.take() {
                unsafe {
                    let _ = DestroyIcon(prev);
                }
            }
            let (hicon, owned_hicon) = load_icon(icon_path);
            self.nid.hIcon = hicon;
            self.owned_hicon = owned_hicon;
            self.nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
            write_tooltip(&mut self.nid.szTip, tooltip);
            if self.added {
                unsafe {
                    let _ = Shell_NotifyIconW(NIM_MODIFY, &self.nid);
                }
            }
        }

        pub fn hwnd_raw(&self) -> isize {
            self.hwnd.0 as isize
        }
    }

    impl Drop for TrayIcon {
        fn drop(&mut self) {
            if self.added {
                unsafe {
                    let _ = Shell_NotifyIconW(NIM_DELETE, &self.nid);
                }
            }
            if let Some(hicon) = self.owned_hicon.take() {
                unsafe {
                    let _ = DestroyIcon(hicon);
                }
            }
            if !self.hwnd.is_invalid() {
                unsafe {
                    SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                    let _ = DestroyWindow(self.hwnd);
                }
            }
            if !self.userdata_ptr.is_null() {
                unsafe {
                    drop(Box::from_raw(self.userdata_ptr));
                }
                self.userdata_ptr = std::ptr::null_mut();
            }
        }
    }
}

#[cfg(windows)]
pub use imp::TrayIcon;

#[cfg(not(windows))]
pub struct TrayIcon;

#[cfg(not(windows))]
impl TrayIcon {
    pub fn create(
        _icon_path: &Path,
        _tooltip: &str,
        _tx: Sender<UiCommand>,
    ) -> Result<Self, UiError> {
        Ok(Self)
    }

    pub fn update(&mut self, _icon_path: &Path, _tooltip: &str) {}

    pub fn hwnd_raw(&self) -> isize {
        0
    }
}
