//! Typed errors for the native Windows UI layer.

use thiserror::Error;

/// Errors produced by layered windows, rendering, tray icon, or drag-and-drop setup.
#[derive(Debug, Error)]
pub enum UiError {
    #[error("Win32 UI error: {0}")]
    Win32(String),

    #[error("surface render error: {0}")]
    Render(String),
}
