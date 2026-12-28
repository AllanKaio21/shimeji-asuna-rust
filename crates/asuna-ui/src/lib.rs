//! Native Windows layered UI for Shimeji-Asuna.
//!
//! Provides per-pixel alpha transparent mascot windows (`UpdateLayeredWindow`),
//! anti-aliased `SpeechBubble` and `StickyNoteOverlay` (`tiny-skia` + `ab_glyph`),
//! system tray icon (`Shell_NotifyIconW`), localized Win32 context menu, modal sticky note
//! dialog, and native OLE `IDropTarget` (files + text).

pub mod canvas;
pub mod drop_target;
pub mod error;
pub mod host;
pub mod layered_window;
pub mod menu;
pub mod note_dialog;
pub mod overlay;
pub mod studio;
pub mod themed_menu;
pub mod tray;

pub use canvas::{
    render_speech_bubble, render_speech_bubble_themed, render_sticky_note, wrap_text,
    BubbleMetrics, FontRenderer, StickyNoteMetrics, UiSurface,
};
pub use error::UiError;
pub use host::DesktopUiHost;
pub use layered_window::{LayeredWindow, WindowRole};
pub use menu::{build_context_menu, MenuEntry, MenuModel, UiCommand};
pub use note_dialog::{prompt_sticky_note, prompt_sticky_note_localized};
pub use overlay::{
    compute_bubble_placement, compute_sticky_note_placement, BubblePlacement, SpeechBubbleState,
    StickyNoteState,
};
pub use studio::{run_studio, StudioCommand, StudioMascotRow, StudioMode, StudioSnapshot};
pub use themed_menu::{render_menu_surface, track_themed_popup_menu, MenuLayout, MenuRowRect};
pub use tray::TrayIcon;
