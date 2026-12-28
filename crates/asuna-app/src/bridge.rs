//! Async AI and desktop integration orchestrator mirroring `ShimejiAiBridge.java`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use asuna_core::{
    parse_action_and_text, render_system_prompt, AiAction, AiConfig, AiMessages, MoodSchedule,
    TrashSafetyGuard, WeatherCondition, DEFAULT_SYSTEM_PROMPT,
};
use asuna_integrations::{
    LlmInitResult, LlmInitStatus, LlmService, LocalWebhookServer, LolGameStateTracker,
    LolLiveClient, WeatherService, WeatherSnapshot, WebhookEvent,
};
use asuna_win32::{
    trash_files_safely, ActivityEvent, MediaSessionProvider, MediaSessionTracker, NudgePlan,
    WindowActivityTracker, WindowNudgeService, WindowsFileTrashService, WindowsNativeWindowApi,
    WindowsSmtcMediaProvider,
};
use chrono::{Local, Timelike};
use rand::Rng;
use tokio::sync::mpsc;

/// Cross-thread effect emitted by background integrations to the Win32 UI loop.
#[derive(Debug, Clone)]
pub enum BridgeEffect {
    ShowBubble {
        text: String,
        duration_ms: Option<u64>,
    },
    ApplyAiReply {
        action: AiAction,
        text: Option<String>,
        duration_ms: Option<u64>,
    },
    TriggerMood {
        animation: String,
        text: String,
    },
    TriggerWeather {
        condition: WeatherCondition,
        text: String,
    },
    TriggerWindowNudge {
        plan: NudgePlan,
        speech: String,
    },
    FilesProcessed {
        eaten: Vec<PathBuf>,
        rejected_reason: Option<String>,
    },
}

/// Returns current wall-clock time in milliseconds since the Unix epoch.
pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Builds the full system prompt honoring custom `ai.system_prompt`, `{name}`, and mood tone.
pub fn effective_system_prompt_for(
    mood_tone_hint: Option<&str>,
    messages: &AiMessages,
    custom_prompt: &str,
    mascot_name: &str,
) -> String {
    let raw_base = if !custom_prompt.trim().is_empty() {
        custom_prompt.trim().to_string()
    } else {
        messages.get("AiSystemPrompt", DEFAULT_SYSTEM_PROMPT)
    };
    let base = render_system_prompt(&raw_base, mascot_name);
    match mood_tone_hint.map(str::trim).filter(|s| !s.is_empty()) {
        Some(tone) => format!("{base}\nCurrent time-of-day mood tone: {tone}."),
        None => base,
    }
}

/// Checks whether a LoL build reply mentions at least one localized build keyword.
pub fn contains_build_keyword(text: &str, messages: &AiMessages) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    let low = trimmed.to_lowercase();
    let csv = messages.get(
        "AiLolBuildKeywords",
        "anti-heal,boots,gold,resist,armor,penetr,farm,vision",
    );
    csv.split(',')
        .map(|kw| kw.trim().to_lowercase())
        .filter(|kw| !kw.is_empty())
        .any(|kw| low.contains(&kw))
}

/// Builds a friendly localized fallback bubble when AI initialization fails.
pub fn build_llm_fallback_message(init: &LlmInitResult, messages: &AiMessages) -> String {
    match init.status {
        LlmInitStatus::Disabled => messages.get(
            "AiFallbackDisabled",
            "AI mode is disabled in settings. Staying in classic mode!",
        ),
        LlmInitStatus::NoEnabledProviders => messages.get(
            "AiFallbackNoProviders",
            "No AI provider is enabled in conf/ai_providers.json. Staying in classic mode!",
        ),
        _ => messages.get(
            "AiFallbackGeneric",
            "Oops, failed to load my AI providers. Staying in classic mode for now!",
        ),
    }
}

/// Builds the AI prompt after eating dropped files.
pub fn build_eat_prompt(eaten: &[PathBuf]) -> String {
    let count = eaten.len();
    let first_name = eaten
        .first()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    format!("Event: Ate trash file | Name: {first_name} | Count: {count} | Format: ACTION|PHRASE")
}

/// Builds the localized offline fallback bubble after moving files to the Recycle Bin.
pub fn build_eat_fallback_message(eaten: &[PathBuf], messages: &AiMessages) -> String {
    let count = eaten.len();
    let first_name = eaten
        .first()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    if count <= 1 {
        messages.format(
            "AiDropEatenSingle",
            "Chomp! Sent '{0}' straight to the Recycle Bin!",
            &[first_name],
        )
    } else {
        let count_s = count.to_string();
        messages.format(
            "AiDropEatenMultiple",
            "Chomp! Sent {0} files ('{1}' and more) straight to the Recycle Bin!",
            &[&count_s, first_name],
        )
    }
}

/// Builds the AI prompt for a local Git/build webhook event.
pub fn build_webhook_prompt(event: &WebhookEvent) -> String {
    let msg_part = if event.message.is_empty() {
        "-"
    } else {
        &event.message
    };
    format!(
        "Dev Event: {} | Repo: {} | Status: {} | Msg: {msg_part} | Format: ACTION|PHRASE",
        event.event_type, event.repo, event.status
    )
}

