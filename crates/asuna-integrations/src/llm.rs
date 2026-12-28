//! Unified OpenAI-compatible (`/chat/completions`) async HTTP client and multi-provider
//! fallback service supporting Ollama (local), Google AI Studio (Gemini / Gemma 3),
//! OpenRouter, Groq, Cerebras, or any other OpenAI-compatible endpoint.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use asuna_core::{AiConfig, AiMessages, AiProviderConfig};
use reqwest::StatusCode;
use serde_json::{json, Value};
use tracing::{info, warn};

use crate::error::IntegrationError;
use crate::ollama::{find_ollama_executable, parse_installed_models, pick_best_available_model};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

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
    pub started_local_server: bool,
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
        model_override: Option<&str>,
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

        let model = model_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| provider.model.trim())
            .to_string();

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

    /// Queries `<origin>/api/tags` when checking a local Ollama server.
    pub async fn get_text(&self, url: &str, timeout: Duration) -> Option<String> {
        let resp = self.http.get(url).timeout(timeout).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        resp.text().await.ok()
    }

    /// Sends a lightweight JSON `POST` and drains the body (used for local Ollama warm-up).
    pub async fn post_json_silent(&self, url: &str, body: &Value, timeout: Duration) {
        if let Ok(resp) = self.http.post(url).timeout(timeout).json(body).send().await {
            let _ = resp.text().await;
        }
    }
}

/// Multi-provider async LLM service enforcing cooldown, ordered fallback, and local phrase recovery.
pub struct LlmService {
    config: AiConfig,
    client: OpenAiCompatibleClient,
    model_overrides: Mutex<Vec<(String, String)>>,
    active_provider: Mutex<String>,
    active_model: Mutex<String>,
    ready: AtomicBool,
    started_by_shimeji: AtomicBool,
    last_error: Mutex<String>,
    last_call_ms: AtomicU64,
    fallback_cursor: AtomicU64,
    child_process: Mutex<Option<Child>>,
}

impl LlmService {
    /// Creates a new [`LlmService`] from the unified [`AiConfig`].
    pub fn new(config: AiConfig) -> Self {
        let first_enabled = config.ai_providers.iter().find(|p| p.enabled);
        let init_provider = first_enabled
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "none".into());
        let init_model = first_enabled
            .map(|p| p.model.clone())
            .unwrap_or_else(|| config.model.clone());

        Self {
            config,
            client: OpenAiCompatibleClient::new(),
            model_overrides: Mutex::new(Vec::new()),
            active_provider: Mutex::new(init_provider),
            active_model: Mutex::new(init_model),
            ready: AtomicBool::new(false),
            started_by_shimeji: AtomicBool::new(false),
            last_error: Mutex::new(String::new()),
            last_call_ms: AtomicU64::new(0),
            fallback_cursor: AtomicU64::new(0),
            child_process: Mutex::new(None),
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
            .unwrap_or_else(|_| self.config.model.clone())
    }

    pub fn last_error(&self) -> String {
        self.last_error
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default()
    }

