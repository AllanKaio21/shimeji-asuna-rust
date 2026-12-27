//! Native Windows OS integrations for Shimeji-Asuna.
//!
//! Provides active-window tracking, safe window nudging, native WinRT SMTC media reading,
//! Recycle Bin deletion via `SHFileOperationW`, mouse cursor interaction detection, and
//! Explorer file-drag proximity monitoring.

pub mod activity;
pub mod cursor;
pub mod drag_proximity;
pub mod error;
pub mod media;
pub mod startup;
pub mod trash;
pub mod window;
pub mod window_nudge;

pub use activity::{
    classify, format_duration, normalize_app_name, ActivityEvent, ActivitySnapshot, AppCategory,
    WindowActivityTracker,
};
pub use cursor::{
    is_fullscreen_window, CursorEvent, CursorInteractionController, CursorState, PointerProvider,
    WindowsPointerProvider,
};
pub use drag_proximity::{
    distance_to_center, is_outside_exit_radius, is_within_enter_radius, DragProximityEvent,
    DragSignalProvider, FileDragProximityWatcher, WindowsDragSignalProvider,
};
pub use error::Win32Error;
pub use media::{
    parse_worker_line, MediaInfo, MediaSessionProvider, MediaSessionTracker, PlaybackStatus,
    WindowsSmtcMediaProvider,
};
pub use startup::{
    find_shimeji_run_entries, format_startup_command, is_run_on_startup_enabled,
    is_shimeji_startup_enabled, set_run_on_startup, set_shimeji_run_on_startup,
};
pub use trash::{
    trash_files_safely, FileTrashService, SafeBatchTrashOutcome, TrashResult,
    WindowsFileTrashService,
};
pub use window::{
    attach_parent_console, enable_dpi_awareness, read_active_window_title, NativeWindowApi,
    WindowHandle, WindowInfo, WindowsNativeWindowApi,
};
pub use window_nudge::{NudgePlan, WindowNudgeService, PUSH_STEPS, STEP_PX};
