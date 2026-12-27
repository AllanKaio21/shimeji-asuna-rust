//! Error types for `asuna-core`.

use std::path::PathBuf;
use thiserror::Error;

/// Errors produced by core configuration, persistence, or parsing operations.
#[derive(Debug, Error)]
pub enum CoreError {
    /// Underlying filesystem error.
    #[error("I/O error on '{path}': {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// JSON serialization or deserialization error.
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// Invalid configuration or input data.
    #[error("Invalid configuration: {0}")]
    InvalidConfig(String),
}
