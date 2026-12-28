//! Unified OpenAI-compatible (`/chat/completions`) async HTTP client and multi-provider
//! fallback service with per-provider circuit breaker pauses and local phrase recovery.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use asuna_core::{AiConfig, AiMessages, AiProviderConfig};
use reqwest::StatusCode;
use serde_json::{json, Value};
use tracing::{info, warn};

use crate::error::IntegrationError;

/// Default pause duration (seconds) applied to a provider after HTTP 429 or 503.
pub const DEFAULT_PROVIDER_CIRCUIT_BREAKER_SECS: u64 = 60;

/// Built-in English fallback phrases (`ACTION|PHRASE`) returned when every configured provider fails.
pub const DEFAULT_LOCAL_FALLBACK_PHRASES: &[&str] = &[
    "WAVE|I am right here if you need me!",
    "SIT|Everything is calm around here~",
    "JUMP|Oops! Got lost in thought, still watching!",
    "WAVE|No AI connection right now, still keeping you company!",
    "IDLE|Hmm, the AI signal dropped... I will be chatty again soon!",
];

/// Detailed error produced by a single OpenAI-compatible provider attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderError {
    Disabled,
    MissingApiKey,
    RateLimited(String),
    Unauthorized(String),
    HttpStatus { status: u16, detail: String },
    Network(String),
    Timeout(String),
    InvalidResponse(String),
    EmptyResponse,
}

impl ProviderError {
    /// Formats this error using the active [`AiMessages`] locale bundle.
    pub fn localized(&self, messages: &AiMessages) -> String {
        match self {
            Self::Disabled => messages.get("AiErrProviderDisabled", "provider disabled"),
            Self::MissingApiKey => {
                messages.get("AiErrMissingApiKey", "missing API key or unset env var")
            }
            Self::RateLimited(d) => {
                messages.format("AiErrRateLimited", "HTTP 429 (rate limit): {0}", &[d])
            }
            Self::Unauthorized(d) => {
                messages.format("AiErrUnauthorized", "authentication error: {0}", &[d])
            }
            Self::HttpStatus { status, detail } => messages.format(
                "AiErrHttpStatus",
                "HTTP {0}: {1}",
                &[&status.to_string(), detail],
            ),
            Self::Network(d) => messages.format("AiErrNetwork", "network error: {0}", &[d]),
            Self::Timeout(d) => messages.format("AiErrTimeout", "timeout: {0}", &[d]),
            Self::InvalidResponse(d) => {
                messages.format("AiErrInvalidResponse", "invalid JSON response: {0}", &[d])
            }
            Self::EmptyResponse => messages.get("AiErrEmptyResponse", "empty model response"),
        }
    }

    /// Short, stable reason token used in discrete transition logs.
    pub fn short_reason(&self) -> String {
        match self {
            Self::Disabled => "disabled".into(),
            Self::MissingApiKey => "missing API key".into(),
            Self::RateLimited(_) => "HTTP 429".into(),
            Self::Unauthorized(_) => "HTTP 401/403".into(),
            Self::HttpStatus { status, .. } => format!("HTTP {status}"),
            Self::Network(_) => "network error".into(),
            Self::Timeout(_) => "timeout".into(),
            Self::InvalidResponse(_) => "invalid JSON".into(),
            Self::EmptyResponse => "empty response".into(),
        }
    }

    /// Returns `true` when this error should temporarily pause the provider (HTTP 429 / 503).
    pub fn trips_circuit_breaker(&self) -> bool {
        matches!(
            self,
            Self::RateLimited(_) | Self::HttpStatus { status: 503, .. }
        )
    }
}

impl std::fmt::Display for ProviderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Disabled => write!(f, "provider disabled"),
            Self::MissingApiKey => write!(f, "missing API key or unset env var"),
            Self::RateLimited(d) => write!(f, "HTTP 429 (rate limit): {d}"),
            Self::Unauthorized(d) => write!(f, "authentication error: {d}"),
            Self::HttpStatus { status, detail } => write!(f, "HTTP {status}: {detail}"),
            Self::Network(d) => write!(f, "network error: {d}"),
            Self::Timeout(d) => write!(f, "timeout: {d}"),
            Self::InvalidResponse(d) => write!(f, "invalid JSON response: {d}"),
            Self::EmptyResponse => write!(f, "empty model response"),
        }
    }
}

/// Successful reply returned by [`OpenAiCompatibleClient`] or [`LlmService`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmReply {
    pub content: String,
    pub provider_name: String,
    pub model: String,
    pub from_fallback: bool,
}

/// Initialization state of [`LlmService`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmInitStatus {
    Ready,
    Disabled,
    NoEnabledProviders,
    Unavailable,
}

/// Summary returned by [`LlmService::initialize`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmInitResult {
    pub status: LlmInitStatus,
    pub active_provider: Option<String>,
    pub active_model: Option<String>,
    pub detail: String,
}

impl LlmInitResult {
    /// Returns `true` when at least one AI provider is ready to accept requests.
    pub fn is_ok(&self) -> bool {
        self.status == LlmInitStatus::Ready
    }
}

