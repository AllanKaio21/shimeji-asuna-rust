//! Native Windows OLE `IDropTarget` supporting file drops (`CF_HDROP`) and text drops (`CF_UNICODETEXT`).
//!
//! Falls back gracefully to `WM_DROPFILES` (`DragAcceptFiles`) if OLE registration fails.

use std::path::PathBuf;
use std::sync::mpsc::Sender;

use crate::menu::UiCommand;

/// Initializes COM/OLE on the current UI thread (idempotent).
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn init_ole() {
    use windows::Win32::System::Ole::OleInitialize;
    let _ = unsafe { OleInitialize(None) };
}

#[cfg(not(windows))]
pub fn init_ole() {}

/// Registers an OLE `IDropTarget` on `hwnd_raw`, falling back to `DragAcceptFiles` if needed.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn register_drop_target(hwnd_raw: isize, tx: Sender<UiCommand>) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Ole::{IDropTarget, RegisterDragDrop};
    use windows::Win32::UI::Shell::DragAcceptFiles;

    let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
    let target: IDropTarget = AsunaDropTarget { tx }.into();
    if unsafe { RegisterDragDrop(hwnd, &target) }.is_ok() {
        true
    } else {
        unsafe { DragAcceptFiles(hwnd, true) };
        false
    }
}

#[cfg(not(windows))]
pub fn register_drop_target(_hwnd_raw: isize, _tx: Sender<UiCommand>) -> bool {
    false
}

/// Revokes OLE drop target registration before destroying a window.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn revoke_drop_target(hwnd_raw: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Ole::RevokeDragDrop;
    let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
    let _ = unsafe { RevokeDragDrop(hwnd) };
}

#[cfg(not(windows))]
pub fn revoke_drop_target(_hwnd_raw: isize) {}

/// Extracts dropped file paths from a Win32 `HDROP` handle (also used by `WM_DROPFILES`).
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn extract_hdrop_paths(hdrop_raw: isize) -> Vec<PathBuf> {
    use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

    let hdrop = HDROP(hdrop_raw as *mut core::ffi::c_void);
    let count = unsafe { DragQueryFileW(hdrop, u32::MAX, None) };
    let mut paths = Vec::with_capacity(count as usize);

    for idx in 0..count {
        let needed = unsafe { DragQueryFileW(hdrop, idx, None) };
        if needed == 0 {
            continue;
        }
        let mut buf = vec![0u16; (needed as usize) + 1];
        let written = unsafe { DragQueryFileW(hdrop, idx, Some(&mut buf)) };
        if written > 0 {
            paths.push(PathBuf::from(String::from_utf16_lossy(
                &buf[..written as usize],
            )));
        }
    }
    paths
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod ole_impl {
    use super::*;
    use windows::core::{implement, Result};
    use windows::Win32::Foundation::POINTL;
    use windows::Win32::System::Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
    use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
    use windows::Win32::System::Ole::{
        IDropTarget, IDropTarget_Impl, ReleaseStgMedium, CF_HDROP, CF_UNICODETEXT, DROPEFFECT,
        DROPEFFECT_COPY, DROPEFFECT_NONE,
    };
    use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;

    #[implement(IDropTarget)]
    pub(super) struct AsunaDropTarget {
        pub tx: Sender<UiCommand>,
    }

    fn has_format(data: &IDataObject, cf: u16) -> bool {
        let fmt = FORMATETC {
            cfFormat: cf,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        unsafe { data.QueryGetData(&fmt) }.is_ok()
    }

    fn read_unicode_text(data: &IDataObject) -> Option<String> {
        let fmt = FORMATETC {
            cfFormat: CF_UNICODETEXT.0,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        let mut medium = unsafe { data.GetData(&fmt) }.ok()?;
        let hglobal = unsafe { medium.u.hGlobal };
        let ptr = unsafe { GlobalLock(hglobal) } as *const u16;
        let text = if ptr.is_null() {
            None
        } else {
            let mut len = 0usize;
            // Safety cap at 4096 UTF-16 code units for sticky notes.
            while len < 4096 && unsafe { *ptr.add(len) } != 0 {
                len += 1;
            }
            let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
            let s = String::from_utf16_lossy(slice);
            let _ = unsafe { GlobalUnlock(hglobal) };
            Some(s)
        };
        unsafe { ReleaseStgMedium(&mut medium) };
        text
    }

    fn read_dropped_files(data: &IDataObject) -> Vec<PathBuf> {
        let fmt = FORMATETC {
            cfFormat: CF_HDROP.0,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        let Ok(mut medium) = (unsafe { data.GetData(&fmt) }) else {
            return Vec::new();
        };
        let hdrop_raw = unsafe { medium.u.hGlobal.0 as isize };
        let paths = extract_hdrop_paths(hdrop_raw);
        unsafe { ReleaseStgMedium(&mut medium) };
        paths
    }

    impl IDropTarget_Impl for AsunaDropTarget_Impl {
        fn DragEnter(
            &self,
            pdataobj: Option<&IDataObject>,
            _grfkeystate: MODIFIERKEYS_FLAGS,
            _pt: &POINTL,
            pdweffect: *mut DROPEFFECT,
        ) -> Result<()> {
            let effect = if let Some(data) = pdataobj {
                if has_format(data, CF_HDROP.0) {
                    let _ = self.tx.send(UiCommand::FilesDragEnter);
                    DROPEFFECT_COPY
                } else if has_format(data, CF_UNICODETEXT.0) {
                    DROPEFFECT_COPY
                } else {
                    DROPEFFECT_NONE
                }
            } else {
                DROPEFFECT_NONE
            };
            if !pdweffect.is_null() {
                unsafe { *pdweffect = effect };
            }
            Ok(())
        }

        fn DragOver(
            &self,
            _grfkeystate: MODIFIERKEYS_FLAGS,
            _pt: &POINTL,
            pdweffect: *mut DROPEFFECT,
        ) -> Result<()> {
            if !pdweffect.is_null() {
                unsafe { *pdweffect = DROPEFFECT_COPY };
            }
            Ok(())
        }

        fn DragLeave(&self) -> Result<()> {
            let _ = self.tx.send(UiCommand::FilesDragLeave);
            Ok(())
        }

        fn Drop(
            &self,
            pdataobj: Option<&IDataObject>,
            _grfkeystate: MODIFIERKEYS_FLAGS,
            _pt: &POINTL,
            pdweffect: *mut DROPEFFECT,
        ) -> Result<()> {
            let mut effect = DROPEFFECT_NONE;
            if let Some(data) = pdataobj {
                if has_format(data, CF_HDROP.0) {
                    let files = read_dropped_files(data);
                    if !files.is_empty() {
                        let _ = self.tx.send(UiCommand::FilesDropped(files));
                        effect = DROPEFFECT_COPY;
                    }
                } else if has_format(data, CF_UNICODETEXT.0) {
                    if let Some(text) = read_unicode_text(data) {
                        if !text.trim().is_empty() {
                            let _ = self.tx.send(UiCommand::TextDropped(text));
                            effect = DROPEFFECT_COPY;
                        }
                    }
                }
            }
            if !pdweffect.is_null() {
                unsafe { *pdweffect = effect };
            }
            Ok(())
        }
    }
}

#[cfg(windows)]
use ole_impl::AsunaDropTarget;
