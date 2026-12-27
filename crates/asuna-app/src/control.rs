//! Loopback control HTTP server (`127.0.0.1:0`) and Studio subprocess launcher.

use std::path::Path;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};

use asuna_ui::{StudioCommand, StudioMode, StudioSnapshot};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use axum::Router;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tracing::{info, warn};

#[derive(Clone)]
struct ControlState {
    snapshot: Arc<Mutex<StudioSnapshot>>,
    cmd_tx: mpsc::UnboundedSender<StudioCommand>,
}

/// Loopback-only HTTP server enabling live telemetry & hot-reload with the `egui` Studio process.
pub struct ControlServer {
    port: u16,
    snapshot: Arc<Mutex<StudioSnapshot>>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

impl ControlServer {
    /// Binds on `127.0.0.1:0` and returns the running server plus the command receiver.
    pub async fn start() -> std::io::Result<(Self, mpsc::UnboundedReceiver<StudioCommand>)> {
        let tcp = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = tcp.local_addr()?.port();
        let snapshot = Arc::new(Mutex::new(StudioSnapshot::default()));
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let state = ControlState {
            snapshot: Arc::clone(&snapshot),
            cmd_tx,
        };

        let app = Router::new()
            .route("/state", get(handle_state))
            .route("/command", post(handle_command))
            .with_state(state);

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let res = axum::serve(tcp, app)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                })
                .await;
            if let Err(err) = res {
                warn!(%err, "Control server terminated with error");
            }
        });

        info!(
            port,
            "Studio control endpoint ready at http://127.0.0.1:{port}"
        );
        Ok((
            Self {
                port,
                snapshot,
                shutdown_tx: Some(shutdown_tx),
                task: Some(task),
            },
            cmd_rx,
        ))
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn update_snapshot(&self, next: StudioSnapshot) {
        if let Ok(mut guard) = self.snapshot.lock() {
            *guard = next;
        }
    }

    pub async fn stop(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(h) = self.task.take() {
            let _ = h.await;
        }
    }
}

async fn handle_state(State(state): State<ControlState>) -> impl IntoResponse {
    let snap = state.snapshot.lock().map(|g| g.clone()).unwrap_or_default();
    (StatusCode::OK, Json(snap))
}

async fn handle_command(
    State(state): State<ControlState>,
    Json(cmd): Json<StudioCommand>,
) -> impl IntoResponse {
    let _ = state.cmd_tx.send(cmd);
    (StatusCode::OK, Json(serde_json::json!({ "ok": true })))
}

/// Manages the single spawned `egui` Studio subprocess (`panel`, `settings`, or `stats`).
#[derive(Default)]
pub struct StudioLauncher {
    child: Option<Child>,
    current_mode: Option<StudioMode>,
}

impl StudioLauncher {
    pub fn open(&mut self, mode: StudioMode, base_dir: &Path, control_port: u16) {
        // Reap finished child if any
        if let Some(ref mut ch) = self.child {
            if let Ok(None) = ch.try_wait() {
                if self.current_mode == Some(mode) {
                    return;
                }
                let _ = ch.kill();
                let _ = ch.wait();
            }
            self.child = None;
            self.current_mode = None;
        }

        let Ok(exe) = std::env::current_exe() else {
            warn!("Could not determine current executable path for Studio");
            return;
        };
        let spawned = Command::new(exe)
            .arg("--studio")
            .arg(mode.as_arg())
            .arg("--control-port")
            .arg(control_port.to_string())
            .arg("--base-dir")
            .arg(base_dir)
            .spawn();
        match spawned {
            Ok(ch) => {
                self.child = Some(ch);
                self.current_mode = Some(mode);
            }
            Err(err) => warn!(%err, "Failed to launch Studio subprocess"),
        }
    }

    pub fn close(&mut self) {
        if let Some(mut ch) = self.child.take() {
            let _ = ch.kill();
            let _ = ch.wait();
        }
        self.current_mode = None;
    }
}

impl Drop for StudioLauncher {
    fn drop(&mut self) {
        self.close();
    }
}
