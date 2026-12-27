//! Loopback-only HTTP webhook server for Git hooks and build events.
//!
//! Mirrors `LocalWebhookServer.java`, bound strictly to `127.0.0.1:<port>`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use axum::body::{to_bytes, Body};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::Router;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tracing::{info, warn};

/// Maximum accepted JSON payload size in bytes (16 KiB).
pub const MAX_BODY_BYTES: usize = 16 * 1024;
const MAX_REPO_LEN: usize = 60;
const MAX_MESSAGE_LEN: usize = 120;

/// Callback invoked for each valid incoming webhook event.
pub type WebhookListener = Arc<dyn Fn(WebhookEvent) -> bool + Send + Sync>;

/// Parsed webhook payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebhookEvent {
    pub event_type: String,
    pub repo: String,
    pub message: String,
    pub status: String,
}

impl WebhookEvent {
    /// Creates a sanitized [`WebhookEvent`] with defaults matching Java.
    pub fn new(event_type: &str, repo: &str, message: &str, status: &str) -> Self {
        let norm_type = event_type.trim().to_ascii_lowercase();
        let clean_repo = sanitize_single_line(repo, MAX_REPO_LEN);
        let repo = if clean_repo.is_empty() {
            "project".to_string()
        } else {
            clean_repo
        };
        let message = sanitize_single_line(message, MAX_MESSAGE_LEN);
        let norm_status = status.trim().to_ascii_lowercase();
        let status = if norm_status.is_empty() {
            infer_status_from_type(&norm_type).to_string()
        } else {
            norm_status
        };
        Self {
            event_type: norm_type,
            repo,
            message,
            status,
        }
    }

    /// Parses a JSON body into a [`WebhookEvent`], returning `None` if invalid or missing `type`.
    pub fn parse_json(body: &str) -> Option<Self> {
        if body.trim().is_empty() {
            return None;
        }
        let val: Value = serde_json::from_str(body).ok()?;
        let map = val.as_object()?;
        let event_type = map.get("type")?.as_str()?.trim();
        if event_type.is_empty() {
            return None;
        }
        let repo = map.get("repo").and_then(Value::as_str).unwrap_or("project");
        let message = map.get("message").and_then(Value::as_str).unwrap_or("");
        let status = map.get("status").and_then(Value::as_str).unwrap_or("");
        Some(Self::new(event_type, repo, message, status))
    }

    /// Returns `true` when the event represents a build/CI/test failure.
    pub fn is_failure(&self) -> bool {
        matches!(self.status.as_str(), "fail" | "failed" | "error" | "broken")
            || self.event_type.contains("fail")
            || self.event_type.contains("error")
            || self.event_type.contains("broken")
    }
}

fn infer_status_from_type(t: &str) -> &'static str {
    if t.contains("fail") || t.contains("error") || t.contains("broken") {
        "fail"
    } else {
        "success"
    }
}

fn sanitize_single_line(raw: &str, max_chars: usize) -> String {
    let s = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > max_chars {
        let head: String = s.chars().take(max_chars.saturating_sub(3)).collect();
        format!("{}...", head.trim())
    } else {
        s
    }
}

#[derive(Clone)]
struct AppState {
    bound_port: u16,
    listener: WebhookListener,
}

/// Running loopback HTTP webhook server.
pub struct LocalWebhookServer {
    bound_port: u16,
    running: Arc<AtomicBool>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

impl LocalWebhookServer {
    /// Binds and starts the server strictly on `127.0.0.1:<port>`.
    pub async fn start(port: u16, listener: WebhookListener) -> std::io::Result<Self> {
        let tcp = TcpListener::bind(("127.0.0.1", port)).await?;
        let bound_port = tcp.local_addr()?.port();
        let state = AppState {
            bound_port,
            listener,
        };
        let app = Router::new()
            .route("/health", any(handle_health))
            .route("/event", any(handle_event))
            .layer(DefaultBodyLimit::disable())
            .with_state(state);

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let running = Arc::new(AtomicBool::new(true));
        let running_flag = Arc::clone(&running);

        let task = tokio::spawn(async move {
            let result = axum::serve(tcp, app)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                })
                .await;
            running_flag.store(false, Ordering::SeqCst);
            if let Err(err) = result {
                warn!(%err, "Local webhook server terminated with error");
            }
        });