/// Stateless generic HTTP client for any OpenAI `/chat/completions`-compatible endpoint.
#[derive(Clone)]
pub struct OpenAiCompatibleClient {
    http: reqwest::Client,
}

impl Default for OpenAiCompatibleClient {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenAiCompatibleClient {
    /// Builds a reusable HTTP client using the workspace's existing `reqwest` dependency.
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_millis(2500))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { http }
    }

    /// Sends a standard OpenAI chat-completions `POST` request to `provider.base_url`.
    ///
    /// - Payload: `{ model, messages, max_tokens, temperature }`.
    /// - Header `Authorization: Bearer <api_key>` is sent **only** when `api_key` resolves to a
    ///   non-empty value.
    /// - Extracts the reply from `choices[0].message.content`.
    #[allow(clippy::too_many_arguments)]
    pub async fn chat_completion(
        &self,
        provider: &AiProviderConfig,
        system_prompt: &str,
        user_message: &str,
        max_tokens: i32,
        temperature: f32,
        timeout: Duration,
    ) -> Result<LlmReply, ProviderError> {
        let raw_url = provider.base_url.trim();
        if raw_url.is_empty() {
            return Err(ProviderError::InvalidResponse("empty base_url".into()));
        }
        // Avoid Windows IPv6 ::1 fallback delay (~2s per call) when targeting local HTTP services.
        let url = normalize_loopback_url(raw_url);

        let model = provider.model.trim().to_string();

        let payload = json!({
            "model": model,
            "messages": [
                { "role": "system", "content": system_prompt },
                { "role": "user", "content": user_message },
            ],
            "max_tokens": max_tokens.max(1),
            "temperature": temperature.clamp(0.0, 2.0),
        });

        let mut req = self.http.post(&url).timeout(timeout).json(&payload);

        // Send Authorization header strictly when api_key resolves to a non-empty string.
        if let Some(key) = provider.resolve_api_key() {
            req = req.bearer_auth(key);
        } else if !provider.api_key.trim().is_empty() {
            // An env var reference was configured, e.g. env:GEMINI_API_KEY, but is not set.
            return Err(ProviderError::MissingApiKey);
        }

        let resp = req.send().await.map_err(|err| {
            if err.is_timeout() {
                ProviderError::Timeout(err.to_string())
            } else {
                ProviderError::Network(err.to_string())
            }
        })?;

        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();

        if status == StatusCode::TOO_MANY_REQUESTS {
            return Err(ProviderError::RateLimited(truncate_detail(&body)));
        }
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(ProviderError::Unauthorized(truncate_detail(&body)));
        }
        if !status.is_success() {
            return Err(ProviderError::HttpStatus {
                status: status.as_u16(),
                detail: truncate_detail(&body),
            });
        }

        if serde_json::from_str::<Value>(&body).is_err() {
            return Err(ProviderError::InvalidResponse("invalid JSON body".into()));
        }

        let Some(content) = extract_openai_content(&body) else {
            return Err(ProviderError::EmptyResponse);
        };

        Ok(LlmReply {
            content,
            provider_name: provider.name.clone(),
            model,
            from_fallback: false,
        })
    }
}

/// Multi-provider async LLM service enforcing cooldown, ordered fallback, per-provider
/// circuit breaker pauses (HTTP 429 / 503), and local phrase recovery.
pub struct LlmService {
    config: AiConfig,
    client: OpenAiCompatibleClient,
    paused_until: Mutex<HashMap<String, Instant>>,
    circuit_breaker_duration: Duration,
    active_provider: Mutex<String>,
    active_model: Mutex<String>,
    ready: AtomicBool,
    last_error: Mutex<String>,
    last_call_ms: AtomicU64,
    fallback_cursor: AtomicU64,
}

impl LlmService {
    /// Creates a new [`LlmService`] from the unified [`AiConfig`] using the default
    /// [`DEFAULT_PROVIDER_CIRCUIT_BREAKER_SECS`] pause duration.
    pub fn new(config: AiConfig) -> Self {
        Self::with_circuit_breaker(
            config,
            Duration::from_secs(DEFAULT_PROVIDER_CIRCUIT_BREAKER_SECS),
        )
    }

    /// Creates a new [`LlmService`] with a custom per-provider circuit breaker duration.
    pub fn with_circuit_breaker(config: AiConfig, circuit_breaker_duration: Duration) -> Self {
        let first_enabled = config.ai_providers.iter().find(|p| p.enabled);
        let init_provider = first_enabled
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "none".into());
        let init_model = first_enabled.map(|p| p.model.clone()).unwrap_or_default();

