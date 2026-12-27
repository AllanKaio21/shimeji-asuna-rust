//! Local active-window and usage-time tracker.
//!
//! Mirrors `WindowActivityTracker.java` with deterministic sample processing for unit tests.

use std::collections::{HashMap, HashSet};

use asuna_core::{AiConfig, AiMessages};

use crate::window::NativeWindowApi;

const IGNORED_SHELL_APPS: &[&str] = &[
    "desktop",
    "explorer",
    "shimeji",
    "asuna",
    "iniciar",
    "start",
    "pesquisar",
    "search",
    "task switching",
    "alternância de tarefas",
    "alternancia de tarefas",
    "program manager",
];

/// Coarse application category used for context-switch detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppCategory {
    Work,
    Game,
    Browser,
    Chat,
    Other,
}

impl AppCategory {
    /// Lowercase category name used in prompts.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Work => "work",
            Self::Game => "game",
            Self::Browser => "browser",
            Self::Chat => "chat",
            Self::Other => "other",
        }
    }
}

/// Current active app snapshot and accumulated timings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivitySnapshot {
    pub app_name: String,
    pub category: AppCategory,
    pub continuous_seconds: u64,
    pub total_app_seconds: u64,
}

/// Events emitted by [`WindowActivityTracker`] when notable transitions occur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivityEvent {
    NewAppOpened {
        app_name: String,
        category: AppCategory,
    },
    ContextSwitch {
        from_app: String,
        from_category: AppCategory,
        to_snapshot: ActivitySnapshot,
    },
    Milestone {
        snapshot: ActivitySnapshot,
        milestone_minutes: u32,
    },
}

/// Tracks foreground application usage without invoking the AI on every poll.
#[derive(Debug, Clone)]
pub struct WindowActivityTracker {
    monitor_interval_seconds: u64,
    milestone_minutes: u32,
    context_switch_min_seconds: u64,
    app_renotify_ms: u64,

    totals_seconds: HashMap<String, u64>,
    seen_apps: HashSet<String>,
    last_app_notified_ms: HashMap<String, u64>,

    paused: bool,
    initialized: bool,

    current_app: String,
    current_category: AppCategory,
    continuous_seconds: u64,
    last_milestone_minutes: u32,

    last_stable_category: Option<AppCategory>,
    last_stable_app: String,
    candidate_category_seconds: u64,
    context_switch_fired_for_current: bool,
}

impl WindowActivityTracker {
    /// Creates a new tracker configured from [`AiConfig`].
    pub fn from_config(config: &AiConfig) -> Self {
        Self {
            monitor_interval_seconds: config.monitor_interval_seconds.max(1) as u64,
            milestone_minutes: config.milestone_minutes.max(1) as u32,
            context_switch_min_seconds: config.context_switch_min_seconds.max(1) as u64,
            app_renotify_ms: (config.app_renotify_minutes.max(1) as u64) * 60_000,
            totals_seconds: HashMap::new(),
            seen_apps: HashSet::new(),
            last_app_notified_ms: HashMap::new(),
            paused: false,
            initialized: false,
            current_app: String::new(),
            current_category: AppCategory::Other,
            continuous_seconds: 0,
            last_milestone_minutes: 0,
            last_stable_category: None,
            last_stable_app: String::new(),
            candidate_category_seconds: 0,
            context_switch_fired_for_current: false,
        }
    }

    /// Pauses or resumes tracking (e.g. paused during an active LoL match).
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// Returns whether tracking is currently paused.
    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// Reads the foreground window once from `api` and processes it.
    pub fn poll_once<A: NativeWindowApi>(&mut self, api: &A, now_ms: u64) -> Vec<ActivityEvent> {
        if self.paused {
            return Vec::new();
        }
        let raw_title = api.read_active_window_title();
        if raw_title.trim().is_empty() {
            return Vec::new();
        }
        let app = normalize_app_name(&raw_title);
        if app.eq_ignore_ascii_case("Shimeji") || app.eq_ignore_ascii_case("Asuna") {
            return Vec::new();
        }
        let cat = classify(&app, &raw_title);
        self.process_sample(&app, cat, self.monitor_interval_seconds, now_ms)
    }

