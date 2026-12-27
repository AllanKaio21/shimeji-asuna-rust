//! Typed errors for the Shimeji-Asuna mascot engine.

use thiserror::Error;

/// Errors returned while loading XML configs, sprites, expressions, or behaviors.
#[derive(Debug, Error)]
pub enum EngineError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("XML parse error: {0}")]
    Xml(String),

    #[error("image load error: {0}")]
    Image(String),

    #[error("expression error: {0}")]
    Expr(String),

    #[error("behavior not found: {0}")]
    BehaviorNotFound(String),

    #[error("action not found: {0}")]
    ActionNotFound(String),
}
