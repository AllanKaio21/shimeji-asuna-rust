//! Error types for `asuna-integrations`.

use thiserror::Error;

/// Errors produced by HTTP clients, AI providers, or local server integrations.
#[derive(Debug, Error)]
pub enum IntegrationError {
    /// Underlying HTTP client error.
    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),

    /// Underlying I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// JSON serialization or deserialization error.
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// AI service was queried while disabled or unavailable.
    #[error("AI unavailable: {0}")]
    AiUnavailable(String),

    /// Provider returned an empty message content string.
    #[error("Empty response from model")]
    EmptyModelResponse,

    /// No enabled AI providers were configured.
    #[error("No enabled AI providers configured")]
    NoEnabledProviders,

    /// Every enabled OpenAI-compatible provider failed.
    #[error("All AI providers failed: {0}")]
    AllProvidersFailed(String),
}