        Self {
            config,
            client: OpenAiCompatibleClient::new(),
            paused_until: Mutex::new(HashMap::new()),
            circuit_breaker_duration,
            active_provider: Mutex::new(init_provider),
            active_model: Mutex::new(init_model),
            ready: AtomicBool::new(false),
            last_error: Mutex::new(String::new()),
            last_call_ms: AtomicU64::new(0),
            fallback_cursor: AtomicU64::new(0),
        }
    }

    /// Returns the remaining pause duration for a provider slot if it is currently tripped,
    /// automatically pruning expired entries.
    pub fn paused_remaining(&self, idx: usize, provider: &AiProviderConfig) -> Option<Duration> {
        let key = provider_slot_key(idx, provider);
        let now = Instant::now();
        let mut map = self.paused_until.lock().ok()?;
        match map.get(&key).copied() {
            Some(until) if until > now => Some(until.duration_since(now)),
            Some(_) => {
                map.remove(&key);
                None
            }
            None => None,
        }
    }

    pub fn config(&self) -> &AiConfig {
        &self.config
    }

    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::SeqCst)
    }

    pub fn active_provider(&self) -> String {
        self.active_provider
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default()
    }

    pub fn active_model(&self) -> String {
        self.active_model
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default()
    }

    pub fn last_error(&self) -> String {
        self.last_error
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default()
    }

    /// Validates enabled OpenAI-compatible providers in memory without spawning any local server.
    /// Clears previous circuit breaker pauses so manual reconnects retry cleanly.
    pub async fn initialize(&self) -> LlmInitResult {
        if let Ok(mut map) = self.paused_until.lock() {
            map.clear();
        }

        if !self.config.enabled {
            self.ready.store(false, Ordering::SeqCst);
            self.set_error("AI disabled in settings");
            return LlmInitResult {
                status: LlmInitStatus::Disabled,
                active_provider: None,
                active_model: None,
                detail: self.last_error(),
            };
        }

        let enabled: Vec<&AiProviderConfig> = self
            .config
            .ai_providers
            .iter()
            .filter(|p| p.enabled)
            .collect();

        if enabled.is_empty() {
            self.ready.store(false, Ordering::SeqCst);
            self.set_error("No AI providers enabled in ai_providers");
            return LlmInitResult {
                status: LlmInitStatus::NoEnabledProviders,
                active_provider: None,
                active_model: None,
                detail: self.last_error(),
            };
        }

        let mut ready_candidates: Vec<(String, String)> = Vec::new();
        let mut errors: Vec<String> = Vec::new();

        for p in &enabled {
            if p.base_url.trim().is_empty() || p.model.trim().is_empty() {
                errors.push(format!("{}: missing base_url or model", p.name));
            } else if p.api_key.trim().is_empty() || p.resolve_api_key().is_some() {
                ready_candidates.push((p.name.clone(), p.model.clone()));
            } else {
                errors.push(format!("{}: missing API key ({})", p.name, p.api_key));
            }
        }

        if let Some((first_name, first_model)) = ready_candidates.first() {
            self.ready.store(true, Ordering::SeqCst);
            self.set_active(first_name, first_model);
            self.set_error("");
            let summary = ready_candidates
                .iter()
                .map(|(n, m)| format!("{n} ({m})"))
                .collect::<Vec<_>>()
                .join(" -> ");
            return LlmInitResult {
                status: LlmInitStatus::Ready,
                active_provider: Some(first_name.clone()),
                active_model: Some(first_model.clone()),
                detail: format!("Ready: {summary}"),
            };
        }

        self.ready.store(false, Ordering::SeqCst);
        let detail = if errors.is_empty() {
            "No providers available".to_string()
        } else {
            errors.join(" | ")
        };
        self.set_error(&detail);
        LlmInitResult {
            status: LlmInitStatus::Unavailable,
            active_provider: None,
            active_model: None,
            detail,
        }
    }

    /// Tries every enabled provider in configured order, skipping temporarily paused providers
    /// and falling through on network error, timeout, HTTP 429, HTTP 5xx, invalid JSON, or empty
    /// response. Providers returning HTTP 429 or 503 are paused for `circuit_breaker_duration`.
    pub async fn ask(
        &self,
        system_prompt: &str,
        user_message: &str,
    ) -> Result<LlmReply, IntegrationError> {
        if !self.config.enabled {
            return Err(IntegrationError::AiUnavailable(
                "AI disabled in settings".into(),
            ));
        }

        let enabled: Vec<(usize, &AiProviderConfig)> = self
            .config
            .ai_providers
            .iter()
            .enumerate()
            .filter(|(_, p)| p.enabled)
            .collect();
        if enabled.is_empty() {
            return Err(IntegrationError::NoEnabledProviders);
        }

        let labels: Vec<String> = enabled
            .iter()
            .map(|(_, p)| {
                let duplicate = enabled
                    .iter()
                    .filter(|(_, other)| other.name == p.name)
                    .count()
                    > 1;
                provider_display_label(p, duplicate)
            })
            .collect();

        let mut failures = Vec::new();

        for (pos, (idx, provider)) in enabled.iter().enumerate() {
            let slot_key = provider_slot_key(*idx, provider);
            let cur_label = &labels[pos];
            let next_label = labels
                .get(pos + 1)
                .map(String::as_str)
                .unwrap_or("local-fallback");

            if let Some(rem) = self.paused_remaining(*idx, provider) {
                let rem_secs = rem.as_secs().max(1);
                info!("[AI] {cur_label} paused ({rem_secs}s left) -> skipping to {next_label}");
                failures.push(format!("{cur_label}: paused ({rem_secs}s left)"));
                continue;
            }

            let timeout = Duration::from_secs(
                provider
                    .timeout_seconds
                    .unwrap_or(self.config.ai_timeout_seconds)
                    .clamp(1, 120) as u64,
            );
            match self
                .client
                .chat_completion(
                    provider,
                    system_prompt,
                    user_message,
                    self.config.ai_max_tokens,
                    self.config.ai_temperature,
                    timeout,
                )
                .await
            {
                Ok(reply) => {
                    self.clear_pause(&slot_key);
                    self.set_active(&reply.provider_name, &reply.model);
                    self.ready.store(true, Ordering::SeqCst);
                    self.set_error("");
                    return Ok(reply);
                }
                Err(err) => {
                    if err.trips_circuit_breaker() {
                        self.record_pause(&slot_key);
                    }
                    warn!(
                        "[AI] {cur_label} failed ({}) -> skipping to {next_label}",
                        err.short_reason()
                    );
                    failures.push(format!("{cur_label}: {err}"));
                }
            }
        }

        let detail = failures.join(" | ");
        self.set_error(&detail);
        Err(IntegrationError::AllProvidersFailed(detail))
    }

    /// Cooldown-aware async call that never fails: returns `None` while cooling down (making
    /// zero HTTP calls), and falls back to a local `ACTION|PHRASE` phrase if every provider fails.
    pub async fn ask_with_fallback(
        &self,
        system_prompt: &str,
        user_message: &str,
        bypass_cooldown: bool,
        cooldown_override_secs: Option<u64>,
    ) -> Option<LlmReply> {
        let now = now_epoch_ms();
        if !bypass_cooldown {
            let cd_secs =
                cooldown_override_secs.unwrap_or(self.config.cooldown_seconds.max(0) as u64);
            let cd_ms = cd_secs.saturating_mul(1000);
            let prev = self.last_call_ms.load(Ordering::SeqCst);
            if cd_ms > 0 && prev > 0 && now.saturating_sub(prev) < cd_ms {
                return None;
            }
        }
        self.last_call_ms.store(now, Ordering::SeqCst);

        match self.ask(system_prompt, user_message).await {
            Ok(reply) => Some(reply),
            Err(_) => Some(LlmReply {
                content: self.next_local_fallback_phrase().to_string(),
                provider_name: "local-fallback".to_string(),
                model: "local".to_string(),
                from_fallback: true,
            }),
        }
    }

    /// Picks the next built-in local fallback phrase in `ACTION|PHRASE` format.
    pub fn next_local_fallback_phrase(&self) -> &'static str {
        let idx = self.fallback_cursor.fetch_add(1, Ordering::Relaxed) as usize;
        DEFAULT_LOCAL_FALLBACK_PHRASES[idx % DEFAULT_LOCAL_FALLBACK_PHRASES.len()]
    }

    /// Picks the next localized fallback phrase in `ACTION|PHRASE` format using `AiMessages`.
    pub fn next_local_fallback_phrase_localized(&self, messages: &AiMessages) -> String {
        let phrases = messages.get_indexed("AiLocalFallback", DEFAULT_LOCAL_FALLBACK_PHRASES);
        let idx = self.fallback_cursor.fetch_add(1, Ordering::Relaxed) as usize;
        phrases[idx % phrases.len()].clone()
    }

    fn set_active(&self, provider: &str, model: &str) {
        if let Ok(mut p) = self.active_provider.lock() {
            *p = provider.to_string();
        }
        if let Ok(mut m) = self.active_model.lock() {
            *m = model.to_string();
        }
    }

    fn record_pause(&self, slot_key: &str) {
        if self.circuit_breaker_duration.is_zero() {
            return;
        }
        if let Ok(mut map) = self.paused_until.lock() {
            map.insert(
                slot_key.to_string(),
                Instant::now() + self.circuit_breaker_duration,
            );
        }
    }

    fn clear_pause(&self, slot_key: &str) {
        if let Ok(mut map) = self.paused_until.lock() {
            map.remove(slot_key);
        }
    }

    fn set_error(&self, msg: &str) {
        if let Ok(mut slot) = self.last_error.lock() {
            slot.clear();
            slot.push_str(msg);
        }
    }
}