    /// Processes a single app sample deterministically (used directly by unit tests).
    pub fn process_sample(
        &mut self,
        app: &str,
        cat: AppCategory,
        delta_seconds: u64,
        now_ms: u64,
    ) -> Vec<ActivityEvent> {
        let mut events = Vec::new();
        let total = self
            .totals_seconds
            .entry(app.to_string())
            .and_modify(|v| *v += delta_seconds)
            .or_insert(delta_seconds);
        let total = *total;

        let app_key = app.trim().to_lowercase();
        let is_shell_noise = IGNORED_SHELL_APPS.contains(&app_key.as_str());

        if !self.initialized {
            self.initialized = true;
            if !is_shell_noise {
                self.seen_apps.insert(app_key.clone());
                self.last_app_notified_ms.insert(app_key, now_ms);
            }
        } else if !is_shell_noise && app != self.current_app {
            let never_seen = !self.seen_apps.contains(&app_key);
            let expired = self
                .last_app_notified_ms
                .get(&app_key)
                .is_some_and(|&prev| now_ms.saturating_sub(prev) >= self.app_renotify_ms);
            if never_seen || expired {
                self.seen_apps.insert(app_key.clone());
                self.last_app_notified_ms.insert(app_key, now_ms);
                events.push(ActivityEvent::NewAppOpened {
                    app_name: app.to_string(),
                    category: cat,
                });
            }
        }

        if app == self.current_app {
            self.continuous_seconds += delta_seconds;
        } else {
            self.current_app = app.to_string();
            self.current_category = cat;
            self.continuous_seconds = delta_seconds;
            self.last_milestone_minutes = 0;
            self.candidate_category_seconds = delta_seconds;
            self.context_switch_fired_for_current = false;
        }

        if cat == self.current_category
            && !self.context_switch_fired_for_current
            && app == self.current_app
        {
            if let Some(prev_cat) = self.last_stable_category {
                if is_relevant_switch(prev_cat, cat) {
                    if self.continuous_seconds != delta_seconds {
                        self.candidate_category_seconds += delta_seconds;
                    }
                    if self.candidate_category_seconds >= self.context_switch_min_seconds {
                        self.context_switch_fired_for_current = true;
                        let from_app =
                            std::mem::replace(&mut self.last_stable_app, app.to_string());
                        self.last_stable_category = Some(cat);
                        events.push(ActivityEvent::ContextSwitch {
                            from_app,
                            from_category: prev_cat,
                            to_snapshot: ActivitySnapshot {
                                app_name: app.to_string(),
                                category: cat,
                                continuous_seconds: self.continuous_seconds,
                                total_app_seconds: total,
                            },
                        });
                    }
                }
            } else if self.continuous_seconds >= self.context_switch_min_seconds
                && matches!(cat, AppCategory::Work | AppCategory::Game)
            {
                self.last_stable_app = app.to_string();
                self.last_stable_category = Some(cat);
            }
        }

        let step = self.milestone_minutes;
        let current_mins = (self.continuous_seconds / 60) as u32;
        if current_mins >= step && (current_mins / step) > (self.last_milestone_minutes / step) {
            self.last_milestone_minutes = (current_mins / step) * step;
            events.push(ActivityEvent::Milestone {
                snapshot: ActivitySnapshot {
                    app_name: app.to_string(),
                    category: cat,
                    continuous_seconds: self.continuous_seconds,
                    total_app_seconds: total,
                },
                milestone_minutes: self.last_milestone_minutes,
            });
        }

        events
    }

    /// Returns a snapshot of the current foreground app.
    pub fn current_snapshot(&self) -> ActivitySnapshot {
        let app = if self.current_app.is_empty() {
            "Desktop"
        } else {
            &self.current_app
        };
        let total = self.totals_seconds.get(app).copied().unwrap_or(0);
        ActivitySnapshot {
            app_name: app.to_string(),
            category: self.current_category,
            continuous_seconds: self.continuous_seconds,
            total_app_seconds: total,
        }
    }

