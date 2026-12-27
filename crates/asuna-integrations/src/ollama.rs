//! Lightweight local Ollama server manager and async `/api/chat` client.
//!
//! Mirrors `OllamaManager.java`:
//! - Probes `GET /api/tags`
//! - Starts `ollama serve` hidden (no console window) only for local URLs when unreachable
//! - Verifies the configured model exists and performs a minimal warm-up
//! - Stops the child process on shutdown/drop only if Shimeji launched it

use std::env;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use asuna_core::AiConfig;
use serde_json::{json, Value};
use tracing::{info, warn};

use crate::error::IntegrationError;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Initialization outcome matching `OllamaManager.Status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OllamaStatus {
    Ok,
    OllamaNotInstalled,
    StartupTimeout,
    ModelNotFound,
    WarmupFailed,
    Disabled,
}

/// Result returned by [`OllamaManager::initialize`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitResult {
    pub status: OllamaStatus,
    pub detail: String,
    pub started_server: bool,
}

impl InitResult {
    /// Returns `true` when Ollama is initialized and ready for queries.
    pub fn is_ok(&self) -> bool {
        self.status == OllamaStatus::Ok
    }
}

/// Async Ollama lifecycle and chat query manager.
pub struct OllamaManager {
    config: AiConfig,
    active_model: Mutex<String>,
    client: reqwest::Client,
    ready: AtomicBool,
    started_by_shimeji: AtomicBool,
    last_error: Mutex<String>,
    child_process: Mutex<Option<Child>>,
}

impl OllamaManager {
    /// Creates a new manager from the given [`AiConfig`].
    pub fn new(config: AiConfig) -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_millis(2500))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let initial_model = config.model.clone();

        Self {
            config,
            active_model: Mutex::new(initial_model),
            client,
            ready: AtomicBool::new(false),
            started_by_shimeji: AtomicBool::new(false),
            last_error: Mutex::new(String::new()),
            child_process: Mutex::new(None),
        }
    }

    pub fn config(&self) -> &AiConfig {
        &self.config
    }

    /// Returns the currently selected model (requested model or smart fallback).
    pub fn active_model(&self) -> String {
        self.active_model
            .lock()
            .map(|m| m.clone())
            .unwrap_or_else(|_| self.config.model.clone())
    }

    /// Returns `true` if initialization succeeded and the model is warmed up.
    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::SeqCst)
    }

    /// Returns the most recent initialization error detail, if any.
    pub fn last_error(&self) -> String {
        self.last_error
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default()
    }

    /// Returns `true` if this manager spawned the local `ollama serve` process.
    pub fn is_started_by_shimeji(&self) -> bool {
        self.started_by_shimeji.load(Ordering::SeqCst)
    }

    /// Probes Ollama, optionally starts it locally, validates the model, and warms it up.
    pub async fn initialize(&self) -> InitResult {
        if !self.config.enabled {
            self.set_error("AI disabled in conf/ai_config.properties");
            return InitResult {
                status: OllamaStatus::Disabled,
                detail: self.last_error(),
                started_server: false,
            };
        }

        self.ready.store(false, Ordering::SeqCst);
        let tags_url = format!("{}/api/tags", self.config.ollama_url);
        let mut tags_json = self
            .http_get_text(&tags_url, Duration::from_millis(2000))
            .await;
        let mut did_start = false;

        if tags_json.is_none() && is_local_url(&self.config.ollama_url) {
            let Some(exe) = find_ollama_executable() else {
                let detail = r"Ollama not found in PATH or %LOCALAPPDATA%\Programs\Ollama";
                self.set_error(detail);
                return InitResult {
                    status: OllamaStatus::OllamaNotInstalled,
                    detail: detail.to_string(),
                    started_server: false,
                };
            };

            if !self.start_ollama_process(&exe) {
                let detail = "Failed to start ollama serve";
                self.set_error(detail);
                return InitResult {
                    status: OllamaStatus::StartupTimeout,
                    detail: detail.to_string(),
                    started_server: false,
                };
            }
            did_start = true;

            let timeout = Duration::from_secs(self.config.startup_timeout_seconds.max(1) as u64);
            let deadline = Instant::now() + timeout;
            while Instant::now() < deadline && tags_json.is_none() {
                tokio::time::sleep(Duration::from_millis(450)).await;
                tags_json = self
                    .http_get_text(&tags_url, Duration::from_millis(1500))
                    .await;
            }
        }

        let Some(tags_body) = tags_json else {
            let detail = format!(
                "Ollama server did not respond at {}",
                self.config.ollama_url
            );
            self.set_error(&detail);
            return InitResult {
                status: OllamaStatus::StartupTimeout,
                detail,
                started_server: did_start,
            };
        };

        let installed = parse_installed_models(&tags_body);
        let chosen_model = if has_model_in_tags(&tags_body, &self.config.model) {
            self.config.model.clone()
        } else if let Some(fallback_model) =
            pick_best_available_model(&self.config.model, &installed)
        {
            info!(
                requested = %self.config.model,
                selected = %fallback_model,
                "Configured Ollama model not found; auto-selecting installed model"
            );
            fallback_model
        } else {
            let detail = format!(
                "Model '{}' not found. Run: ollama pull {}",
                self.config.model, self.config.model
            );
            self.set_error(&detail);
            return InitResult {
                status: OllamaStatus::ModelNotFound,
                detail,
                started_server: did_start,
            };
        };

        if let Ok(mut m) = self.active_model.lock() {
            *m = chosen_model.clone();
        }

        let warm_url = format!("{}/api/generate", self.config.ollama_url);
        let warm_body = json!({
            "model": chosen_model,
            "prompt": "",
            "stream": false,
            "keep_alive": self.config.keep_alive,
            "options": {
                "num_ctx": self.config.num_ctx,
                "num_predict": 1,
                "num_thread": self.config.num_thread,
            }
        });

        match self
            .http_post_json(&warm_url, &warm_body, Duration::from_secs(45))
            .await
        {
            Ok(resp_text) => {
                if let Some(err_msg) = extract_error_field(&resp_text) {
                    self.set_error(&err_msg);
                    return InitResult {
                        status: OllamaStatus::WarmupFailed,
                        detail: err_msg,
                        started_server: did_start,
                    };
                }
            }
            Err(err) => {
                let detail = format!("Warm-up timed out or failed: {err}");
                self.set_error(&detail);
                return InitResult {
                    status: OllamaStatus::WarmupFailed,
                    detail,
                    started_server: did_start,
                };
            }
        }

        self.ready.store(true, Ordering::SeqCst);
        self.set_error("");
        InitResult {
            status: OllamaStatus::Ok,
            detail: format!("Ollama ready with {chosen_model}"),
            started_server: did_start,
        }
    }

    /// Sends a stateless request to `POST /api/chat` and returns the trimmed reply text.
    pub async fn ask(
        &self,
        system_prompt: &str,
        user_event: &str,
    ) -> Result<String, IntegrationError> {
        if !self.is_ready() {
            let msg = self.last_error();
            return Err(IntegrationError::OllamaUnavailable(if msg.is_empty() {
                "Ollama unavailable".to_string()
            } else {
                msg
            }));
        }

        let url = format!("{}/api/chat", self.config.ollama_url);
        let body = json!({
            "model": self.active_model(),
            "stream": false,
            "keep_alive": self.config.keep_alive,
            "options": {
                "num_ctx": self.config.num_ctx,
                "num_predict": self.config.num_predict,
                "num_thread": self.config.num_thread,
                "temperature": 0.7,
            },
            "messages": [
                { "role": "system", "content": system_prompt },
                { "role": "user", "content": user_event },
            ]
        });

        let resp_text = self
            .http_post_json(&url, &body, Duration::from_secs(50))
            .await?;

        if let Some(err_msg) = extract_error_field(&resp_text) {
            return Err(IntegrationError::OllamaError(err_msg));
        }

        match extract_chat_content(&resp_text) {
            Some(content) if !content.trim().is_empty() => Ok(content.trim().to_string()),
            _ => Err(IntegrationError::EmptyModelResponse),
        }
    }

    /// Terminates the spawned `ollama serve` process, if launched by this manager.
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

    fn set_error(&self, msg: &str) {
        if let Ok(mut slot) = self.last_error.lock() {
            slot.clear();
            slot.push_str(msg);
        }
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

    async fn http_get_text(&self, url: &str, timeout: Duration) -> Option<String> {
        let resp = self.client.get(url).timeout(timeout).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        resp.text().await.ok()
    }

    async fn http_post_json(
        &self,
        url: &str,
        body: &Value,
        timeout: Duration,
    ) -> Result<String, IntegrationError> {
        let resp = self
            .client
            .post(url)
            .timeout(timeout)
            .json(body)
            .send()
            .await?;
        Ok(resp.text().await?)
    }
}

impl Drop for OllamaManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Returns `true` if the URL targets loopback (`127.0.0.1` or `localhost`).
pub fn is_local_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains("127.0.0.1") || lower.contains("localhost")
}

/// Searches standard install location and `PATH` for the `ollama` binary.
pub fn find_ollama_executable() -> Option<PathBuf> {
    if let Ok(local_app_data) = env::var("LOCALAPPDATA") {
        if !local_app_data.is_empty() {
            let candidate = PathBuf::from(local_app_data)
                .join("Programs")
                .join("Ollama")
                .join("ollama.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Some(path_os) = env::var_os("PATH") {
        for dir in env::split_paths(&path_os) {
            let exe = dir.join("ollama.exe");
            if exe.is_file() {
                return Some(exe);
            }
            let bin = dir.join("ollama");
            if bin.is_file() {
                return Some(bin);
            }
        }
    }
    None
}

/// Extracts unique installed model names from Ollama's `GET /api/tags` JSON response.
pub fn parse_installed_models(tags_json: &str) -> Vec<String> {
    let Ok(val) = serde_json::from_str::<Value>(tags_json) else {
        return Vec::new();
    };
    let Some(models) = val.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in models {
        let candidate = entry
            .get("name")
            .or_else(|| entry.get("model"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(name) = candidate {
            if !out
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(name))
            {
                out.push(name.to_string());
            }
        }
    }
    out
}

/// Picks the requested model when installed, otherwise a preferred lightweight model,
/// otherwise the first installed model.
pub fn pick_best_available_model(requested: &str, installed: &[String]) -> Option<String> {
    if installed.is_empty() {
        return None;
    }
    let req = requested.trim();
    if !req.is_empty() {
        if let Some(exact) = installed.iter().find(|m| m.eq_ignore_ascii_case(req)) {
            return Some(exact.clone());
        }
    }
    const PREFERRED: &[&str] = &[
        "qwen2.5:0.5b",
        "qwen2.5:1.5b",
        "llama3.2:1b",
        "gemma2:2b",
        "phi3:mini",
    ];
    for pref in PREFERRED {
        if let Some(found) = installed.iter().find(|m| m.eq_ignore_ascii_case(pref)) {
            return Some(found.clone());
        }
    }
    Some(installed[0].clone())
}

/// Checks whether `target_model` exists in an Ollama `/api/tags` JSON payload.
pub fn has_model_in_tags(tags_json: &str, target_model: &str) -> bool {
    let Ok(val) = serde_json::from_str::<Value>(tags_json) else {
        return false;
    };
    let target = target_model.trim().to_ascii_lowercase();
    let target_no_latest = target.strip_suffix(":latest").unwrap_or(&target);
    let target_with_latest = format!("{target_no_latest}:latest");

    let Some(models) = val.get("models").and_then(Value::as_array) else {
        return false;
    };
    for entry in models {
        for key in ["name", "model"] {
            if let Some(raw) = entry.get(key).and_then(Value::as_str) {
                let lower = raw.trim().to_ascii_lowercase();
                if lower == target || lower == target_no_latest || lower == target_with_latest {
                    return true;
                }
            }
        }
    }
    false
}

/// Extracts `message.content` (or fallback `response`) from an Ollama JSON reply.
pub fn extract_chat_content(json_str: &str) -> Option<String> {
    let val = serde_json::from_str::<Value>(json_str).ok()?;
    if let Some(content) = val
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
    {
        return Some(content.to_string());
    }
    val.get("response")
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

fn extract_error_field(json_str: &str) -> Option<String> {
    let val = serde_json::from_str::<Value>(json_str).ok()?;
    val.get("error")
        .and_then(Value::as_str)
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use tokio::net::TcpListener;

    #[test]
    fn matches_models_with_or_without_latest_tag() {
        let tags = r#"{"models":[{"name":"qwen2.5:0.5b"},{"model":"llama3:latest"}]}"#;
        assert!(has_model_in_tags(tags, "qwen2.5:0.5b"));
        assert!(has_model_in_tags(tags, "QWEN2.5:0.5B"));
        assert!(has_model_in_tags(tags, "llama3"));
        assert!(has_model_in_tags(tags, "llama3:latest"));
        assert!(!has_model_in_tags(tags, "mistral:7b"));
        assert!(!has_model_in_tags("{bad", "qwen2.5:0.5b"));

        let parsed = parse_installed_models(tags);
        assert_eq!(parsed, vec!["qwen2.5:0.5b", "llama3:latest"]);
        assert_eq!(
            pick_best_available_model("missing:tag", &parsed).as_deref(),
            Some("qwen2.5:0.5b")
        );
        assert_eq!(
            pick_best_available_model("llama3:latest", &parsed).as_deref(),
            Some("llama3:latest")
        );
        assert!(pick_best_available_model("any", &[]).is_none());
    }

    #[test]
    fn extracts_chat_content_and_response_fallback() {
        let chat = r#"{"message":{"role":"assistant","content":"WAVE|Olá!"}}"#;
        assert_eq!(extract_chat_content(chat).as_deref(), Some("WAVE|Olá!"));

        let gen = r#"{"response":"SIT|Descansando"}"#;
        assert_eq!(
            extract_chat_content(gen).as_deref(),
            Some("SIT|Descansando")
        );
    }

    #[tokio::test]
    async fn initializes_and_queries_mock_ollama_server() {
        let app = Router::new()
            .route(
                "/api/tags",
                get(|| async { Json(json!({ "models": [{ "name": "qwen2.5:0.5b" }] })) }),
            )
            .route(
                "/api/generate",
                post(|| async { Json(json!({ "response": "" })) }),
            )
            .route(
                "/api/chat",
                post(|| async {
                    Json(json!({
                        "message": { "role": "assistant", "content": "JUMP|Teste OK!" }
                    }))
                }),
            );

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let cfg = AiConfig {
            ollama_url: format!("http://{addr}"),
            model: "qwen2.5:0.5b".to_string(),
            ..AiConfig::default()
        };
        let mgr = OllamaManager::new(cfg);

        let init = mgr.initialize().await;
        assert!(init.is_ok(), "unexpected init result: {init:?}");
        assert!(mgr.is_ready());
        assert!(!mgr.is_started_by_shimeji());

        let reply = mgr.ask("sys", "user").await.unwrap();
        assert_eq!(reply, "JUMP|Teste OK!");

        server_task.abort();
    }

    #[tokio::test]
    async fn reports_model_not_found_auto_fallback_and_disabled() {
        // 1. Empty models list -> ModelNotFound
        let empty_app =
            Router::new().route("/api/tags", get(|| async { Json(json!({ "models": [] })) }));
        let empty_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let empty_addr = empty_listener.local_addr().unwrap();
        let empty_task = tokio::spawn(async move {
            let _ = axum::serve(empty_listener, empty_app).await;
        });

        let missing_cfg = AiConfig {
            ollama_url: format!("http://{empty_addr}"),
            model: "qwen2.5:0.5b".to_string(),
            ..AiConfig::default()
        };
        let mgr = OllamaManager::new(missing_cfg);
        assert_eq!(mgr.initialize().await.status, OllamaStatus::ModelNotFound);
        empty_task.abort();

        // 2. Installed alternative model -> smart fallback selects it automatically
        let alt_app = Router::new()
            .route(
                "/api/tags",
                get(|| async { Json(json!({ "models": [{ "name": "other:1b" }] })) }),
            )
            .route(
                "/api/generate",
                post(|| async { Json(json!({ "done": true })) }),
            );
        let alt_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let alt_addr = alt_listener.local_addr().unwrap();
        let alt_task = tokio::spawn(async move {
            let _ = axum::serve(alt_listener, alt_app).await;
        });

        let alt_cfg = AiConfig {
            ollama_url: format!("http://{alt_addr}"),
            model: "qwen2.5:0.5b".to_string(),
            ..AiConfig::default()
        };
        let mgr_alt = OllamaManager::new(alt_cfg);
        assert_eq!(mgr_alt.initialize().await.status, OllamaStatus::Ok);
        assert_eq!(mgr_alt.active_model(), "other:1b");
        alt_task.abort();

        // 3. Disabled config -> Disabled
        let disabled_cfg = AiConfig {
            enabled: false,
            ..AiConfig::default()
        };
        let mgr_off = OllamaManager::new(disabled_cfg);
        assert_eq!(mgr_off.initialize().await.status, OllamaStatus::Disabled);
    }
}
