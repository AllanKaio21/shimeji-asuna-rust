//! Native Win32 per-pixel alpha transparent layered window (`UpdateLayeredWindow`).

use std::sync::mpsc::Sender;

use asuna_core::Point;
use asuna_engine::MascotId;

use crate::error::UiError;
use crate::menu::UiCommand;

/// Logical role assigned to a layered window so its `WndProc` emits semantic [`UiCommand`]s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowRole {
    Mascot(MascotId),
    SpeechBubble,
    StickyNote,
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use super::*;
    use std::sync::Once;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        COLORREF, HMODULE, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM,
    };
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
        SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
    use windows::Win32::UI::Shell::{DragFinish, HDROP};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW,
        LoadCursorW, LoadIconW, RegisterClassW, SetWindowLongPtrW, SetWindowPos, ShowWindow,
        UpdateLayeredWindow, CS_DBLCLKS, GWLP_USERDATA, HWND_TOPMOST, IDC_ARROW, IDI_APPLICATION,
        SWP_NOACTIVATE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WM_DROPFILES,
        WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONUP,
        WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };

    static CLASS_ONCE: Once = Once::new();
    const CLASS_NAME: &str = "AsunaLayeredWindowClass\0";

    struct WindowUserData {
        role: WindowRole,
        tx: Sender<UiCommand>,
        dragging: bool,
    }

    fn ensure_class_registered() {
        CLASS_ONCE.call_once(|| {
            let class_w: Vec<u16> = CLASS_NAME.encode_utf16().collect();
            let hinst: HMODULE = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
            let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
            let icon = unsafe { LoadIconW(hinst, PCWSTR(1 as *const u16)) }
                .or_else(|_| unsafe { LoadIconW(None, IDI_APPLICATION) })
                .unwrap_or_default();
            let wc = WNDCLASSW {
                style: CS_DBLCLKS,
                lpfnWndProc: Some(layered_wnd_proc),
                hInstance: hinst.into(),
                hIcon: icon,
                hCursor: cursor,
                lpszClassName: PCWSTR(class_w.as_ptr()),
                ..Default::default()
            };
            let _ = unsafe { RegisterClassW(&wc) };
        });
    }

    fn screen_cursor() -> Point {
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
            Point::new(pt.x, pt.y)
        } else {
            Point::default()
        }
    }

    unsafe extern "system" fn layered_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowUserData;
        if !ptr.is_null() {
            let ud = &mut *ptr;
            match msg {
                WM_LBUTTONDOWN => {
                    if let WindowRole::Mascot(id) = ud.role {
                        ud.dragging = true;
                        SetCapture(hwnd);
                        let _ = ud.tx.send(UiCommand::DragStart {
                            mascot_id: id,
                            cursor: screen_cursor(),
                        });
                        return LRESULT(0);
                    }
                }
                WM_MOUSEMOVE => {
                    if ud.dragging {
                        if let WindowRole::Mascot(id) = ud.role {
                            let _ = ud.tx.send(UiCommand::DragMove {
                                mascot_id: id,
                                cursor: screen_cursor(),
                            });
                            return LRESULT(0);
                        }
                    }
                }
                WM_LBUTTONUP => {
                    if ud.dragging {
                        ud.dragging = false;
                        let _ = ReleaseCapture();
                        if let WindowRole::Mascot(id) = ud.role {
                            let _ = ud.tx.send(UiCommand::DragEnd { mascot_id: id });
                            return LRESULT(0);
                        }
                    } else if matches!(ud.role, WindowRole::SpeechBubble) {
                        let _ = ud.tx.send(UiCommand::BubbleClicked);
                        return LRESULT(0);
                    } else if matches!(ud.role, WindowRole::StickyNote) {
                        let lx = (lparam.0 & 0xFFFF) as i16 as i32;
                        let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                        let _ = ud.tx.send(UiCommand::StickyNoteClicked(Point::new(lx, ly)));
                        return LRESULT(0);
                    }
                }
                WM_LBUTTONDBLCLK => {
                    if matches!(ud.role, WindowRole::StickyNote) {
                        let _ = ud.tx.send(UiCommand::StickyNoteDismissClicked);
                        return LRESULT(0);
                    }
                }
                WM_MBUTTONUP => {
                    if let WindowRole::Mascot(id) = ud.role {
                        let _ = ud.tx.send(UiCommand::MiddleClickMascot(id));
                        return LRESULT(0);
                    }
                }
                WM_RBUTTONUP => {
                    if let WindowRole::Mascot(id) = ud.role {
                        let _ = ud.tx.send(UiCommand::MascotMenuRequested {
                            mascot_id: id,
                            cursor: screen_cursor(),
                        });
                        return LRESULT(0);
                    } else if matches!(ud.role, WindowRole::StickyNote) {
                        let _ = ud.tx.send(UiCommand::StickyNoteDismissClicked);
                        return LRESULT(0);
                    }
                }
                WM_DROPFILES => {
                    let hdrop = HDROP(wparam.0 as *mut core::ffi::c_void);
                    let paths = crate::drop_target::extract_hdrop_paths(wparam.0 as isize);
                    DragFinish(hdrop);
                    if !paths.is_empty() {
                        let _ = ud.tx.send(UiCommand::FilesDropped(paths));
                    }
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    pub struct LayeredWindow {
        hwnd: HWND,
        userdata_ptr: *mut WindowUserData,
        mem_dc: HDC,
        dib: HBITMAP,
        dib_bits: *mut u8,
        dib_size: (u32, u32),
        visible: bool,
        position: Point,
        drop_registered: bool,
    }

    impl LayeredWindow {
        pub fn create(
            role: WindowRole,
            tx: Sender<UiCommand>,
            accept_drops: bool,
        ) -> Result<Self, UiError> {
            ensure_class_registered();
            let class_w: Vec<u16> = CLASS_NAME.encode_utf16().collect();
            let title_w: Vec<u16> = "Shimeji\0".encode_utf16().collect();
            let hinst: HMODULE = unsafe { GetModuleHandleW(None) }.unwrap_or_default();

            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    PCWSTR(class_w.as_ptr()),
                    PCWSTR(title_w.as_ptr()),
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    HWND::default(),
                    None,
                    hinst,
                    None,
                )
            }
            .map_err(|e| UiError::Win32(format!("CreateWindowExW failed: {e}")))?;

            let userdata = Box::new(WindowUserData {
                role,
                tx: tx.clone(),
                dragging: false,
            });
            let userdata_ptr = Box::into_raw(userdata);
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, userdata_ptr as isize);
            }

            let screen_dc = unsafe { GetDC(HWND::default()) };
            let mem_dc = unsafe { CreateCompatibleDC(screen_dc) };
            unsafe {
                ReleaseDC(HWND::default(), screen_dc);
            }

            let drop_registered = if accept_drops {
                crate::drop_target::register_drop_target(hwnd.0 as isize, tx)
            } else {
                false
            };

            Ok(Self {
                hwnd,
                userdata_ptr,
                mem_dc,
                dib: HBITMAP::default(),
                dib_bits: std::ptr::null_mut(),
                dib_size: (0, 0),
                visible: false,
                position: Point::default(),
                drop_registered,
            })
        }

        fn ensure_dib(&mut self, width: u32, height: u32) -> Result<(), UiError> {
            if self.dib_size == (width, height)
                && !self.dib.is_invalid()
                && !self.dib_bits.is_null()
            {
                return Ok(());
            }
            if !self.dib.is_invalid() {
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(self.dib.0));
                }
                self.dib = HBITMAP::default();
                self.dib_bits = std::ptr::null_mut();
            }

            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    // Negative height = top-down DIB matching MascotFrame and tiny-skia row order.
                    biHeight: -(height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };

            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let dib =
                unsafe { CreateDIBSection(self.mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) }
                    .map_err(|e| UiError::Win32(format!("CreateDIBSection failed: {e}")))?;

            unsafe {
                SelectObject(self.mem_dc, HGDIOBJ(dib.0));
            }
            self.dib = dib;
            self.dib_bits = bits.cast::<u8>();
            self.dib_size = (width, height);
            Ok(())
        }

        pub fn update_bgra(
            &mut self,
            screen_pos: Point,
            width: u32,
            height: u32,
            premul_bgra: &[u8],
        ) -> Result<(), UiError> {
            self.update_bgra_with_alpha(screen_pos, width, height, premul_bgra, 255)
        }

        pub fn update_bgra_with_alpha(
            &mut self,
            screen_pos: Point,
            width: u32,
            height: u32,
            premul_bgra: &[u8],
            alpha: u8,
        ) -> Result<(), UiError> {
            if width == 0 || height == 0 {
                return Ok(());
            }
            let expected = (width as usize) * (height as usize) * 4;
            if premul_bgra.len() < expected {
                return Err(UiError::Render(format!(
                    "BGRA buffer too small: got {}, expected {expected}",
                    premul_bgra.len()
                )));
            }

            self.ensure_dib(width, height)?;
            unsafe {
                std::ptr::copy_nonoverlapping(premul_bgra.as_ptr(), self.dib_bits, expected);
            }

            let dst_pos = POINT {
                x: screen_pos.x,
                y: screen_pos.y,
            };
            let size = SIZE {
                cx: width as i32,
                cy: height as i32,
            };
            let src_pos = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: alpha,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };

            let screen_dc = unsafe { GetDC(HWND::default()) };
            let res = unsafe {
                UpdateLayeredWindow(
                    self.hwnd,
                    screen_dc,
                    Some(&dst_pos),
                    Some(&size),
                    self.mem_dc,
                    Some(&src_pos),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                )
            };
            unsafe {
                ReleaseDC(HWND::default(), screen_dc);
            }
            res.map_err(|e| UiError::Win32(format!("UpdateLayeredWindow failed: {e}")))?;

            self.position = screen_pos;
            if !self.visible {
                self.show();
            }
            Ok(())
        }

        pub fn move_only(&mut self, screen_pos: Point) {
            if self.position == screen_pos || !self.visible {
                return;
            }
            let _ = unsafe {
                SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    screen_pos.x,
                    screen_pos.y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE,
                )
            };
            self.position = screen_pos;
        }

        pub fn show(&mut self) {
            if !self.visible {
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                }
                self.visible = true;
            }
        }

        pub fn hide(&mut self) {
            if self.visible {
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
                self.visible = false;
            }
        }

        pub fn is_visible(&self) -> bool {
            self.visible
        }

        pub fn hwnd_raw(&self) -> isize {
            self.hwnd.0 as isize
        }

        pub fn position(&self) -> Point {
            self.position
        }
    }

    impl Drop for LayeredWindow {
        fn drop(&mut self) {
            if self.drop_registered {
                crate::drop_target::revoke_drop_target(self.hwnd.0 as isize);
            }
            if !self.dib.is_invalid() {
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(self.dib.0));
                }
            }
            if !self.mem_dc.is_invalid() {
                unsafe {
                    let _ = DeleteDC(self.mem_dc);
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
pub use imp::LayeredWindow;

#[cfg(not(windows))]
pub struct LayeredWindow {
    visible: bool,
    position: Point,
}

#[cfg(not(windows))]
impl LayeredWindow {
    pub fn create(
        _role: WindowRole,
        _tx: Sender<UiCommand>,
        _accept_drops: bool,
    ) -> Result<Self, UiError> {
        Ok(Self {
            visible: false,
            position: Point::default(),
        })
    }

    pub fn update_bgra(
        &mut self,
        screen_pos: Point,
        width: u32,
        height: u32,
        premul_bgra: &[u8],
    ) -> Result<(), UiError> {
        self.update_bgra_with_alpha(screen_pos, width, height, premul_bgra, 255)
    }

    pub fn update_bgra_with_alpha(
        &mut self,
        screen_pos: Point,
        _width: u32,
        _height: u32,
        _premul_bgra: &[u8],
        _alpha: u8,
    ) -> Result<(), UiError> {
        self.position = screen_pos;
        self.visible = true;
        Ok(())
    }

    pub fn move_only(&mut self, screen_pos: Point) {
        self.position = screen_pos;
    }

    pub fn show(&mut self) {
        self.visible = true;
    }

    pub fn hide(&mut self) {
        self.visible = false;
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn hwnd_raw(&self) -> isize {
        0
    }

    pub fn position(&self) -> Point {
        self.position
    }
}