/// Picks a fitting default animation for a webhook event when offline or unformatted.
pub fn resolve_default_webhook_action(event: &WebhookEvent) -> AiAction {
    if event.is_failure() {
        return AiAction::Sit;
    }
    match event.event_type.as_str() {
        "git_commit" => AiAction::Jump,
        "git_push" => AiAction::Run,
        t if t.starts_with("build") || t.starts_with("test") => AiAction::Jump,
        _ => AiAction::Wave,
    }
}

/// Builds the localized offline fallback message for a webhook event.
pub fn build_webhook_fallback_message(event: &WebhookEvent, messages: &AiMessages) -> String {
    let short_msg = if event.message.chars().count() > 60 {
        let head: String = event.message.chars().take(57).collect();
        format!("{}...", head.trim())
    } else {
        event.message.clone()
    };

    if event.is_failure() {
        if short_msg.is_empty() {
            messages.format(
                "AiWebhookFailGeneric",
                "Ouch, '{0}' broke! Time to hunt that bug!",
                &[&event.repo],
            )
        } else {
            messages.format(
                "AiWebhookFailWithMsg",
                "Ouch, '{0}' broke: {1}",
                &[&event.repo, &short_msg],
            )
        }
    } else if event.event_type == "git_commit" {
        if short_msg.is_empty() {
            messages.format(
                "AiWebhookCommitGeneric",
                "Nice! New commit in '{0}'!",
                &[&event.repo],
            )
        } else {
            messages.format(
                "AiWebhookCommitWithMsg",
                "Nice! Commit in '{0}': {1}",
                &[&event.repo, &short_msg],
            )
        }
    } else if event.event_type == "git_push" {
        messages.format(
            "AiWebhookPush",
            "Pushed '{0}'! Fingers crossed for CI~",
            &[&event.repo],
        )
    } else if event.event_type.starts_with("build") || event.event_type.starts_with("test") {
        messages.format(
            "AiWebhookBuildSuccess",
            "Green build in '{0}'! Awesome job!",
            &[&event.repo],
        )
    } else if short_msg.is_empty() {
        messages.format(
            "AiWebhookGeneric",
            "Event '{0}' in '{1}' received!",
            &[&event.event_type, &event.repo],
        )
    } else {
        messages.format(
            "AiWebhookGenericWithMsg",
            "{0}: {1}",
            &[&event.repo, &short_msg],
        )
    }
}

/// Builds the AI prompt for a weather update.
pub fn build_weather_prompt(snapshot: &WeatherSnapshot) -> String {
    format!(
        "Event: Weather | Condition: {:?} | Temperature: {}C | Format: ACTION|PHRASE",
        snapshot.condition,
        snapshot.rounded_temp_c()
    )
}

/// Builds the localized offline fallback bubble for a weather snapshot.
pub fn build_weather_fallback_message(snapshot: &WeatherSnapshot, messages: &AiMessages) -> String {
    let temp = snapshot.rounded_temp_c().to_string();
    match snapshot.condition {
        WeatherCondition::Rain => messages.format(
            "AiWeatherOfflineRain",
            "It is raining outside ({0}C), glad I live inside your monitor!",
            &[&temp],
        ),
        WeatherCondition::Heat => messages.format(
            "AiWeatherOfflineHeat",
            "So hot ({0}C)! Stay hydrated out there!",
            &[&temp],
        ),
        WeatherCondition::Cold => messages.format(
            "AiWeatherOfflineCold",
            "So chilly ({0}C)! Cozy blanket weather~",
            &[&temp],
        ),
        WeatherCondition::MildSun => messages.format(
            "AiWeatherOfflineMildSun",
            "Lovely weather ({0}C) outside! Enjoy your day~",
            &[&temp],
        ),
    }
}

/// Live telemetry summary shared with the `egui` Studio Stats tab.
#[derive(Debug, Clone, Default)]
pub struct BridgeStatusSnapshot {
    pub ollama_status: String,
    pub ollama_detail: String,
    pub lol_in_game: bool,
    pub webhook_port: u16,
    pub last_weather: String,
    pub last_media: String,
    pub recent_logs: Vec<String>,
}

/// Shared handle allowing the Win32 UI loop to trigger background actions and shut down cleanly.
#[derive(Clone)]
pub struct BridgeHandle {
    config: Arc<AiConfig>,
    messages: Arc<AiMessages>,
    llm: Arc<LlmService>,
    live_config: Arc<Mutex<Arc<AiConfig>>>,
    live_messages: Arc<Mutex<Arc<AiMessages>>>,
    live_llm: Arc<Mutex<Arc<LlmService>>>,
    live_mascot_name: Arc<Mutex<String>>,
    mood: Arc<Mutex<MoodSchedule>>,
    trash_guard: Arc<TrashSafetyGuard>,
    tx: mpsc::UnboundedSender<BridgeEffect>,
    rt: tokio::runtime::Handle,
    ai_ready: Arc<AtomicBool>,
    in_lol_game: Arc<AtomicBool>,
    request_in_flight: Arc<AtomicBool>,
    shutdown_flag: Arc<AtomicBool>,
    last_ai_call_ms: Arc<AtomicU64>,
    last_webhook_ms: Arc<AtomicU64>,
    status: Arc<Mutex<BridgeStatusSnapshot>>,
}

