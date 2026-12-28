#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Shimeji-Asuna (Rust) desktop mascot binary and CLI diagnostic tool.

mod bridge;
mod control;
mod runtime;

use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use asuna_core::{
    parse_action_and_text, AiConfig, AiMessages, MoodSchedule, StickyNoteStore, TrashSafetyGuard,
    WeatherCondition, DEFAULT_SYSTEM_PROMPT,
};
use asuna_engine::{load_sprite_sheet_grid, MascotConfig};
use asuna_integrations::{LlmService, LolGameStateTracker};
use asuna_win32::{
    attach_parent_console, classify, normalize_app_name, MediaSessionProvider, NativeWindowApi,
    PointerProvider, WindowsNativeWindowApi, WindowsPointerProvider, WindowsSmtcMediaProvider,
};
use tracing_subscriber::EnvFilter;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let is_cli_command = args.iter().any(|a| {
        matches!(
            a.as_str(),
            "--version"
                | "-V"
                | "--help"
                | "-h"
                | "--check-config"
                | "--test-ai"
                | "--test-media"
                | "--headless-smoke"
                | "--validate-all"
        )
    });
    if is_cli_command {
        attach_parent_console();
    }

    init_tracing();

    let base_dir = resolve_base_dir(&args);
    let _ = env::set_current_dir(&base_dir);

    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("shimeji {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }

    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_usage(&base_dir);
        return ExitCode::SUCCESS;
    }

    if args.iter().any(|a| a == "--check-config") {
        return run_check_config(&base_dir);
    }

    if args.iter().any(|a| a == "--test-ai") {
        return run_test_ai(&base_dir);
    }

    if args.iter().any(|a| a == "--test-media") {
        return run_test_media(&base_dir);
    }

    if args.iter().any(|a| a == "--headless-smoke") {
        return runtime::run_headless_smoke(&base_dir);
    }

    if args.iter().any(|a| a == "--validate-all") {
        return runtime::run_validate_all(&base_dir);
    }

    if let Some(mode) = parse_studio_mode(&args) {
        let control_port = arg_value(&args, "--control-port").and_then(|s| s.parse::<u16>().ok());
        let settings = asuna_core::ShimejiSettings::load_from_path(
            &base_dir.join(asuna_core::DEFAULT_SETTINGS_PATH),
        );
        let behavior_names =
            MascotConfig::load_from_dir(&settings.active_mascot_dir(&base_dir).join("conf"))
                .map(|c| c.behaviors.into_iter().map(|b| b.name).collect())
                .unwrap_or_default();
        return match asuna_ui::run_studio(mode, base_dir.clone(), control_port, behavior_names) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                let messages = AiMessages::load_from_base_dir(&base_dir);
                eprintln!(
                    "{}",
                    messages.format(
                        "CliStudioOpenError",
                        "ERROR opening Studio: {0}",
                        &[&err.to_string()],
                    )
                );
                ExitCode::FAILURE
            }
        };
    }

    runtime::run_desktop_app(&base_dir)
}

fn resolve_base_dir(args: &[String]) -> PathBuf {
    if let Some(explicit) = arg_value(args, "--base-dir") {
        let p = PathBuf::from(explicit);
        if p.is_dir() {
            return p;
        }
    }

    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    if cwd.join("img").is_dir() && cwd.join("conf").is_dir() {
        return cwd;
    }

    if let Ok(exe) = env::current_exe() {
        let mut cursor = exe.parent();
        for _ in 0..4 {
            let Some(dir) = cursor else {
                break;
            };
            if dir.join("img").is_dir()
                && (dir.join("conf").is_dir() || dir.join("asuna.ico").is_file())
            {
                return dir.to_path_buf();
            }
            cursor = dir.parent();
        }
    }

    PathBuf::from(".")
}

fn parse_studio_mode(args: &[String]) -> Option<asuna_ui::StudioMode> {
    if args.iter().any(|a| a == "--settings") {
        return Some(asuna_ui::StudioMode::Settings);
    }
    if args.iter().any(|a| a == "--panel") {
        return Some(asuna_ui::StudioMode::TrayPanel);
    }
    if args.iter().any(|a| a == "--stats") {
        return Some(asuna_ui::StudioMode::Stats);
    }
    arg_value(args, "--studio").map(|raw| asuna_ui::StudioMode::from_arg(&raw))
}

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1).cloned())
}

