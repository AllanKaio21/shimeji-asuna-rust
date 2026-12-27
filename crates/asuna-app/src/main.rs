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
use asuna_integrations::{LolGameStateTracker, OllamaManager};
use asuna_win32::{
    classify, normalize_app_name, MediaSessionProvider, NativeWindowApi, PointerProvider,
    WindowsNativeWindowApi, WindowsPointerProvider, WindowsSmtcMediaProvider,
};
use tracing_subscriber::EnvFilter;

fn main() -> ExitCode {
    init_tracing();

    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("asuna-app {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }

    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_usage();
        return ExitCode::SUCCESS;
    }

    if args.iter().any(|a| a == "--check-config") {
        return run_check_config();
    }

    if args.iter().any(|a| a == "--test-ai") {
        return run_test_ai();
    }

    if args.iter().any(|a| a == "--test-media") {
        return run_test_media();
    }

    if args.iter().any(|a| a == "--headless-smoke") {
        return runtime::run_headless_smoke(Path::new("."));
    }

    if args.iter().any(|a| a == "--validate-all") {
        return runtime::run_validate_all(Path::new("."));
    }

    if let Some(mode) = parse_studio_mode(&args) {
        let control_port = arg_value(&args, "--control-port").and_then(|s| s.parse::<u16>().ok());
        let base_dir = arg_value(&args, "--base-dir")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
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

    runtime::run_desktop_app(Path::new("."))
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
        "Shimeji-Asuna (Rust) v{}\n\
         Uso: asuna-app [OPÇÃO]\n\
         \n\
         Sem opções: inicia o mascote desktop nativo no Windows.\n\
         \n\
         Opções:\n\
         \t--gui             Inicia o mascote desktop (padrão)\n\
         \t--settings        Abre o Studio de Configurações, Tema & Comportamentos\n\
         \t--panel           Abre o Painel Rápido da bandeja (estilo Asuna)\n\
         \t--stats           Abre a aba de Estatísticas e Sobre\n\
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

fn run_check_config() -> ExitCode {
    let base_dir = Path::new(".");
    let config = AiConfig::load_default();
    let messages = AiMessages::load_from_base_dir(base_dir);
    let mood = MoodSchedule::load(
        PathBuf::from(&config.mood_schedule_file),
        config.mood_schedule_enabled,
        &messages,
    );
    let sticky = StickyNoteStore::new(PathBuf::from(&config.sticky_note_file));
    let guard = TrashSafetyGuard::for_current_dir();
    let sample_reply =
        parse_action_and_text(Some("WAVE|Olá! Core em Rust funcionando!"), &messages);
    let root_check = guard.check(guard.shimeji_root(), &messages);
    let sample_weather = WeatherCondition::classify(0, 24.0);

    println!("=== Diagnóstico de Configuração — Shimeji-Asuna (Rust) ===");
    println!(
        "Config AI     : enabled={}, model={}, url={}",
        config.enabled, config.model, config.ollama_url
    );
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

    let settings = asuna_core::ShimejiSettings::load_from_path(
        &base_dir.join(asuna_core::DEFAULT_SETTINGS_PATH),
    );
    let mascot_conf_dir = settings.active_mascot_dir(base_dir).join("conf");
    match MascotConfig::load_from_dir(&mascot_conf_dir) {
        Ok(mcfg) => {
            let cage_cells = load_sprite_sheet_grid(Path::new(&config.cage_sprites_sheet), 4, 3);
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

fn run_test_media() -> ExitCode {
    let base_dir = Path::new(".");
    let messages = AiMessages::load_from_base_dir(base_dir);
    let provider = WindowsSmtcMediaProvider::new();
    let info = provider.fetch_current_media();
    println!("{}", info.format_display(&messages));
    ExitCode::SUCCESS
}

fn run_test_ai() -> ExitCode {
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
        let base_dir = Path::new(".");
        let config = AiConfig::load_default();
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

        let manager = OllamaManager::new(config);
        let init = manager.initialize().await;
        println!(
            "Ollama init   : {:?} (started_server={}) — {}",
            init.status, init.started_server, init.detail
        );

        if init.is_ok() {
            match manager.ask(DEFAULT_SYSTEM_PROMPT, &eval.prompt_line).await {
                Ok(raw) => {
                    let parsed = parse_action_and_text(Some(&raw), &messages);
                    println!(
                        "Ollama reply  : action={:?} ('{}'), valid={}, text='{}'",
                        parsed.action,
                        parsed.action.behavior_name(),
                        parsed.valid_format,
                        parsed.text
                    );
                }
                Err(err) => {
                    println!("Ollama query  : erro ({err}) — usando resumo offline acima.");
                }
            }
        } else {
            println!(
                "Ollama query  : pulado (servidor indisponível/desativado ou modelo ausente)."
            );
        }

        manager.shutdown();
        ExitCode::SUCCESS
    })
}
