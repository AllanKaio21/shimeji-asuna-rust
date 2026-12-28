//! Async HTTP, LLM, game-state, weather, and local webhook integrations.
//!
//! Mirrors `OllamaManager`, `WeatherService`, `LolLiveClient`, `LolGameStateTracker`,
//! and `LocalWebhookServer` from the original Java implementation.

pub mod error;
pub mod llm;
pub mod lol;
pub mod ollama;
pub mod weather;
pub mod webhook;

pub use error::IntegrationError;
pub use llm::{
    extract_openai_content, LlmInitResult, LlmInitStatus, LlmReply, LlmService,
    OpenAiCompatibleClient, ProviderError, DEFAULT_LOCAL_FALLBACK_PHRASES,
};
pub use lol::{BuildEvaluation, LolEvent, LolEventType, LolGameStateTracker, LolLiveClient};
pub use ollama::{
    parse_installed_models, pick_best_available_model, InitResult, OllamaManager, OllamaStatus,
};
pub use weather::{
    build_forecast_url, build_geocoding_url, parse_geocoding_json, parse_open_meteo_json,
    GeoLocation, WeatherService, WeatherSnapshot,
};
pub use webhook::{LocalWebhookServer, WebhookEvent};