impl BridgeHandle {
    fn cur_config(&self) -> Arc<AiConfig> {
        self.live_config
            .lock()
            .map(|g| Arc::clone(&g))
            .unwrap_or_else(|_| Arc::clone(&self.config))
    }

    fn cur_messages(&self) -> Arc<AiMessages> {
        self.live_messages
            .lock()
            .map(|g| Arc::clone(&g))
            .unwrap_or_else(|_| Arc::clone(&self.messages))
    }

    fn cur_llm(&self) -> Arc<LlmService> {
        self.live_llm
            .lock()
            .map(|g| Arc::clone(&g))
            .unwrap_or_else(|_| Arc::clone(&self.llm))
    }

    fn cur_mascot_name(&self) -> String {
        self.live_mascot_name
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| "Asuna".into())
    }

    /// Hot-reloads AI config, localized messages, mascot persona name, and LLM provider pool.
    pub fn reload_config(
        &self,
        new_config: Arc<AiConfig>,
        new_messages: Arc<AiMessages>,
        mascot_name: String,
    ) {
        let old_cfg = self.cur_config();
        let llm_changed = old_cfg.enabled != new_config.enabled
            || old_cfg.ai_providers != new_config.ai_providers
            || old_cfg.ai_timeout_seconds != new_config.ai_timeout_seconds
            || old_cfg.ai_max_tokens != new_config.ai_max_tokens
            || (old_cfg.ai_temperature - new_config.ai_temperature).abs() > f32::EPSILON
            || old_cfg.ollama_url != new_config.ollama_url
            || old_cfg.model != new_config.model
            || old_cfg.num_ctx != new_config.num_ctx
            || old_cfg.num_predict != new_config.num_predict
            || old_cfg.num_thread != new_config.num_thread
            || old_cfg.keep_alive != new_config.keep_alive;

        if let Ok(mut g) = self.live_config.lock() {
            *g = Arc::clone(&new_config);
        }
        if let Ok(mut g) = self.live_messages.lock() {
            *g = Arc::clone(&new_messages);
        }
        if let Ok(mut g) = self.live_mascot_name.lock() {
            *g = mascot_name;
        }
        if let Ok(mut mood) = self.mood.lock() {
            mood.reload_from_disk(&new_messages);
        }
        if llm_changed {
            let next_llm = Arc::new(LlmService::new((*new_config).clone()));
            if let Ok(mut g) = self.live_llm.lock() {
                let prev = std::mem::replace(&mut *g, next_llm);
                prev.shutdown();
            }
            self.reconnect_ollama();
        }
    }

    /// Returns a snapshot of current AI & integration telemetry.
    pub fn status_snapshot(&self) -> BridgeStatusSnapshot {
        let mut snap = self.status.lock().map(|g| g.clone()).unwrap_or_default();
        snap.lol_in_game = self.is_in_lol_game();
        snap
    }

    fn record_log(&self, entry: impl Into<String>) {
        if let Ok(mut st) = self.status.lock() {
            st.recent_logs.push(entry.into());
            if st.recent_logs.len() > 25 {
                let drop_n = st.recent_logs.len() - 25;
                st.recent_logs.drain(0..drop_n);
            }
        }
    }

    /// Returns `true` when the user is currently in a live League of Legends match.
    pub fn is_in_lol_game(&self) -> bool {
        self.in_lol_game.load(Ordering::SeqCst)
    }

    /// Re-checks Ollama connectivity and reloads the mood schedule from disk.
    pub fn reconnect_ollama(&self) {
        let msgs = self.cur_messages();
        if let Ok(mut mood) = self.mood.lock() {
            mood.reload_from_disk(&msgs);
        }
        let this = self.clone();
        self.rt.spawn(async move {
            this.init_ollama_once().await;
        });
    }

    /// Manually queries Riot's Live Client Data API and evaluates the current build.
    pub fn evaluate_lol_now(&self) {
        let this = self.clone();
        self.rt.spawn(async move {
            let cfg = this.cur_config();
            let msgs = this.cur_messages();
            let client = LolLiveClient::from_config(&cfg);
            let Some(json) = client.fetch_all_game_data_json().await else {
                let _ = this.tx.send(BridgeEffect::ShowBubble {
                    text: msgs.get(
                        "AiLolNotInMatch",
                        "You are not in a LoL match right now! Jump into one and I will review your build~",
                    ),
                    duration_ms: Some(6000),
                });
                return;
            };
            let Some(eval) = LolGameStateTracker::evaluate_match_and_build(&json, &msgs) else {
                let _ = this.tx.send(BridgeEffect::ShowBubble {
                    text: msgs.get(
                        "AiLolReadError",
                        "Could not read match data right now. Try again in a few seconds!",
                    ),
                    duration_ms: Some(6000),
                });
                return;
            };
            let short_fallback = msgs.format(
                "AiLolBuildShortFallback",
                "{0} ({1}/{2}/{3}, {4}g): {5}!",
                &[
                    &eval.champion_name,
                    &eval.kills.to_string(),
                    &eval.deaths.to_string(),
                    &eval.assists.to_string(),
                    &eval.current_gold.to_string(),
                    &eval.recommendation,
                ],
            );
            if !this.ai_ready.load(Ordering::SeqCst) {
                let _ = this.tx.send(BridgeEffect::ApplyAiReply {
                    action: AiAction::Sit,
                    text: Some(eval.offline_summary),
                    duration_ms: Some(9000),
                });
                return;
            }
            let llm = this.cur_llm();
            let tone = this
                .mood
                .lock()
                .ok()
                .map(|m| m.current_tone_hint().to_string());
            let sys = effective_system_prompt_for(
                tone.as_deref(),
                &msgs,
                &cfg.system_prompt,
                &this.cur_mascot_name(),
            );
            match llm.ask(&sys, &eval.prompt_line).await {
                Ok(reply) => {
                    let parsed = parse_action_and_text(Some(&reply.content), &msgs);
                    this.record_log(format!(
                        "[{} / {}] LoL: {}",
                        reply.provider_name, reply.model, parsed.text
                    ));
                    let final_text = if contains_build_keyword(&parsed.text, &msgs) {
                        parsed.text
                    } else {
                        short_fallback
                    };
                    let _ = this.tx.send(BridgeEffect::ApplyAiReply {
                        action: parsed.action,
                        text: Some(final_text),
                        duration_ms: Some(9000),
                    });
                }
                Err(_) => {
                    let _ = this.tx.send(BridgeEffect::ApplyAiReply {
                        action: AiAction::Sit,
                        text: Some(eval.offline_summary),
                        duration_ms: Some(9000),
                    });
                }
            }
        });
    }

    /// Validates and moves dropped files to the Recycle Bin off the UI thread.
    pub fn process_dropped_files(&self, files: Vec<PathBuf>) {
        if files.is_empty() {
            return;
        }
        let this = self.clone();
        self.rt.spawn(async move {
            let guard = Arc::clone(&this.trash_guard);
            let messages = Arc::clone(&this.messages);
            let files_copy = files.clone();
            let outcome = tokio::task::spawn_blocking(move || {
                trash_files_safely(
                    &files_copy,
                    &guard,
                    &WindowsFileTrashService::new(),
                    &messages,
                )
            })
            .await;

            let Ok(outcome) = outcome else {
                return;
            };

            if !outcome.rejected.is_empty() {
                let reason = outcome
                    .reject_reason
                    .unwrap_or_else(|| this.messages.get("AiSafetyInvalidPath", "invalid path"));
                let _ = this.tx.send(BridgeEffect::FilesProcessed {
                    eaten: Vec::new(),
                    rejected_reason: Some(reason),
                });
                return;
            }

            let eaten = outcome.eaten.clone();
            let failed = outcome.failed.clone();
            let _ = this.tx.send(BridgeEffect::FilesProcessed {
                eaten: eaten.clone(),
                rejected_reason: None,
            });

            if eaten.is_empty() {
                let fail_name = failed
                    .first()
                    .and_then(|(p, _)| p.file_name())
                    .and_then(|n| n.to_str())
                    .map(|s| format!("'{s}'"))
                    .unwrap_or_else(|| {
                        this.messages
                            .get("AiDropFailedGenericName", "that file")
                    });
                let msg = this.messages.format(
                    "AiDropFailed",
                    "I tried eating {0}, but it could not be moved to the Recycle Bin (it may be in use).",
                    &[&fail_name],
                );
                let _ = this.tx.send(BridgeEffect::ShowBubble {
                    text: msg,
                    duration_ms: Some(7000),
                });
                return;
            }

            let fallback = build_eat_fallback_message(&eaten, &this.messages);
            let prompt = build_eat_prompt(&eaten);
            if this.ai_ready.load(Ordering::SeqCst) {
                this.query_ai_and_emit(prompt, true, 0, None, Some(fallback), Some(7000))
                    .await;
            } else {
                let _ = this.tx.send(BridgeEffect::ShowBubble {
                    text: fallback,
                    duration_ms: Some(7000),
                });
            }
        });
    }

    /// Signals background loops to stop and shuts down any Shimeji-owned local AI server.
    pub fn shutdown(&self) {
        self.shutdown_flag.store(true, Ordering::SeqCst);
        self.cur_llm().shutdown();
    }

    async fn init_ollama_once(&self) {
        let llm = self.cur_llm();
        let msgs = self.cur_messages();
        let init = llm.initialize().await;
        if let Ok(mut st) = self.status.lock() {
            st.ollama_status = match (&init.active_provider, &init.active_model) {
                (Some(p), Some(m)) => format!("{p} ({m})"),
                _ => format!("{:?}", init.status),
            };
            st.ollama_detail = init.detail.clone();
        }
        if init.is_ok() {
            let label = match (&init.active_provider, &init.active_model) {
                (Some(p), Some(m)) => format!("{p}: {m}"),
                _ => llm.active_model(),
            };
            self.ai_ready.store(true, Ordering::SeqCst);
            self.record_log(msgs.format("AiLogReady", "AI ready: {0}", &[&label]));
            let _ = self.tx.send(BridgeEffect::ShowBubble {
                text: msgs.format(
                    "AiGreetingOnline",
                    "AI brain online ({0})! Keeping an eye on you~",
                    &[&label],
                ),
                duration_ms: Some(5000),
            });
        } else {
            self.ai_ready.store(false, Ordering::SeqCst);
            self.record_log(msgs.format(
                "AiLogUnavailable",
                "AI unavailable: {0} ({1})",
                &[&format!("{:?}", init.status), &init.detail],
            ));
            let fallback = build_llm_fallback_message(&init, &msgs);
            let _ = self.tx.send(BridgeEffect::ShowBubble {
                text: fallback,
                duration_ms: Some(6500),
            });
        }
    }

    async fn query_ai_and_emit(
        &self,
        prompt: String,
        manual: bool,
        cooldown_secs: i32,
        fallback_action: Option<AiAction>,
        fallback_text: Option<String>,
        duration_ms: Option<u64>,
    ) -> bool {
        let now = now_epoch_ms();
        if !manual {
            let cd_ms = (cooldown_secs.max(0) as u64) * 1000;
            let prev = self.last_ai_call_ms.load(Ordering::SeqCst);
            if prev > 0 && now.saturating_sub(prev) < cd_ms {
                return false;
            }
        }
        if !self.ai_ready.load(Ordering::SeqCst) {
            if let Some(text) = fallback_text {
                if let Some(action) = fallback_action {
                    let _ = self.tx.send(BridgeEffect::ApplyAiReply {
                        action,
                        text: Some(text),
                        duration_ms,
                    });
                } else {
                    let _ = self.tx.send(BridgeEffect::ShowBubble { text, duration_ms });
                }
            }
            return false;
        }
        if self
            .request_in_flight
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }
        self.last_ai_call_ms.store(now, Ordering::SeqCst);

        let cfg = self.cur_config();
        let msgs = self.cur_messages();
        let tone = self
            .mood
            .lock()
            .ok()
            .map(|m| m.current_tone_hint().to_string());
        let sys_prompt = effective_system_prompt_for(
            tone.as_deref(),
            &msgs,
            &cfg.system_prompt,
            &self.cur_mascot_name(),
        );
        let llm = self.cur_llm();
        let reply_opt = llm
            .ask_with_fallback(&sys_prompt, &prompt, true, None)
            .await;
        self.request_in_flight.store(false, Ordering::SeqCst);

        if let Some(reply) = reply_opt {
            if reply.from_fallback {
                let text = fallback_text.unwrap_or_else(|| {
                    let raw = llm.next_local_fallback_phrase_localized(&msgs);
                    parse_action_and_text(Some(&raw), &msgs).text
                });
                self.record_log(format!("[local-fallback] {text}"));
                if let Some(act) = fallback_action {
                    let _ = self.tx.send(BridgeEffect::ApplyAiReply {
                        action: act,
                        text: Some(text),
                        duration_ms,
                    });
                } else {
                    let _ = self.tx.send(BridgeEffect::ShowBubble { text, duration_ms });
                }
            } else {
                let parsed = parse_action_and_text(Some(&reply.content), &msgs);
                let act = if parsed.valid_format {
                    parsed.action
                } else {
                    fallback_action.unwrap_or(parsed.action)
                };
                let text = if parsed.text.trim().is_empty() {
                    fallback_text
                } else {
                    Some(parsed.text)
                };
                if let Ok(mut st) = self.status.lock() {
                    st.ollama_status = format!("{} ({})", reply.provider_name, reply.model);
                }
                if let Some(ref t) = text {
                    self.record_log(format!("[{} / {}] {t}", reply.provider_name, reply.model));
                }
                let _ = self.tx.send(BridgeEffect::ApplyAiReply {
                    action: act,
                    text,
                    duration_ms,
                });
            }
        }
        true
    }
}