fn print_usage(base_dir: &Path) {
    let messages = AiMessages::load_from_base_dir(base_dir);
    let default_usage = "Shimeji (Rust) v{0}\n\
         Usage: shimeji [OPTION]\n\
         \n\
         No options: launches the native Windows desktop mascot.\n\
         \n\
         Options:\n\
         \t--gui             Launch the desktop mascot (default)\n\
         \t--settings        Open Settings, Theme & Behaviors Studio\n\
         \t--panel           Open the quick tray panel\n\
         \t--stats           Open the Stats & About tab\n\
         \t--base-dir PATH   Set the base directory containing conf/ and img/\n\
         \t--check-config    Validate config, i18n, XML, sprites, and Win32\n\
         \t--test-ai         Run simulated LoL review + live LLM test\n\
         \t--test-media      Query current media via native WinRT SMTC\n\
         \t--headless-smoke  Run headless E2E engine & fallback smoke test\n\
         \t--validate-all    Run full [1/9..9/9] validation suite\n\
         \t--version, -V     Show version\n\
         \t--help, -h        Show this help";
    println!(
        "{}",
        messages.format("CliUsageText", default_usage, &[env!("CARGO_PKG_VERSION")])
    );
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .try_init();
}

fn run_check_config(base_dir: &Path) -> ExitCode {
    let config = AiConfig::load_from_base_dir(base_dir);
    let messages = AiMessages::load_from_base_dir(base_dir);
    let mood = MoodSchedule::load(
        base_dir.join(&config.mood_schedule_file),
        config.mood_schedule_enabled,
        &messages,
    );
    let sticky = StickyNoteStore::new(base_dir.join(&config.sticky_note_file));
    let guard = TrashSafetyGuard::new(base_dir);
    let smoke_line = messages.get("CliCheckSmokeReply", "WAVE|Hello! Rust core working!");
    let sample_reply = parse_action_and_text(Some(&smoke_line), &messages);
    let root_check = guard.check(guard.shimeji_root(), &messages);
    let sample_weather = WeatherCondition::classify(0, 24.0);

    let settings = asuna_core::ShimejiSettings::load_from_path(
        &base_dir.join(asuna_core::DEFAULT_SETTINGS_PATH),
    );
    println!(
        "{}",
        messages.format(
            "CliCheckConfigHeader",
            "=== Configuration Diagnostics — {0} ===",
            &[&settings.display_app_title()],
        )
    );
    println!(
        "Config AI     : enabled={}, cooldown={}s, timeout={}s, max_tokens={}, temp={:.2}, providers_file={}",
        config.enabled,
        config.cooldown_seconds,
        config.ai_timeout_seconds,
        config.ai_max_tokens,
        config.ai_temperature,
        config.ai_providers_file
    );
    for (idx, p) in config.ai_providers.iter().enumerate() {
        println!(
            "  Provider #{:<2}: [{}] {} | model={} | url={} | {}",
            idx + 1,
            if p.enabled { "ON " } else { "OFF" },
            p.name,
            p.model,
            p.base_url,
            p.localized_api_key_status(&messages)
        );
    }
    println!(
        "{}",
        messages.format(
            "CliCheckIntegrations",
            "Integrations  : lol={0}, media={1}, webhook_port={2}, weather={3}, cursor={4}",
            &[
                &config.lol_enabled.to_string(),
                &config.media_enabled.to_string(),
                &config.webhook_port.to_string(),
                &config.weather_enabled.to_string(),
                &config.cursor_interaction_enabled.to_string(),
            ],
        )
    );
    println!("Cage sprite   : {}", config.cage_sprites_sheet);
    println!(
        "{}",
        messages.format(
            "CliCheckLanguage",
            "Language(i18n): {0} ({1} keys loaded)",
            &[
                &format!("{:?}", messages.active_language()),
                &messages.len().to_string(),
            ],
        )
    );
    println!(
        "{}",
        messages.format(
            "CliCheckMood",
            "Mood schedule : {0} block(s) ({1})",
            &[&mood.blocks().len().to_string(), &config.mood_schedule_file],
        )
    );
    println!(
        "{}",
        messages.format(
            "CliCheckSticky",
            "Sticky note   : file={0}, active={1}",
            &[
                &sticky.path().display().to_string(),
                &sticky.load().is_some().to_string(),
            ],
        )
    );
    println!(
        "{}",
        messages.format(
            "CliCheckTrash",
            "Trash guard   : root_protected={0} ({1})",
            &[&(!root_check.allowed).to_string(), &root_check.reason],
        )
    );
    println!(
        "Parser smoke  : action={:?} -> behavior='{}', text='{}', valid={}",
        sample_reply.action,
        sample_reply.action.behavior_name(),
        sample_reply.text,
        sample_reply.valid_format
    );
    println!(
        "Weather smoke : {:?} (sheet_index={})",
        sample_weather,
        sample_weather.sheet_index()
    );
    println!(
        "i18n join sep : {:?}",
        messages.get("AiLolTipJoinSeparator", " and ")
    );

    let win_api = WindowsNativeWindowApi::new();
    let active_title = win_api.read_active_window_title();
    let app_name = normalize_app_name(&active_title);
    let app_cat = classify(&app_name, &active_title);
    println!(
        "Active window : '{}' -> app='{}' ({:?})",
        active_title, app_name, app_cat
    );

    let pointer = WindowsPointerProvider::new().get_pointer_location();
    println!("Pointer pos   : {:?}", pointer);

    let mascot_conf_dir = settings.active_mascot_dir(base_dir).join("conf");
    match MascotConfig::load_from_dir(&mascot_conf_dir) {
        Ok(mcfg) => {
            let cage_cells =
                load_sprite_sheet_grid(&base_dir.join(&config.cage_sprites_sheet), 4, 3);
            println!(
                "{}",
                messages.format(
                    "CliCheckEngineXml",
                    "Engine XML    : {0} actions, {1} behaviors ({2} in menu), PlayGame={3}, cage_frames={4}",
                    &[
                        &mcfg.actions.len().to_string(),
                        &mcfg.behaviors.len().to_string(),
                        &mcfg.visible_menu_behaviors().len().to_string(),
                        &mcfg.get_behavior("PlayGame").is_some().to_string(),
                        &cage_cells.len().to_string(),
                    ],
                )
            );
        }
        Err(err) => {
            eprintln!(
                "{}",
                messages.format(
                    "CliXmlLoadError",
                    "ERROR: failed to load mascot XML ({0}): {1}",
                    &[&mascot_conf_dir.display().to_string(), &err.to_string()],
                )
            );
            return ExitCode::FAILURE;
        }
    }

    if root_check.allowed {
        eprintln!(
            "{}",
            messages.get(
                "CliTrashGuardError",
                "ERROR: TrashSafetyGuard did not protect the workspace root!"
            )
        );
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

fn run_test_media(base_dir: &Path) -> ExitCode {
    let messages = AiMessages::load_from_base_dir(base_dir);
    let provider = WindowsSmtcMediaProvider::new();
    let info = provider.fetch_current_media();
    println!("{}", info.format_display(&messages));
    ExitCode::SUCCESS
}

fn run_test_ai(base_dir: &Path) -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            let messages = AiMessages::load_from_base_dir(base_dir);
            eprintln!(
                "{}",
                messages.format(
                    "CliTokioInitError",
                    "ERROR: failed to start Tokio runtime: {0}",
                    &[&err.to_string()],
                )
            );
            return ExitCode::FAILURE;
        }
    };

    runtime.block_on(async {
        let config = AiConfig::load_from_base_dir(base_dir);
        let messages = AiMessages::load_from_base_dir(base_dir);

        println!(
            "{}",
            messages.get(
                "CliTestAiHeader",
                "=== AI + LoL Integration Test — Shimeji-Asuna (Rust) ==="
            )
        );
        let sim_json = LolGameStateTracker::build_simulated_match_json();
        let Some(eval) = LolGameStateTracker::evaluate_match_and_build(sim_json, &messages) else {
            eprintln!(
                "{}",
                messages.get(
                    "CliLolSimError",
                    "ERROR: failed to evaluate simulated LoL match."
                )
            );
            return ExitCode::FAILURE;
        };

        println!(
            "{}",
            messages.format("CliTestAiChampion", "Champion      : {0}", &[&eval.champion_name])
        );
        println!(
            "{}",
            messages.format(
                "CliTestAiScore",
                "Score         : {0}/{1}/{2} | {3} CS | {4} gold",
                &[
                    &eval.kills.to_string(),
                    &eval.deaths.to_string(),
                    &eval.assists.to_string(),
                    &eval.creep_score.to_string(),
                    &eval.current_gold.to_string(),
                ],
            )
        );
        println!(
            "{}",
            messages.format("CliTestAiItems", "Items         : {0}", &[&eval.items_summary])
        );
        println!(
            "{}",
            messages.format(
                "CliTestAiTip",
                "Recommendation: {0}",
                &[&eval.recommendation]
            )
        );
        println!(
            "{}",
            messages.format(
                "CliTestAiOffline",
                "Offline summary: {0}",
                &[&eval.offline_summary]
            )
        );

        let service = LlmService::new(config);
        let init = service.initialize().await;
        println!(
            "LLM init      : {:?} (started_local={}) — {}",
            init.status, init.started_local_server, init.detail
        );

        if init.is_ok() {
            match service.ask(DEFAULT_SYSTEM_PROMPT, &eval.prompt_line).await {
                Ok(reply) => {
                    let parsed = parse_action_and_text(Some(&reply.content), &messages);
                    println!(
                        "LLM reply     : provider='{}', model='{}', action={:?} ('{}'), valid={}, text='{}'",
                        reply.provider_name,
                        reply.model,
                        parsed.action,
                        parsed.action.behavior_name(),
                        parsed.valid_format,
                        parsed.text
                    );
                }
                Err(err) => {
                    println!(
                        "{}",
                        messages.format(
                            "CliTestAiLlmError",
                            "LLM query     : error ({0}) — using offline summary above.",
                            &[&err.to_string()],
                        )
                    );
                }
            }
        } else {
            println!(
                "{}",
                messages.get(
                    "CliTestAiLlmSkipped",
                    "LLM query     : skipped (no provider available or AI disabled)."
                )
            );
        }

        service.shutdown();
        ExitCode::SUCCESS
    })
}
