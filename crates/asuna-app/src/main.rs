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
        print_usage();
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
        return match asuna_ui::run_studio(mode, base_dir, control_port, behavior_names) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("ERRO ao abrir Studio: {err}");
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

fn print_usage() {
    println!(
        "Shimeji (Rust) v{}\n\
         Uso: shimeji [OPÇÃO]\n\
         \n\
         Sem opções: inicia o mascote desktop nativo no Windows.\n\
         \n\
         Opções:\n\
         \t--gui             Inicia o mascote desktop (padrão)\n\
         \t--settings        Abre o Studio de Configurações, Tema & Comportamentos\n\
         \t--panel           Abre o Painel Rápido da bandeja\n\
         \t--stats           Abre a aba de Estatísticas e Sobre\n\
         \t--base-dir PATH   Define o diretório base contendo conf/ e img/\n\
         \t--check-config    Valida config, i18n, XML, sprites e Win32\n\
         \t--test-ai         Executa avaliação LoL simulada + teste ao vivo no Ollama\n\
         \t--test-media      Consulta a mídia atual via WinRT SMTC nativo\n\
         \t--headless-smoke  Executa teste E2E headless do motor e fallbacks\n\
         \t--validate-all    Executa validação completa [1/9..9/9] (sprites, behaviors, UI, OS, Ollama)\n\
         \t--version, -V     Exibe a versão\n\
         \t--help, -h        Exibe esta ajuda",
        env!("CARGO_PKG_VERSION")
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
    let sample_reply =
        parse_action_and_text(Some("WAVE|Olá! Core em Rust funcionando!"), &messages);
    let root_check = guard.check(guard.shimeji_root(), &messages);
    let sample_weather = WeatherCondition::classify(0, 24.0);

    let settings = asuna_core::ShimejiSettings::load_from_path(
        &base_dir.join(asuna_core::DEFAULT_SETTINGS_PATH),
    );
    println!(
        "=== Diagnóstico de Configuração — {} ===",
        settings.display_app_title()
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
            p.api_key_status_label()
        );
    }
    println!(
        "Integrações   : lol={}, media={}, webhook_port={}, weather={}, cursor={}",
        config.lol_enabled,
        config.media_enabled,
        config.webhook_port,
        config.weather_enabled,
        config.cursor_interaction_enabled
    );
    println!("Cage sprite   : {}", config.cage_sprites_sheet);
    println!(
        "Idioma (i18n) : {:?} ({} chaves carregadas)",
        messages.active_language(),
        messages.len()
    );
    println!(
        "Mood schedule : {} bloco(s) ({})",
        mood.blocks().len(),
        config.mood_schedule_file
    );
    println!(
        "Sticky note   : arquivo={}, ativo={}",
        sticky.path().display(),
        sticky.load().is_some()
    );
    println!(
        "Trash guard   : raiz protegida={} ({})",
        !root_check.allowed, root_check.reason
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
                "Engine XML    : {} actions, {} behaviors ({} no menu), PlayGame={}, cage_frames={}",
                mcfg.actions.len(),
                mcfg.behaviors.len(),
                mcfg.visible_menu_behaviors().len(),
                mcfg.get_behavior("PlayGame").is_some(),
                cage_cells.len()
            );
        }
        Err(err) => {
            eprintln!("ERRO: falha ao carregar XML de mascote: {err}");
            return ExitCode::FAILURE;
        }
    }

    if root_check.allowed {
        eprintln!("ERRO: TrashSafetyGuard não protegeu a raiz do workspace!");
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
            eprintln!("ERRO: falha ao iniciar runtime Tokio: {err}");
            return ExitCode::FAILURE;
        }
    };

    runtime.block_on(async {
        let config = AiConfig::load_from_base_dir(base_dir);
        let messages = AiMessages::load_from_base_dir(base_dir);

        println!("=== Teste de Integração AI + LoL — Shimeji-Asuna (Rust) ===");
        let sim_json = LolGameStateTracker::build_simulated_match_json();
        let Some(eval) = LolGameStateTracker::evaluate_match_and_build(sim_json, &messages) else {
            eprintln!("ERRO: falha ao avaliar partida simulada de LoL.");
            return ExitCode::FAILURE;
        };

        println!("Campeão       : {}", eval.champion_name);
        println!(
            "Placar        : {}/{}/{} | {} CS | {} ouro",
            eval.kills, eval.deaths, eval.assists, eval.creep_score, eval.current_gold
        );
        println!("Itens         : {}", eval.items_summary);
        println!("Recomendação  : {}", eval.recommendation);
        println!("Resumo offline: {}", eval.offline_summary);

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
                    println!("LLM query     : erro ({err}) — usando resumo offline acima.");
                }
            }
        } else {
            println!("LLM query     : pulado (nenhum provedor disponível ou IA desativada).");
        }

        service.shutdown();
        ExitCode::SUCCESS
    })
}