/// Starts all background Tokio integration tasks and returns `(BridgeHandle, effect_rx)`.
pub fn start_background_services(
    config: Arc<AiConfig>,
    messages: Arc<AiMessages>,
    trash_guard: Arc<TrashSafetyGuard>,
    rt: tokio::runtime::Handle,
) -> (BridgeHandle, mpsc::UnboundedReceiver<BridgeEffect>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let llm = Arc::new(LlmService::new((*config).clone()));
    let mood = Arc::new(Mutex::new(MoodSchedule::load(
        PathBuf::from(&config.mood_schedule_file),
        config.mood_schedule_enabled,
        &messages,
    )));

    let handle = BridgeHandle {
        config: Arc::clone(&config),
        messages: Arc::clone(&messages),
        llm: Arc::clone(&llm),
        live_config: Arc::new(Mutex::new(Arc::clone(&config))),
        live_messages: Arc::new(Mutex::new(Arc::clone(&messages))),
        live_llm: Arc::new(Mutex::new(llm)),
        live_mascot_name: Arc::new(Mutex::new("Asuna".into())),
        mood,
        trash_guard,
        tx,
        rt: rt.clone(),
        ai_ready: Arc::new(AtomicBool::new(false)),
        in_lol_game: Arc::new(AtomicBool::new(false)),
        request_in_flight: Arc::new(AtomicBool::new(false)),
        shutdown_flag: Arc::new(AtomicBool::new(false)),
        last_ai_call_ms: Arc::new(AtomicU64::new(0)),
        last_webhook_ms: Arc::new(AtomicU64::new(0)),
        status: Arc::new(Mutex::new(BridgeStatusSnapshot {
            ollama_status: messages.get("AiStatusInitializing", "Initializing..."),
            ollama_detail: String::new(),
            lol_in_game: false,
            webhook_port: if config.webhook_enabled {
                config.webhook_port
            } else {
                0
            },
            last_weather: "-".into(),
            last_media: "-".into(),
            recent_logs: Vec::new(),
        })),
    };

    // 1. Ollama startup
    let h_init = handle.clone();
    rt.spawn(async move {
        h_init.init_ollama_once().await;
    });

    // 2. Active window tracker & window nudge milestones
    let h_win = handle.clone();
    rt.spawn(async move {
        let mut tracker = WindowActivityTracker::from_config(&h_win.config);
        let api = WindowsNativeWindowApi::new();
        let nudge_svc = WindowNudgeService::new(WindowsNativeWindowApi::new());
        let interval = Duration::from_secs(h_win.config.monitor_interval_seconds.max(2) as u64);

        while !h_win.shutdown_flag.load(Ordering::SeqCst) {
            tokio::time::sleep(interval).await;
            if h_win.shutdown_flag.load(Ordering::SeqCst) {
                break;
            }
            let paused = h_win.in_lol_game.load(Ordering::SeqCst);
            tracker.set_paused(paused);
            if paused {
                continue;
            }
            let events = tracker.poll_once(&api, now_epoch_ms());
            for ev in events {
                match ev {
                    ActivityEvent::Milestone {
                        snapshot,
                        milestone_minutes,
                    } => {
                        if h_win.config.window_nudge_enabled {
                            if let Some(plan) = nudge_svc.plan_foreground_nudge() {
                                let mins_s = milestone_minutes.to_string();
                                let speech = h_win.messages.format(
                                    "AiWindowNudgeBreak",
                                    "Hey, take a quick break! You have been in {1} for {0} minutes straight!",
                                    &[&mins_s, &snapshot.app_name],
                                );
                                let _ = h_win
                                    .tx
                                    .send(BridgeEffect::TriggerWindowNudge { plan, speech });
                            }
                        }
                        if h_win.ai_ready.load(Ordering::SeqCst) {
                            let prompt = format!(
                                "Event: user has been in {} for {milestone_minutes} minutes straight | Format: ACTION|PHRASE",
                                snapshot.app_name
                            );
                            h_win
                                .query_ai_and_emit(
                                    prompt,
                                    false,
                                    h_win.config.cooldown_seconds,
                                    None,
                                    None,
                                    None,
                                )
                                .await;
                        }
                    }
                    ActivityEvent::ContextSwitch {
                        from_app,
                        from_category,
                        to_snapshot,
                    } => {
                        if h_win.ai_ready.load(Ordering::SeqCst) {
                            let prompt = format!(
                                "Event: switched from {from_app} ({}) to {} ({}) | Format: ACTION|PHRASE",
                                from_category.as_str(),
                                to_snapshot.app_name,
                                to_snapshot.category.as_str()
                            );
                            h_win
                                .query_ai_and_emit(
                                    prompt,
                                    false,
                                    h_win.config.cooldown_seconds,
                                    None,
                                    None,
                                    None,
                                )
                                .await;
                        }
                    }
                    ActivityEvent::NewAppOpened { app_name, category } => {
                        if h_win.ai_ready.load(Ordering::SeqCst) {
                            let styles = [
                                h_win.messages.get("AiAppStyleJoke", "short joke"),
                                h_win
                                    .messages
                                    .get("AiAppStyleFunFact", "interesting fun fact"),
                                h_win
                                    .messages
                                    .get("AiAppStyleRandom", "random fun comment"),
                            ];
                            let idx = rand::thread_rng().gen_range(0..styles.len());
                            let prompt = format!(
                                "App opened: {app_name} ({}) | Style: {} about {app_name} | Format: ACTION|PHRASE",
                                category.as_str(),
                                styles[idx]
                            );
                            h_win
                                .query_ai_and_emit(
                                    prompt,
                                    false,
                                    h_win.config.new_app_cooldown_seconds,
                                    None,
                                    None,
                                    None,
                                )
                                .await;
                        }
                    }
                }
            }
        }
    });

    // 3. League of Legends Live Client Data
    if config.lol_enabled {
        let h_lol = handle.clone();
        rt.spawn(async move {
            let client = LolLiveClient::from_config(&h_lol.config);
            let mut tracker = LolGameStateTracker::new();
            let interval =
                Duration::from_secs(h_lol.config.lol_poll_interval_seconds.max(5) as u64);

            while !h_lol.shutdown_flag.load(Ordering::SeqCst) {
                tokio::time::sleep(interval).await;
                if h_lol.shutdown_flag.load(Ordering::SeqCst) {
                    break;
                }
                match client.fetch_all_game_data_json().await {
                    None => {
                        tracker.on_poll_missed();
                        h_lol
                            .in_lol_game
                            .store(tracker.is_in_game(), Ordering::SeqCst);
                    }
                    Some(json) => {
                        h_lol.in_lol_game.store(true, Ordering::SeqCst);
                        if let Some(ev) = tracker.update_from_json(Some(&json), &h_lol.messages) {
                            if h_lol.ai_ready.load(Ordering::SeqCst) {
                                h_lol
                                    .query_ai_and_emit(
                                        ev.prompt_line,
                                        false,
                                        h_lol.config.lol_cooldown_seconds,
                                        None,
                                        None,
                                        None,
                                    )
                                    .await;
                            }
                        }
                    }
                }
            }
        });
    }

    // 4. Native WinRT SMTC Media Tracker (no PowerShell worker!)
    if config.media_enabled {
        let h_media = handle.clone();
        rt.spawn(async move {
            struct BlockingSmtc;
            impl MediaSessionProvider for BlockingSmtc {
                fn fetch_current_media(&self) -> asuna_win32::MediaInfo {
                    WindowsSmtcMediaProvider::new().fetch_current_media()
                }
            }

            let mut tracker = MediaSessionTracker::new(BlockingSmtc);
            let interval =
                Duration::from_secs(h_media.config.media_poll_interval_seconds.max(5) as u64);

            while !h_media.shutdown_flag.load(Ordering::SeqCst) {
                tokio::time::sleep(interval).await;
                if h_media.shutdown_flag.load(Ordering::SeqCst) {
                    break;
                }
                if h_media.in_lol_game.load(Ordering::SeqCst) {
                    continue;
                }
                let next_res = tokio::task::spawn_blocking(move || {
                    let hit = tracker.poll_once();
                    (tracker, hit)
                })
                .await;
                let Ok((t_back, hit)) = next_res else {
                    break;
                };
                tracker = t_back;

                if let Some(info) = hit {
                    let artist = if info.artist.is_empty() {
                        h_media.messages.get("AiMediaUnknownArtist", "Unknown")
                    } else {
                        info.artist
                    };
                    let title = if info.title.is_empty() {
                        h_media.messages.get("AiMediaUntitledTrack", "Untitled")
                    } else {
                        info.title
                    };
                    if let Ok(mut st) = h_media.status.lock() {
                        st.last_media = format!("{artist} - {title}");
                    }
                    let prompt = format!(
                        "Event: Music playing | Artist: {artist} | Track: {title} | Format: ACTION|PHRASE"
                    );
                    let fallback = h_media.messages.format(
                        "AiMediaOfflineFallback",
                        "That one is a banger! ({0} - {1})",
                        &[&artist, &title],
                    );
                    h_media
                        .query_ai_and_emit(
                            prompt,
                            false,
                            h_media.config.cooldown_seconds,
                            Some(AiAction::Dance),
                            Some(fallback),
                            None,
                        )
                        .await;
                }
            }
        });
    }

    // 5. Localhost webhook server
    if config.webhook_enabled {
        let h_wh = handle.clone();
        rt.spawn(async move {
            let h_cb = h_wh.clone();
            let server = match LocalWebhookServer::start(
                h_wh.config.webhook_port,
                Arc::new(move |event: WebhookEvent| {
                    if h_cb.in_lol_game.load(Ordering::SeqCst) {
                        return false;
                    }
                    let now = now_epoch_ms();
                    let cd_ms = (h_cb.config.webhook_cooldown_seconds.max(0) as u64) * 1000;
                    let prev = h_cb.last_webhook_ms.load(Ordering::SeqCst);
                    if cd_ms > 0 && prev > 0 && now.saturating_sub(prev) < cd_ms {
                        return false;
                    }
                    h_cb.last_webhook_ms.store(now, Ordering::SeqCst);

                    let default_action = resolve_default_webhook_action(&event);
                    let fallback = build_webhook_fallback_message(&event, &h_cb.messages);
                    let prompt = build_webhook_prompt(&event);
                    let h_task = h_cb.clone();
                    h_cb.rt.spawn(async move {
                        h_task
                            .query_ai_and_emit(
                                prompt,
                                true,
                                0,
                                Some(default_action),
                                Some(fallback),
                                Some(7000),
                            )
                            .await;
                    });
                    true
                }),
            )
            .await
            {
                Ok(s) => s,
                Err(err) => {
                    tracing::debug!(%err, "Local webhook server skipped (port unavailable)");
                    return;
                }
            };

            while !h_wh.shutdown_flag.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            server.stop().await;
        });
    }

    // 6. Mood schedule (with mtime hot-reload)
    if config.mood_schedule_enabled {
        let h_mood = handle.clone();
        rt.spawn(async move {
            while !h_mood.shutdown_flag.load(Ordering::SeqCst) {
                let transition = {
                    let mut guard = match h_mood.mood.lock() {
                        Ok(g) => g,
                        Err(_) => break,
                    };
                    guard.reload_if_modified(&h_mood.messages);
                    guard.check_hour(Local::now().hour() as u8)
                };
                if let Some(tr) = transition {
                    if !h_mood.in_lol_game.load(Ordering::SeqCst) {
                        let fallback = if tr.current.fallback_messages.is_empty() {
                            String::new()
                        } else {
                            let idx = rand::thread_rng().gen_range(0..tr.current.fallback_messages.len());
                            tr.current.fallback_messages[idx].clone()
                        };
                        let _ = h_mood.tx.send(BridgeEffect::TriggerMood {
                            animation: tr.current.default_animation.clone(),
                            text: if h_mood.ai_ready.load(Ordering::SeqCst) {
                                String::new()
                            } else {
                                fallback.clone()
                            },
                        });
                        if h_mood.ai_ready.load(Ordering::SeqCst) {
                            let prompt = format!(
                                "Event: Time mood transition | Mood: {} | Tone: {} | Format: ACTION|PHRASE",
                                tr.current.name, tr.current.ollama_tone_hint
                            );
                            h_mood
                                .query_ai_and_emit(
                                    prompt,
                                    false,
                                    0,
                                    None,
                                    Some(fallback),
                                    Some(7500),
                                )
                                .await;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
        });
    }

    // 7. Open-Meteo weather polling
    if config.weather_enabled {
        let h_weather = handle.clone();
        rt.spawn(async move {
            let mut svc = WeatherService::from_config(&h_weather.config);
            let interval = Duration::from_secs(
                (h_weather.config.weather_poll_interval_minutes.max(5) as u64) * 60,
            );
            while !h_weather.shutdown_flag.load(Ordering::SeqCst) {
                if let Some(snap) = svc.poll_once().await {
                    if let Ok(mut st) = h_weather.status.lock() {
                        st.last_weather =
                            format!("{:?} ({}°C)", snap.condition, snap.rounded_temp_c());
                    }
                    if !h_weather.in_lol_game.load(Ordering::SeqCst) {
                        let fallback = build_weather_fallback_message(&snap, &h_weather.messages);
                        let prompt = build_weather_prompt(&snap);
                        let _ = h_weather.tx.send(BridgeEffect::TriggerWeather {
                            condition: snap.condition,
                            text: fallback.clone(),
                        });
                        if h_weather.ai_ready.load(Ordering::SeqCst) {
                            h_weather
                                .query_ai_and_emit(
                                    prompt,
                                    false,
                                    h_weather.config.cooldown_seconds,
                                    None,
                                    None,
                                    Some(7500),
                                )
                                .await;
                        }
                    }
                }
                tokio::time::sleep(interval).await;
            }
        });
    }

    (handle, rx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn prompt_and_fallback_builders_match_expected_text() {
        let msgs = AiMessages::default();

        let files = vec![PathBuf::from("old.tmp")];
        assert!(build_eat_prompt(&files).contains("Ate trash file"));
        assert!(build_eat_fallback_message(&files, &msgs).contains("Recycle Bin"));

        let multi = vec![
            PathBuf::from("a.tmp"),
            PathBuf::from("b.tmp"),
            PathBuf::from("c.tmp"),
        ];
        assert!(build_eat_fallback_message(&multi, &msgs).contains("3 files"));

        let wh = WebhookEvent::new("git_commit", "asuna-rust", "fix bug", "success");
        assert_eq!(resolve_default_webhook_action(&wh), AiAction::Jump);
        assert!(build_webhook_prompt(&wh).contains("git_commit"));
        assert!(build_webhook_fallback_message(&wh, &msgs).contains("asuna-rust"));

        let wh_fail = WebhookEvent::new("build_fail", "api", "panic", "fail");
        assert_eq!(resolve_default_webhook_action(&wh_fail), AiAction::Sit);
        assert!(build_webhook_fallback_message(&wh_fail, &msgs).contains("broke"));

        let snap = WeatherSnapshot {
            condition: WeatherCondition::Rain,
            temperature_c: 20.4,
            wmo_code: 61,
            date: NaiveDate::from_ymd_opt(2026, 12, 27).unwrap(),
        };
        assert!(build_weather_prompt(&snap).contains("Rain"));
        assert!(build_weather_fallback_message(&snap, &msgs).contains("20C"));

        let init = LlmInitResult {
            status: LlmInitStatus::NoEnabledProviders,
            active_provider: None,
            active_model: None,
            detail: "none".into(),
            started_local_server: false,
        };
        assert!(!build_llm_fallback_message(&init, &msgs).is_empty());

        let disabled = LlmInitResult {
            status: LlmInitStatus::Disabled,
            active_provider: None,
            active_model: None,
            detail: "disabled".into(),
            started_local_server: false,
        };
        assert!(!build_llm_fallback_message(&disabled, &msgs).is_empty());

        let renamed =
            effective_system_prompt_for(Some("cheerful"), &msgs, "You are {name}!", "Miku");
        assert!(renamed.contains("You are Miku!"));
        assert!(renamed.contains("cheerful"));

        assert!(contains_build_keyword("Buy boots and anti-heal!", &msgs));
        assert!(!contains_build_keyword("Hello how are you?", &msgs));

        let pt_msgs = AiMessages::load_for_language(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("..")
                .as_path(),
            "pt-BR",
        );
        assert!(contains_build_keyword(
            "Compre botas e corta-cura!",
            &pt_msgs
        ));
    }
}