    /// Formats the top 3 apps by usage time for user display.
    pub fn format_usage_summary(&self, messages: &AiMessages) -> String {
        if self.totals_seconds.is_empty() {
            return messages.get("AiUsageEmpty", "I am still tracking your usage time!");
        }
        let mut entries: Vec<(&String, &u64)> = self.totals_seconds.iter().collect();
        entries.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));

        let mut out = messages.get("AiUsagePrefix", "Today: ");
        for (idx, (app, secs)) in entries.into_iter().take(3).enumerate() {
            if idx > 0 {
                out.push_str(", ");
            }
            out.push_str(app);
            out.push(' ');
            out.push_str(&format_duration(*secs));
        }
        out
    }
}

fn is_relevant_switch(from: AppCategory, to: AppCategory) -> bool {
    matches!(
        (from, to),
        (AppCategory::Work, AppCategory::Game) | (AppCategory::Game, AppCategory::Work)
    )
}

/// Normalizes a raw window title into a short friendly application name.
pub fn normalize_app_name(raw_title: &str) -> String {
    let t = raw_title.trim();
    if t.is_empty() {
        return "Desktop".to_string();
    }
    let lower = t.to_lowercase();

    let known: &[(bool, &str)] = &[
        (lower.contains("phpstorm"), "PhpStorm"),
        (lower.contains("pycharm"), "PyCharm"),
        (lower.contains("intellij"), "IntelliJ IDEA"),
        (lower.contains("webstorm"), "WebStorm"),
        (lower.contains("android studio"), "Android Studio"),
        (
            lower.contains("visual studio code") || lower.contains("vs code"),
            "VS Code",
        ),
        (lower.contains("visual studio"), "Visual Studio"),
        (lower.contains("cursor"), "Cursor"),
        (
            lower.contains("google chrome") || lower.ends_with(" - chrome"),
            "Chrome",
        ),
        (
            lower.contains("mozilla firefox") || lower.ends_with("firefox"),
            "Firefox",
        ),
        (
            lower.contains("microsoft edge") || lower.ends_with("edge"),
            "Edge",
        ),
        (lower.contains("brave"), "Brave"),
        (lower.contains("opera"), "Opera"),
        (lower.contains("discord"), "Discord"),
        (lower.contains("spotify"), "Spotify"),
        (lower.contains("whatsapp"), "WhatsApp"),
        (lower.contains("telegram"), "Telegram"),
        (lower.contains("valorant"), "Valorant"),
        (
            lower.contains("counter-strike") || lower.contains("cs2"),
            "CS2",
        ),
        (lower.contains("league of legends"), "League of Legends"),
        (lower.contains("minecraft"), "Minecraft"),
        (lower.contains("fortnite"), "Fortnite"),
        (lower.contains("steam"), "Steam"),
        (lower.contains("powershell"), "PowerShell"),
        (
            lower.contains("windows terminal")
                || lower.contains("prompt de comando")
                || lower.contains("cmd.exe"),
            "Terminal",
        ),
        (
            lower.contains("explorador de arquivos") || lower.contains("file explorer"),
            "Explorer",
        ),
        (
            lower.contains("bloco de notas") || lower.contains("notepad"),
            "Notepad",
        ),
        (
            lower.contains("microsoft word") || lower.ends_with(" - word"),
            "Word",
        ),
        (
            lower.contains("microsoft excel") || lower.ends_with(" - excel"),
            "Excel",
        ),
        (lower.contains("powerpoint"), "PowerPoint"),
        (lower.contains("figma"), "Figma"),
        (lower.contains("notion"), "Notion"),
        (lower.contains("obsidian"), "Obsidian"),
        (
            lower.contains("obs studio") || lower.starts_with("obs "),
            "OBS Studio",
        ),
        (lower.contains("blender"), "Blender"),
        (lower.contains("photoshop"), "Photoshop"),
        (
            lower.contains("calculadora") || lower.contains("calculator"),
            "Calculator",
        ),
        (
            lower.contains("vlc media player") || lower.ends_with(" - vlc"),
            "VLC",
        ),
        (lower.contains("netflix"), "Netflix"),
        (lower.contains("twitch"), "Twitch"),
        (lower.contains("epic games"), "Epic Games"),
        (lower.contains("riot client"), "Riot Client"),
        (lower.contains("youtube"), "YouTube"),
    ];

    for (matched, label) in known {
        if *matched {
            return (*label).to_string();
        }
    }

    let candidate = last_title_segment(t).trim();
    let truncated: String = candidate.chars().take(28).collect();
    let trimmed = truncated.trim();
    if trimmed.is_empty() {
        "Desktop".to_string()
    } else {
        trimmed.to_string()
    }
}

