//! Lightweight native Win32 modal input dialog for creating/editing sticky notes.

/// Opens a centered modal dialog with English default button labels.
pub fn prompt_sticky_note(title: &str, prompt: &str, initial_text: &str) -> Option<String> {
    prompt_sticky_note_localized(title, prompt, initial_text, "OK", "Cancel")
}

/// Opens a centered modal dialog with custom localized button labels, returning `None` if canceled.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn prompt_sticky_note_localized(
    title: &str,
    prompt: &str,
    initial_text: &str,
    ok_label: &str,
    cancel_label: &str,
) -> Option<String> {
    use std::cell::{Cell, RefCell};
    use std::sync::Once;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Gdi::{GetStockObject, DEFAULT_GUI_FONT};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
        GetSystemMetrics, GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, LoadIconW,
        RegisterClassW, SendMessageW, SetWindowLongPtrW, TranslateMessage, BS_DEFPUSHBUTTON,
        BS_PUSHBUTTON, ES_AUTOHSCROLL, GWLP_USERDATA, IDI_APPLICATION, MSG, SM_CXSCREEN,
        SM_CYSCREEN, WM_CLOSE, WM_COMMAND, WM_SETFONT, WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD,
        WS_EX_TOPMOST, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
    };

    const CLASS: &str = "AsunaNoteDialogClass\0";
    const ID_EDIT: usize = 2001;
    const ID_OK: usize = 2002;
    const ID_CANCEL: usize = 2003;
    static ONCE: Once = Once::new();

    struct DialogState {
        edit: HWND,
        done: Cell<bool>,
        accepted: Cell<bool>,
        text: RefCell<String>,
    }

    fn to_wide(s: &str) -> Vec<u16> {
        let mut w: Vec<u16> = s.encode_utf16().collect();
        w.push(0);
        w
    }

    unsafe extern "system" fn dlg_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const DialogState;
        if !ptr.is_null() {
            let st = &*ptr;
            match msg {
                WM_COMMAND => {
                    let id = wparam.0 & 0xFFFF;
                    if id == ID_OK {
                        let len = GetWindowTextLengthW(st.edit);
                        if len > 0 {
                            let mut buf = vec![0u16; (len as usize) + 1];
                            let read = GetWindowTextW(st.edit, &mut buf);
                            if read > 0 {
                                *st.text.borrow_mut() =
                                    String::from_utf16_lossy(&buf[..read as usize]);
                            }
                        }
                        st.accepted.set(true);
                        st.done.set(true);
                        return LRESULT(0);
                    }
                    if id == ID_CANCEL {
                        st.done.set(true);
                        return LRESULT(0);
                    }
                }
                WM_CLOSE => {
                    st.done.set(true);
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    ONCE.call_once(|| {
        let class_w = to_wide(CLASS.trim_end_matches('\0'));
        let hinst: HMODULE = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
        let icon = unsafe { LoadIconW(hinst, PCWSTR(1 as *const u16)) }
            .or_else(|_| unsafe { LoadIconW(None, IDI_APPLICATION) })
            .unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(dlg_proc),
            hInstance: hinst.into(),
            hIcon: icon,
            lpszClassName: PCWSTR(class_w.as_ptr()),
            ..Default::default()
        };
        let _ = unsafe { RegisterClassW(&wc) };
    });

    let hinst: HMODULE = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
    let class_w = to_wide(CLASS.trim_end_matches('\0'));
    let title_w = to_wide(title);
    let prompt_w = to_wide(prompt);
    let init_w = to_wide(initial_text);
    let ok_w = to_wide(ok_label);
    let cancel_w = to_wide(cancel_label);
    let static_w = to_wide("STATIC");
    let edit_w = to_wide("EDIT");
    let button_w = to_wide("BUTTON");

    let dlg_w = 360;
    let dlg_h = 150;
    let sx = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let sy = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let x = ((sx - dlg_w) / 2).max(0);
    let y = ((sy - dlg_h) / 2).max(0);

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST,
            PCWSTR(class_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            x,
            y,
            dlg_w,
            dlg_h,
            HWND::default(),
            None,
            hinst,
            None,
        )
    }
    .ok()?;

    let font = unsafe { GetStockObject(DEFAULT_GUI_FONT) };

    let lbl = unsafe {
        CreateWindowExW(
            Default::default(),
            PCWSTR(static_w.as_ptr()),
            PCWSTR(prompt_w.as_ptr()),
            WS_CHILD | WS_VISIBLE,
            16,
            14,
            312,
            20,
            hwnd,
            None,
            hinst,
            None,
        )
    }
    .ok();

    let edit = unsafe {
        CreateWindowExW(
            Default::default(),
            PCWSTR(edit_w.as_ptr()),
            PCWSTR(init_w.as_ptr()),
            WS_CHILD
                | WS_VISIBLE
                | WS_BORDER
                | WS_TABSTOP
                | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            16,
            40,
            312,
            24,
            hwnd,
            windows::Win32::UI::WindowsAndMessaging::HMENU(ID_EDIT as *mut core::ffi::c_void),
            hinst,
            None,
        )
    }
    .ok()?;

    let ok_btn = unsafe {
        CreateWindowExW(
            Default::default(),
            PCWSTR(button_w.as_ptr()),
            PCWSTR(ok_w.as_ptr()),
            WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
            160,
            76,
            80,
            26,
            hwnd,
            windows::Win32::UI::WindowsAndMessaging::HMENU(ID_OK as *mut core::ffi::c_void),
            hinst,
            None,
        )
    }
    .ok();

    let cancel_btn = unsafe {
        CreateWindowExW(
            Default::default(),
            PCWSTR(button_w.as_ptr()),
            PCWSTR(cancel_w.as_ptr()),
            WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_PUSHBUTTON as u32),
            248,
            76,
            80,
            26,
            hwnd,
            windows::Win32::UI::WindowsAndMessaging::HMENU(ID_CANCEL as *mut core::ffi::c_void),
            hinst,
            None,
        )
    }
    .ok();

    for ctrl in [lbl, Some(edit), ok_btn, cancel_btn].into_iter().flatten() {
        unsafe {
            SendMessageW(ctrl, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
        }
    }

    let state = Box::new(DialogState {
        edit,
        done: Cell::new(false),
        accepted: Cell::new(false),
        text: RefCell::new(String::new()),
    });
    let state_ptr = state.as_ref() as *const DialogState;
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
        let _ = SetFocus(edit);
    }

    let mut msg = MSG::default();
    while !state.done.get() {
        let ret = unsafe { GetMessageW(&mut msg, HWND::default(), 0, 0) };
        if ret.0 <= 0 {
            break;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let _ = DestroyWindow(hwnd);
    }

    if state.accepted.get() {
        let trimmed = state.text.borrow().trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    } else {
        None
    }
}

#[cfg(not(windows))]
pub fn prompt_sticky_note_localized(
    _title: &str,
    _prompt: &str,
    _initial_text: &str,
    _ok_label: &str,
    _cancel_label: &str,
) -> Option<String> {
    None
}