/// Extracts `choices[0].message.content` from a standard OpenAI chat completions JSON response.
/// Supports both plain string content and array-of-text-parts content.
pub fn extract_openai_content(json_text: &str) -> Option<String> {
    let val: Value = serde_json::from_str(json_text).ok()?;
    let content = val
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"))
        .and_then(|msg| msg.get("content"))?;

    if let Some(s) = content.as_str() {
        let trimmed = s.trim();
        return if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        };
    }

    if let Some(parts) = content.as_array() {
        let joined = parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(" ");
        let trimmed = joined.trim();
        return if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        };
    }

    None
}

fn provider_slot_key(idx: usize, provider: &AiProviderConfig) -> String {
    format!("{idx}:{}|{}", provider.name, provider.model)
}

fn provider_display_label(provider: &AiProviderConfig, duplicate_name: bool) -> String {
    if duplicate_name {
        format!("{} ({})", provider.name, provider.model)
    } else {
        provider.name.clone()
    }
}

fn normalize_loopback_url(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("http://localhost:") {
        format!("http://127.0.0.1:{rest}")
    } else if let Some(rest) = url.strip_prefix("http://localhost/") {
        format!("http://127.0.0.1/{rest}")
    } else if url == "http://localhost" {
        "http://127.0.0.1".to_string()
    } else {
        url.to_string()
    }
}