    /// Validates enabled providers, auto-starting a local Ollama server only if needed.
    pub async fn initialize(&self) -> LlmInitResult {
        if !self.config.enabled {
            self.ready.store(false, Ordering::SeqCst);
            self.set_error("AI disabled in settings");
            return LlmInitResult {
                status: LlmInitStatus::Disabled,
                active_provider: None,
                active_model: None,
                detail: self.last_error(),
                started_local_server: false,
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
                started_local_server: false,
            };
        }

        let mut started_local = false;
        let mut ready_candidates: Vec<(String, String)> = Vec::new();
        let mut errors: Vec<String> = Vec::new();

        for p in &enabled {
            if p.is_local() && p.base_url.to_ascii_lowercase().contains("11434") {
                match self.prepare_local_ollama(p, &mut started_local).await {
                    Ok(chosen_model) => {
                        self.set_model_override(&p.name, &chosen_model);
                        ready_candidates.push((p.name.clone(), chosen_model));
                    }
                    Err(err) => {
                        errors.push(format!("{}: {err}", p.name));
                    }
                }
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
                started_local_server: started_local,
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
            started_local_server: started_local,
        }
    }

    /// Tries every enabled provider in configured order, falling through on network error,
    /// timeout, HTTP 429, or any non-2xx/empty response.
    pub async fn ask(
        &self,
        system_prompt: &str,
        user_message: &str,
    ) -> Result<LlmReply, IntegrationError> {
        if !self.config.enabled {
            return Err(IntegrationError::OllamaUnavailable(
                "AI disabled in settings".into(),
            ));
        }

        let enabled: Vec<&AiProviderConfig> = self
            .config
            .ai_providers
            .iter()
            .filter(|p| p.enabled)
            .collect();
        if enabled.is_empty() {
            return Err(IntegrationError::NoEnabledProviders);
        }

        let mut failures = Vec::new();

        for provider in enabled {
            let model_override = self.get_model_override(&provider.name);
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
                    model_override.as_deref(),
                    system_prompt,
                    user_message,
                    self.config.ai_max_tokens,
                    self.config.ai_temperature,
                    timeout,
                )
                .await
            {
                Ok(reply) => {
                    self.set_active(&reply.provider_name, &reply.model);
                    self.ready.store(true, Ordering::SeqCst);
                    self.set_error("");
                    return Ok(reply);
                }
                Err(err) => {
                    warn!(
                        provider = %provider.name,
                        model = %model_override.as_deref().unwrap_or(&provider.model),
                        error = %err,
                        "AI provider failed; trying next provider in fallback chain"
                    );
                    failures.push(format!("{}: {err}", provider.name));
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

    /// Stops any local `ollama serve` process started by this service.
    pub fn shutdown(&self) {
        if !self.started_by_shimeji.swap(false, Ordering::SeqCst) {
            return;
        }
        if let Ok(mut slot) = self.child_process.lock() {
            if let Some(mut child) = slot.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    async fn prepare_local_ollama(
        &self,
        provider: &AiProviderConfig,
        started_local: &mut bool,
    ) -> Result<String, String> {
        let origin = provider
            .origin_url()
            .map(|u| normalize_loopback_url(&u))
            .unwrap_or_else(|| "http://127.0.0.1:11434".into());
        let tags_url = format!("{origin}/api/tags");

        let mut tags_json = self
            .client
            .get_text(&tags_url, Duration::from_millis(1800))
            .await;

        if tags_json.is_none() {
            let Some(exe) = find_ollama_executable() else {
                return Err("Ollama not found".into());
            };
            if !self.start_ollama_process(&exe) {
                return Err("failed to start ollama serve".into());
            }
            *started_local = true;

            let timeout = Duration::from_secs(self.config.startup_timeout_seconds.max(1) as u64);
            let deadline = Instant::now() + timeout;
            while Instant::now() < deadline && tags_json.is_none() {
                tokio::time::sleep(Duration::from_millis(450)).await;
                tags_json = self
                    .client
                    .get_text(&tags_url, Duration::from_millis(1500))
                    .await;
            }
        }

        let Some(body) = tags_json else {
            return Err(format!("Ollama offline at {origin}"));
        };

        let installed = parse_installed_models(&body);
        let chosen = if let Some(best) = pick_best_available_model(&provider.model, &installed) {
            if !best.eq_ignore_ascii_case(provider.model.trim()) {
                info!(
                    requested = %provider.model,
                    selected = %best,
                    "Configured Ollama model not found; auto-selecting installed model"
                );
            }
            best
        } else if installed.is_empty() {
            return Err(format!("no models installed (e.g. {})", provider.model));
        } else {
            provider.model.clone()
        };

        // Warm up via /v1/chat/completions directly so Ollama keeps the exact same
        // context runner loaded and real replies stay sub-second (~250ms vs >5s reload).
        let warm_url = format!("{origin}/v1/chat/completions");
        let warm_body = json!({
            "model": chosen,
            "messages": [{ "role": "user", "content": "ok" }],
            "max_tokens": 1,
            "temperature": 0.0,
        });
        self.client
            .post_json_silent(&warm_url, &warm_body, Duration::from_secs(30))
            .await;

        Ok(chosen)
    }

    fn start_ollama_process(&self, executable: &PathBuf) -> bool {
        let mut cmd = Command::new(executable);
        cmd.arg("serve")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env("OLLAMA_NUM_PARALLEL", "1");

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        match cmd.spawn() {
            Ok(child) => {
                if let Ok(mut slot) = self.child_process.lock() {
                    *slot = Some(child);
                }
                self.started_by_shimeji.store(true, Ordering::SeqCst);
                info!(exe = %executable.display(), "Started ollama serve in background");
                true
            }
            Err(err) => {
                warn!(%err, "Failed to start ollama serve");
                false
            }
        }
    }

    fn set_active(&self, provider: &str, model: &str) {
        if let Ok(mut p) = self.active_provider.lock() {
            *p = provider.to_string();
        }
        if let Ok(mut m) = self.active_model.lock() {
            *m = model.to_string();
        }
    }

    fn set_model_override(&self, provider_name: &str, model: &str) {
        if let Ok(mut map) = self.model_overrides.lock() {
            if let Some((_, slot)) = map.iter_mut().find(|(n, _)| n == provider_name) {
                *slot = model.to_string();
            } else {
                map.push((provider_name.to_string(), model.to_string()));
            }
        }
    }

    fn get_model_override(&self, provider_name: &str) -> Option<String> {
        self.model_overrides.lock().ok().and_then(|map| {
            map.iter()
                .find(|(n, _)| n == provider_name)
                .map(|(_, m)| m.clone())
        })
    }

    fn set_error(&self, msg: &str) {
        if let Ok(mut slot) = self.last_error.lock() {
            slot.clear();
            slot.push_str(msg);
        }
    }
}

impl Drop for LlmService {
    fn drop(&mut self) {
        self.shutdown();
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
            .chat_completion(&no_key, None, "SYS", "USR", 45, 0.8, Duration::from_secs(3))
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
            .chat_completion(
                &with_key,
                None,
                "SYS",
                "USR",
                45,
                0.8,
                Duration::from_secs(3),
            )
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
}
