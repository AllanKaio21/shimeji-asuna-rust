//! Typed errors for Windows OS integration helpers.

use thiserror::Error;

/// Errors surfaced by `asuna-win32` operations.
#[derive(Debug, Error)]
pub enum Win32Error {
    #[error("window API error: {0}")]
    WindowApi(String),

    #[error("media session error: {0}")]
    Media(String),

    #[error("recycle bin error: {0}")]
    Trash(String),
}