fn truncate_detail(raw: &str) -> String {
    let trimmed = raw.trim().replace(['\r', '\n'], " ");
    if trimmed.is_empty() {
        return "no details".to_string();
    }
    let mut chars = trimmed.chars();
    let head: String = chars.by_ref().take(120).collect();
    if chars.next().is_some() {
        format!("{head}...")
    } else {
        head
    }
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::State;
    use axum::http::{HeaderMap, StatusCode as AxumStatus};
    use axum::routing::post;
    use axum::{Json, Router};
    use std::sync::Arc;
    use tokio::net::TcpListener;

    #[test]
    fn extracts_openai_choices_content_string_and_parts() {
        let standard = r#"{"choices":[{"message":{"role":"assistant","content":"WAVE|Oi!"}}]}"#;
        assert_eq!(
            extract_openai_content(standard).as_deref(),
            Some("WAVE|Oi!")
        );

        let parts = r#"{"choices":[{"message":{"content":[{"type":"text","text":"JUMP|Oba!"}]}}]}"#;
        assert_eq!(extract_openai_content(parts).as_deref(), Some("JUMP|Oba!"));

        let empty = r#"{"choices":[{"message":{"content":"   "}}]}"#;
        assert_eq!(extract_openai_content(empty), None);
    }

    #[tokio::test]
    async fn openai_client_sends_exact_payload_and_optional_bearer_header() {
        #[derive(Clone, Default)]
        struct Capture {
            auth: Arc<Mutex<Option<String>>>,
            body: Arc<Mutex<Value>>,
        }

        async fn handler(
            State(cap): State<Capture>,
            headers: HeaderMap,
            Json(body): Json<Value>,
        ) -> (AxumStatus, Json<Value>) {
            if let Ok(mut a) = cap.auth.lock() {
                *a = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
            }
            if let Ok(mut b) = cap.body.lock() {
                *b = body;
            }
            (
                AxumStatus::OK,
                Json(json!({
                    "choices": [{ "message": { "role": "assistant", "content": "WAVE|Olá!" } }]
                })),
            )
        }

        let cap = Capture::default();
        let app = Router::new()
            .route("/v1/chat/completions", post(handler))
            .with_state(cap.clone());
        let tcp = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = tcp.local_addr().expect("addr").port();
        tokio::spawn(async move {
            let _ = axum::serve(tcp, app).await;
        });

        let client = OpenAiCompatibleClient::new();
        let no_key = AiProviderConfig {
            name: "local".into(),
            enabled: true,
            base_url: format!("http://127.0.0.1:{port}/v1/chat/completions"),
            model: "qwen2.5:0.5b".into(),
            api_key: String::new(),
            timeout_seconds: None,
        };
        let r1 = client
            .chat_completion(&no_key, "SYS", "USR", 45, 0.8, Duration::from_secs(3))
            .await
            .expect("ok without key");
        assert_eq!(r1.content, "WAVE|Olá!");
        assert_eq!(*cap.auth.lock().expect("lock"), None);
        let sent = cap.body.lock().expect("lock").clone();
        assert_eq!(sent["model"], "qwen2.5:0.5b");
        assert_eq!(sent["max_tokens"], 45);
        assert!((sent["temperature"].as_f64().unwrap() - 0.8).abs() < 0.01);
        assert_eq!(sent["messages"][0]["role"], "system");
        assert_eq!(sent["messages"][1]["role"], "user");

        let with_key = AiProviderConfig {
            api_key: "sk-abc-123".into(),
            ..no_key
        };
        let _ = client
            .chat_completion(&with_key, "SYS", "USR", 45, 0.8, Duration::from_secs(3))
            .await
            .expect("ok with key");
        assert_eq!(
            cap.auth.lock().expect("lock").as_deref(),
            Some("Bearer sk-abc-123")
        );
    }

    #[tokio::test]
    async fn fallback_chain_skips_disabled_429_timeout_and_hits_next_provider() {
        let hits_429 = Arc::new(AtomicU64::new(0));
        let hits_ok = Arc::new(AtomicU64::new(0));
        let hits_disabled = Arc::new(AtomicU64::new(0));

        let c_dis = Arc::clone(&hits_disabled);
        let c_429 = Arc::clone(&hits_429);
        let c_ok = Arc::clone(&hits_ok);

        let app = Router::new()
            .route(
                "/disabled",
                post(move || {
                    let c = Arc::clone(&c_dis);
                    async move {
                        c.fetch_add(1, Ordering::SeqCst);
                        (AxumStatus::OK, Json(json!({ "choices": [{ "message": { "content": "NO" } }] })))
                    }
                }),
            )
            .route(
                "/ratelimit",
                post(move || {
                    let c = Arc::clone(&c_429);
                    async move {
                        c.fetch_add(1, Ordering::SeqCst);
                        (AxumStatus::TOO_MANY_REQUESTS, Json(json!({ "error": "rate limit" })))
                    }
                }),
            )
            .route(
                "/slow",
                post(|| async {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    (AxumStatus::OK, Json(json!({ "choices": [{ "message": { "content": "SLOW" } }] })))
                }),
            )
            .route(
                "/ok",
                post(move || {
                    let c = Arc::clone(&c_ok);
                    async move {
                        c.fetch_add(1, Ordering::SeqCst);
                        (
                            AxumStatus::OK,
                            Json(json!({ "choices": [{ "message": { "content": "JUMP|Fallback funcionou!" } }] })),
                        )
                    }
                }),
            );

        let tcp = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = tcp.local_addr().expect("addr").port();
        tokio::spawn(async move {
            let _ = axum::serve(tcp, app).await;
        });

        let cfg = AiConfig {
            enabled: true,
            cooldown_seconds: 60,
            ai_timeout_seconds: 1,
            ai_max_tokens: 45,
            ai_temperature: 0.8,
            ai_providers: vec![
                AiProviderConfig {
                    name: "disabled".into(),
                    enabled: false,
                    base_url: format!("http://127.0.0.1:{port}/disabled"),
                    model: "m0".into(),
                    api_key: String::new(),
                    timeout_seconds: None,
                },
                AiProviderConfig {
                    name: "ratelimit".into(),
                    enabled: true,
                    base_url: format!("http://127.0.0.1:{port}/ratelimit"),
                    model: "m1".into(),
                    api_key: String::new(),
                    timeout_seconds: None,
                },
                AiProviderConfig {
                    name: "slow".into(),
                    enabled: true,
                    base_url: format!("http://127.0.0.1:{port}/slow"),
                    model: "m2".into(),
                    api_key: String::new(),
                    timeout_seconds: None,
                },
                AiProviderConfig {
                    name: "ok".into(),
                    enabled: true,
                    base_url: format!("http://127.0.0.1:{port}/ok"),
                    model: "m3".into(),
                    api_key: String::new(),
                    timeout_seconds: None,
                },
            ],
            ..AiConfig::default()
        };

        let svc = LlmService::new(cfg);
        let reply = svc
            .ask_with_fallback("SYS", "HI", false, None)
            .await
            .expect("first call executes");
        assert!(!reply.from_fallback);
        assert_eq!(reply.provider_name, "ok");
        assert_eq!(reply.content, "JUMP|Fallback funcionou!");
        assert_eq!(hits_disabled.load(Ordering::SeqCst), 0);
        assert_eq!(hits_429.load(Ordering::SeqCst), 1);
        assert_eq!(hits_ok.load(Ordering::SeqCst), 1);

        // Cooldown prevents any HTTP request on the immediate next call
        let blocked = svc.ask_with_fallback("SYS", "HI2", false, None).await;
        assert!(blocked.is_none());
        assert_eq!(hits_429.load(Ordering::SeqCst), 1);
        assert_eq!(hits_ok.load(Ordering::SeqCst), 1);

        // Bypassing cooldown allows manual requests
        let allowed = svc
            .ask_with_fallback("SYS", "HI3", true, None)
            .await
            .expect("manual bypass");
        assert_eq!(allowed.provider_name, "ok");
        assert_eq!(hits_ok.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn all_providers_failing_returns_local_fallback_phrase() {
        let cfg = AiConfig {
            enabled: true,
            ai_timeout_seconds: 1,
            ai_providers: vec![AiProviderConfig {
                name: "dead".into(),
                enabled: true,
                base_url: "http://127.0.0.1:1/v1/chat/completions".into(),
                model: "none".into(),
                api_key: String::new(),
                timeout_seconds: None,
            }],
            ..AiConfig::default()
        };

        let svc = LlmService::new(cfg);
        let reply = svc
            .ask_with_fallback("SYS", "HI", true, None)
            .await
            .expect("must return local fallback");
        assert!(reply.from_fallback);
        assert_eq!(reply.provider_name, "local-fallback");
        assert!(DEFAULT_LOCAL_FALLBACK_PHRASES.contains(&reply.content.as_str()));
    }

    #[tokio::test]
    async fn fallback_handles_500_502_503_504_empty_and_invalid_json() {
        let hits = Arc::new(AtomicU64::new(0));
        let hits_ok = Arc::clone(&hits);

        let app = Router::new()
            .route(
                "/e500",
                post(|| async { (AxumStatus::INTERNAL_SERVER_ERROR, "boom") }),
            )
            .route(
                "/e502",
                post(|| async { (AxumStatus::BAD_GATEWAY, "bad gateway") }),
            )
            .route(
                "/e503",
                post(|| async { (AxumStatus::SERVICE_UNAVAILABLE, "overloaded") }),
            )
            .route(
                "/e504",
                post(|| async { (AxumStatus::GATEWAY_TIMEOUT, "gateway timeout") }),
            )
            .route(
                "/empty",
                post(|| async { (AxumStatus::OK, Json(json!({ "choices": [] }))) }),
            )
            .route(
                "/badjson",
                post(|| async { (AxumStatus::OK, "{not-valid-json") }),
            )
            .route(
                "/ok",
                post(move || {
                    let c = Arc::clone(&hits_ok);
                    async move {
                        c.fetch_add(1, Ordering::SeqCst);
                        (
                            AxumStatus::OK,
                            Json(json!({
                                "choices": [{ "message": { "content": "WAVE|Recovered!" } }]
                            })),
                        )
                    }
                }),
            );

        let tcp = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = tcp.local_addr().expect("addr").port();
        tokio::spawn(async move {
            let _ = axum::serve(tcp, app).await;
        });

        let mk = |name: &str, path: &str| AiProviderConfig {
            name: name.into(),
            enabled: true,
            base_url: format!("http://127.0.0.1:{port}{path}"),
            model: format!("{name}-model"),
            api_key: String::new(),
            timeout_seconds: None,
        };

        let cfg = AiConfig {
            enabled: true,
            ai_timeout_seconds: 2,
            ai_providers: vec![
                mk("p500", "/e500"),
                mk("p502", "/e502"),
                mk("p503", "/e503"),
                mk("p504", "/e504"),
                mk("pempty", "/empty"),
                mk("pbadjson", "/badjson"),
                mk("pok", "/ok"),
            ],
            ..AiConfig::default()
        };

        let svc = LlmService::new(cfg);
        let reply = svc.ask("SYS", "HI").await.expect("should recover on pok");
        assert_eq!(reply.provider_name, "pok");
        assert_eq!(reply.content, "WAVE|Recovered!");
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // Verify direct InvalidResponse classification on invalid JSON.
        let bad_err = OpenAiCompatibleClient::new()
            .chat_completion(
                &mk("bad", "/badjson"),
                "SYS",
                "HI",
                32,
                0.7,
                Duration::from_secs(2),
            )
            .await
            .expect_err("invalid json should fail");
        assert!(matches!(bad_err, ProviderError::InvalidResponse(_)));
        assert_eq!(bad_err.short_reason(), "invalid JSON");
        assert!(!bad_err.trips_circuit_breaker());
        // Only 503 among the failed entries above should trip the circuit breaker.
        assert!(svc
            .paused_remaining(0, &svc.config().ai_providers[0])
            .is_none());
        assert!(svc
            .paused_remaining(1, &svc.config().ai_providers[1])
            .is_none());
        assert!(svc
            .paused_remaining(2, &svc.config().ai_providers[2])
            .is_some());
        assert!(svc
            .paused_remaining(3, &svc.config().ai_providers[3])
            .is_none());
        assert!(svc
            .paused_remaining(4, &svc.config().ai_providers[4])
            .is_none());
        assert!(svc
            .paused_remaining(5, &svc.config().ai_providers[5])
            .is_none());
    }

    #[tokio::test]
    async fn circuit_breaker_pauses_429_and_503_and_recovers_after_expiry() {
        let hits_429 = Arc::new(AtomicU64::new(0));
        let hits_503 = Arc::new(AtomicU64::new(0));
        let hits_ok = Arc::new(AtomicU64::new(0));

        let c_429 = Arc::clone(&hits_429);
        let c_503 = Arc::clone(&hits_503);
        let c_ok = Arc::clone(&hits_ok);

        let app = Router::new()
            .route(
                "/p429",
                post(move || {
                    let c = Arc::clone(&c_429);
                    async move {
                        c.fetch_add(1, Ordering::SeqCst);
                        (AxumStatus::TOO_MANY_REQUESTS, "limit reached")
                    }
                }),
            )
            .route(
                "/p503",
                post(move || {
                    let c = Arc::clone(&c_503);
                    async move {
                        c.fetch_add(1, Ordering::SeqCst);
                        (AxumStatus::SERVICE_UNAVAILABLE, "busy")
                    }
                }),
            )
            .route(
                "/ok",
                post(move || {
                    let c = Arc::clone(&c_ok);
                    async move {
                        c.fetch_add(1, Ordering::SeqCst);
                        (
                            AxumStatus::OK,
                            Json(json!({
                                "choices": [{ "message": { "content": "SIT|Ready" } }]
                            })),
                        )
                    }
                }),
            );

        let tcp = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = tcp.local_addr().expect("addr").port();
        tokio::spawn(async move {
            let _ = axum::serve(tcp, app).await;
        });

        // Use duplicate provider names to confirm slot keys do not collide.
        let cfg = AiConfig {
            enabled: true,
            ai_timeout_seconds: 2,
            ai_providers: vec![
                AiProviderConfig {
                    name: "gemini".into(),
                    enabled: true,
                    base_url: format!("http://127.0.0.1:{port}/p429"),
                    model: "gemini-3.5-flash-lite".into(),
                    api_key: String::new(),
                    timeout_seconds: None,
                },
                AiProviderConfig {
                    name: "gemini".into(),
                    enabled: true,
                    base_url: format!("http://127.0.0.1:{port}/p503"),
                    model: "gemma-4-26b-a4b-it".into(),
                    api_key: String::new(),
                    timeout_seconds: None,
                },
                AiProviderConfig {
                    name: "ok".into(),
                    enabled: true,
                    base_url: format!("http://127.0.0.1:{port}/ok"),
                    model: "backup".into(),
                    api_key: String::new(),
                    timeout_seconds: None,
                },
            ],
            ..AiConfig::default()
        };

        let svc = LlmService::with_circuit_breaker(cfg, Duration::from_millis(250));

        // 1st call hits both failing providers, pauses them, and succeeds on "ok".
        let r1 = svc.ask("SYS", "1").await.expect("first ok");
        assert_eq!(r1.provider_name, "ok");
        assert_eq!(hits_429.load(Ordering::SeqCst), 1);
        assert_eq!(hits_503.load(Ordering::SeqCst), 1);
        assert_eq!(hits_ok.load(Ordering::SeqCst), 1);

        // 2nd call skips both paused providers immediately.
        let r2 = svc.ask("SYS", "2").await.expect("second ok");
        assert_eq!(r2.provider_name, "ok");
        assert_eq!(hits_429.load(Ordering::SeqCst), 1);
        assert_eq!(hits_503.load(Ordering::SeqCst), 1);
        assert_eq!(hits_ok.load(Ordering::SeqCst), 2);

        // After expiry, both providers are retried normally.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(svc
            .paused_remaining(0, &svc.config().ai_providers[0])
            .is_none());
        assert!(svc
            .paused_remaining(1, &svc.config().ai_providers[1])
            .is_none());

        let r3 = svc.ask("SYS", "3").await.expect("third ok");
        assert_eq!(r3.provider_name, "ok");
        assert_eq!(hits_429.load(Ordering::SeqCst), 2);
        assert_eq!(hits_503.load(Ordering::SeqCst), 2);
        assert_eq!(hits_ok.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn all_providers_paused_returns_local_fallback_without_http_calls() {
        let hits = Arc::new(AtomicU64::new(0));
        let hits_srv = Arc::clone(&hits);

        let app = Router::new().route(
            "/p503",
            post(move || {
                let c = Arc::clone(&hits_srv);
                async move {
                    c.fetch_add(1, Ordering::SeqCst);
                    (AxumStatus::SERVICE_UNAVAILABLE, "down")
                }
            }),
        );

        let tcp = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = tcp.local_addr().expect("addr").port();
        tokio::spawn(async move {
            let _ = axum::serve(tcp, app).await;
        });

        let cfg = AiConfig {
            enabled: true,
            ai_timeout_seconds: 2,
            ai_providers: vec![AiProviderConfig {
                name: "gemini-flash-lite".into(),
                enabled: true,
                base_url: format!("http://127.0.0.1:{port}/p503"),
                model: "gemini-3.5-flash-lite".into(),
                api_key: String::new(),
                timeout_seconds: None,
            }],
            ..AiConfig::default()
        };

        let svc = LlmService::with_circuit_breaker(cfg, Duration::from_secs(60));
        let r1 = svc
            .ask_with_fallback("SYS", "1", true, None)
            .await
            .expect("first fallback");
        assert!(r1.from_fallback);
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        let r2 = svc
            .ask_with_fallback("SYS", "2", true, None)
            .await
            .expect("second fallback");
        assert!(r2.from_fallback);
        assert_eq!(r2.provider_name, "local-fallback");
        assert!(DEFAULT_LOCAL_FALLBACK_PHRASES.contains(&r2.content.as_str()));
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn initialize_validates_providers_without_spawning_local_server() {
        let local_cfg = AiConfig {
            enabled: true,
            ai_providers: vec![AiProviderConfig {
                name: "local-endpoint".into(),
                enabled: true,
                base_url: "http://127.0.0.1:11434/v1/chat/completions".into(),
                model: "local-model".into(),
                api_key: String::new(),
                timeout_seconds: None,
            }],
            ..AiConfig::default()
        };
        let svc = LlmService::new(local_cfg);
        let init = svc.initialize().await;
        assert_eq!(init.status, LlmInitStatus::Ready);
        assert_eq!(init.active_provider.as_deref(), Some("local-endpoint"));

        let invalid_cfg = AiConfig {
            enabled: true,
            ai_providers: vec![
                AiProviderConfig {
                    name: "missing-fields".into(),
                    enabled: true,
                    base_url: String::new(),
                    model: String::new(),
                    api_key: String::new(),
                    timeout_seconds: None,
                },
                AiProviderConfig {
                    name: "missing-key".into(),
                    enabled: true,
                    base_url: "https://example.com/v1/chat/completions".into(),
                    model: "m".into(),
                    api_key: "env:ASUNA_DEFINITELY_UNSET_KEY_999999".into(),
                    timeout_seconds: None,
                },
            ],
            ..AiConfig::default()
        };
        let bad_svc = LlmService::new(invalid_cfg);
        let bad_init = bad_svc.initialize().await;
        assert_eq!(bad_init.status, LlmInitStatus::Unavailable);
        assert!(bad_init.detail.contains("missing base_url or model"));
        assert!(bad_init.detail.contains("missing API key"));
    }
}