fn last_title_segment(title: &str) -> &str {
    let mut last = title;
    for sep in [" - ", " \u{2013} ", " \u{2014} ", " | "] {
        if let Some((_, tail)) = last.rsplit_once(sep) {
            last = tail;
        }
    }
    last
}

/// Classifies an application name and raw window title into an [`AppCategory`].
pub fn classify(app_name: &str, raw_title: &str) -> AppCategory {
    let a = app_name.to_lowercase();
    let r = raw_title.to_lowercase();

    if contains_any(
        &a,
        &[
            "phpstorm",
            "pycharm",
            "intellij",
            "webstorm",
            "android studio",
            "vs code",
            "visual studio",
            "cursor",
            "powershell",
            "terminal",
            "notion",
            "obsidian",
            "figma",
        ],
    ) {
        return AppCategory::Work;
    }
    if contains_any(
        &a,
        &[
            "valorant",
            "cs2",
            "league of legends",
            "minecraft",
            "fortnite",
            "roblox",
            "genshin",
            "elden ring",
            "gta",
        ],
    ) || contains_any(
        &r,
        &[
            "valorant",
            "counter-strike",
            "league of legends",
            "minecraft",
            "fortnite",
            "roblox",
        ],
    ) {
        return AppCategory::Game;
    }
    if contains_any(
        &a,
        &["chrome", "firefox", "edge", "brave", "opera", "youtube"],
    ) {
        return AppCategory::Browser;
    }
    if contains_any(&a, &["discord", "whatsapp", "telegram", "slack", "teams"]) {
        return AppCategory::Chat;
    }
    AppCategory::Other
}

fn contains_any(text: &str, keys: &[&str]) -> bool {
    keys.iter().any(|k| text.contains(k))
}

