//! Async HTTP, LLM, game-state, weather, and local webhook integrations.
//!
//! Mirrors `OllamaManager`, `WeatherService`, `LolLiveClient`, `LolGameStateTracker`,
//! and `LocalWebhookServer` from the original Java implementation.

pub mod error;
pub mod lol;
pub mod ollama;
pub mod weather;
pub mod webhook;

pub use error::IntegrationError;
pub use lol::{BuildEvaluation, LolEvent, LolEventType, LolGameStateTracker, LolLiveClient};
pub use ollama::{InitResult, OllamaManager, OllamaStatus};
pub use weather::{build_forecast_url, parse_open_meteo_json, WeatherService, WeatherSnapshot};
pub use webhook::{LocalWebhookServer, WebhookEvent};
