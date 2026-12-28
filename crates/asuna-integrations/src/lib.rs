//! Async HTTP, LLM, game-state, weather, and local webhook integrations.
//!
//! Provides a unified OpenAI-compatible [`LlmService`] / [`OpenAiCompatibleClient`] plus
//! `WeatherService`, `LolLiveClient`, `LolGameStateTracker`, and `LocalWebhookServer`.

pub mod error;
pub mod llm;
pub mod lol;
pub mod weather;
pub mod webhook;

pub use error::IntegrationError;
pub use llm::{
    extract_openai_content, LlmInitResult, LlmInitStatus, LlmReply, LlmService,
    OpenAiCompatibleClient, ProviderError, DEFAULT_LOCAL_FALLBACK_PHRASES,
    DEFAULT_PROVIDER_CIRCUIT_BREAKER_SECS,
};
pub use lol::{BuildEvaluation, LolEvent, LolEventType, LolGameStateTracker, LolLiveClient};
pub use weather::{
    build_forecast_url, build_geocoding_url, parse_geocoding_json, parse_open_meteo_json,
    GeoLocation, WeatherService, WeatherSnapshot,
};
pub use webhook::{LocalWebhookServer, WebhookEvent};