/// Formats seconds as `59s`, `12m`, `2h`, or `2h15m`.
pub fn format_duration(seconds: u64) -> String {
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let mins = seconds / 60;
    if mins < 60 {
        return format!("{mins}m");
    }
    let hrs = mins / 60;
    let rem = mins % 60;
    if rem == 0 {
        format!("{hrs}h")
    } else {
        format!("{hrs}h{rem}m")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::WindowsNativeWindowApi;

    #[test]
    fn tracks_new_apps_ignores_shell_noise_and_respects_renotify_window() {
        let mut wt = WindowActivityTracker::from_config(&AiConfig::default());
        let t = 1_000_000u64;

        // Initial app must not fire
        assert!(wt
            .process_sample("PhpStorm", AppCategory::Work, 5, t)
            .is_empty());
        // Shell noise ignored
        assert!(wt
            .process_sample("Explorer", AppCategory::Other, 5, t + 5_000)
            .is_empty());
        assert!(wt
            .process_sample("Desktop", AppCategory::Other, 5, t + 10_000)
            .is_empty());
        // Spotify fires
        let ev1 = wt.process_sample("Spotify", AppCategory::Other, 5, t + 15_000);
        assert_eq!(
            ev1,
            vec![ActivityEvent::NewAppOpened {
                app_name: "Spotify".into(),
                category: AppCategory::Other
            }]
        );
        // Alt+Tab between seen apps does not spam
        assert!(wt
            .process_sample("PhpStorm", AppCategory::Work, 5, t + 20_000)
            .is_empty());
        assert!(wt
            .process_sample("Spotify", AppCategory::Other, 5, t + 25_000)
            .is_empty());
        // Discord fires
        let ev2 = wt.process_sample("Discord", AppCategory::Chat, 5, t + 30_000);
        assert_eq!(ev2.len(), 1);
        assert!(matches!(ev2[0], ActivityEvent::NewAppOpened { .. }));
        // After 35 minutes, Spotify fires again
        let ev3 = wt.process_sample("Spotify", AppCategory::Other, 5, t + 35 * 60_000);
        assert!(ev3.iter().any(
            |e| matches!(e, ActivityEvent::NewAppOpened { app_name, .. } if app_name == "Spotify")
        ));

        wt.set_paused(true);
        assert!(wt.is_paused());
        assert!(wt
            .poll_once(&WindowsNativeWindowApi::new(), t + 40_000)
            .is_empty());
        wt.set_paused(false);
        assert!(!wt.is_paused());
    }

    #[test]
    fn fires_context_switch_and_milestone_after_sustained_time() {
        let cfg = AiConfig {
            context_switch_min_seconds: 10,
            milestone_minutes: 1,
            ..AiConfig::default()
        };
        let mut wt = WindowActivityTracker::from_config(&cfg);
        let mut t = 0u64;

        // Establish stable Work category
        wt.process_sample("VS Code", AppCategory::Work, 5, t);
        t += 5_000;
        wt.process_sample("VS Code", AppCategory::Work, 5, t);
        t += 5_000;

        // Switch briefly to Game (5s) -> no context switch yet
        let ev_short = wt.process_sample("Valorant", AppCategory::Game, 5, t);
        assert!(!ev_short
            .iter()
            .any(|e| matches!(e, ActivityEvent::ContextSwitch { .. })));

        // Stay in Game another 5s (total 10s) -> fires ContextSwitch
        t += 5_000;
        let ev_switch = wt.process_sample("Valorant", AppCategory::Game, 5, t);
        assert!(ev_switch.iter().any(|e| matches!(
            e,
            ActivityEvent::ContextSwitch {
                from_app,
                from_category: AppCategory::Work,
                ..
            } if from_app == "VS Code"
        )));

        // Accumulate to 60s continuous -> fires 1m milestone
        t += 50_000;
        let ev_ms = wt.process_sample("Valorant", AppCategory::Game, 50, t);
        assert!(ev_ms.iter().any(|e| matches!(
            e,
            ActivityEvent::Milestone {
                milestone_minutes: 1,
                ..
            }
        )));
    }

    #[test]
    fn normalizes_known_apps_and_utf8_long_titles_safely() {
        assert_eq!(
            normalize_app_name("main.rs - shimeji-asuna-rust - Visual Studio Code"),
            "VS Code"
        );
        assert_eq!(normalize_app_name("League of Legends"), "League of Legends");
        assert_eq!(normalize_app_name("  "), "Desktop");

        let long_utf8 = "Título muito longo com acentuação — AplicaçãoExtremamenteLongaÁÉÍÓÚÇ";
        let normalized = normalize_app_name(long_utf8);
        assert!(normalized.chars().count() <= 28);
        assert!(!normalized.is_empty());

        assert_eq!(classify("VS Code", "main.rs"), AppCategory::Work);
        assert_eq!(classify("Valorant", "Valorant"), AppCategory::Game);
        assert_eq!(classify("Chrome", "Google Chrome"), AppCategory::Browser);
        assert_eq!(classify("Discord", "Discord"), AppCategory::Chat);
        assert_eq!(classify("Spotify", "Spotify"), AppCategory::Other);
    }

    #[test]
    fn formats_durations_and_usage_summary_sorted() {
        assert_eq!(format_duration(45), "45s");
        assert_eq!(format_duration(120), "2m");
        assert_eq!(format_duration(3600), "1h");
        assert_eq!(format_duration(3900), "1h5m");

        let msgs = AiMessages::default();
        let mut wt = WindowActivityTracker::from_config(&AiConfig::default());
        assert_eq!(
            wt.format_usage_summary(&msgs),
            "I am still tracking your usage time!"
        );
        wt.process_sample("Discord", AppCategory::Chat, 120, 0);
        wt.process_sample("VS Code", AppCategory::Work, 3600, 1000);
        wt.process_sample("Spotify", AppCategory::Other, 600, 2000);
        wt.process_sample("Notepad", AppCategory::Other, 30, 3000);
        assert_eq!(
            wt.format_usage_summary(&msgs),
            "Today: VS Code 1h, Spotify 10m, Discord 2m"
        );
    }

    #[test]
    fn live_win32_read_active_window_title_never_panics() {
        let _title = crate::window::read_active_window_title();
    }
}