        info!(
            port = bound_port,
            "Local webhook active at http://127.0.0.1:{bound_port}/event"
        );
        Ok(Self {
            bound_port,
            running,
            shutdown_tx: Some(shutdown_tx),
            task: Some(task),
        })
    }

    /// Returns the actual bound TCP port (useful when started with port `0`).
    pub fn bound_port(&self) -> u16 {
        self.bound_port
    }

    /// Returns `true` while the server task is running.
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Gracefully stops the webhook server.
    pub async fn stop(mut self) {
        self.running.store(false, Ordering::SeqCst);
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.task.take() {
            let _ = handle.await;
        }
    }
}

async fn handle_health(method: Method, State(state): State<AppState>) -> Response {
    if method != Method::GET {
        return json_response(
            StatusCode::METHOD_NOT_ALLOWED,
            json!({ "ok": false, "error": "method_not_allowed" }),
        );
    }
    json_response(
        StatusCode::OK,
        json!({ "status": "ok", "port": state.bound_port }),
    )
}

async fn handle_event(method: Method, State(state): State<AppState>, body: Body) -> Response {
    if method != Method::POST {
        return json_response(
            StatusCode::METHOD_NOT_ALLOWED,
            json!({ "ok": false, "error": "method_not_allowed" }),
        );
    }
    let bytes = match to_bytes(body, MAX_BODY_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return json_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({ "ok": false, "error": "payload_too_large" }),
            );
        }
    };
    let Ok(body_str) = std::str::from_utf8(&bytes) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "invalid_json_or_missing_type" }),
        );
    };
    let Some(event) = WebhookEvent::parse_json(body_str) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "invalid_json_or_missing_type" }),
        );
    };

    let accepted = (state.listener)(event);
    json_response(StatusCode::OK, json!({ "ok": true, "accepted": accepted }))
}

fn json_response(status: StatusCode, payload: Value) -> Response {
    (
        status,
        [("content-type", "application/json; charset=UTF-8")],
        payload.to_string(),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn parses_sanitizes_and_infers_failure_status() {
        let ev = WebhookEvent::parse_json(
            r#"{"type":"BUILD_FAIL","repo":" my\napp ","message":"err\tline"}"#,
        )
        .unwrap();
        assert_eq!(ev.event_type, "build_fail");
        assert_eq!(ev.repo, "my app");
        assert_eq!(ev.message, "err line");
        assert_eq!(ev.status, "fail");
        assert!(ev.is_failure());

        assert!(WebhookEvent::parse_json(r#"{"repo":"x"}"#).is_none());
        assert!(WebhookEvent::parse_json("{invalid").is_none());
    }

    #[tokio::test]
    async fn serves_health_event_405_400_and_413_on_loopback() {
        let seen = Arc::new(Mutex::new(Vec::<WebhookEvent>::new()));
        let seen_cb = Arc::clone(&seen);
        let server = LocalWebhookServer::start(
            0,
            Arc::new(move |ev| {
                if let Ok(mut guard) = seen_cb.lock() {
                    guard.push(ev);
                }
                true
            }),
        )
        .await
        .unwrap();

        let port = server.bound_port();
        assert!(port > 0);
        assert!(server.is_running());

        let client = reqwest::Client::new();

        // Health check
        let health = client
            .get(format!("http://127.0.0.1:{port}/health"))
            .send()
            .await
            .unwrap();
        assert_eq!(health.status(), StatusCode::OK);
        let health_json: Value = health.json().await.unwrap();
        assert_eq!(health_json["status"], "ok");
        assert_eq!(health_json["port"], port);

        // Method not allowed
        let bad_method = client
            .get(format!("http://127.0.0.1:{port}/event"))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_method.status(), StatusCode::METHOD_NOT_ALLOWED);

        // Valid event
        let ok_ev = client
            .post(format!("http://127.0.0.1:{port}/event"))
            .json(&json!({ "type": "git_commit", "repo": "asuna", "message": "phase 2" }))
            .send()
            .await
            .unwrap();
        assert_eq!(ok_ev.status(), StatusCode::OK);
        let ok_json: Value = ok_ev.json().await.unwrap();
        assert_eq!(ok_json["ok"], true);
        assert_eq!(ok_json["accepted"], true);
        assert_eq!(seen.lock().unwrap().len(), 1);

        // Missing type -> 400
        let bad_json = client
            .post(format!("http://127.0.0.1:{port}/event"))
            .body(r#"{"repo":"asuna"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(bad_json.status(), StatusCode::BAD_REQUEST);

        // Oversized payload -> 413
        let too_big = "x".repeat(MAX_BODY_BYTES + 128);
        let big_resp = client
            .post(format!("http://127.0.0.1:{port}/event"))
            .body(too_big)
            .send()
            .await
            .unwrap();
        assert_eq!(big_resp.status(), StatusCode::PAYLOAD_TOO_LARGE);

        server.stop().await;
    }
}
