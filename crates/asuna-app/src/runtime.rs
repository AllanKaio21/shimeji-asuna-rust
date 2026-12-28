//! Main 25 FPS Windows desktop loop and headless end-to-end smoke runner.

use std::collections::HashMap;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use asuna_core::{
    AiAction, AiConfig, AiMessages, Point, Rect, ShimejiSettings, StickyNoteStore, ThemeConfig,
    TrashSafetyGuard, WeatherCondition, DEFAULT_SETTINGS_PATH, DEFAULT_THEME_PATH,
    UNINTERRUPTABLE_BEHAVIORS,
};
use asuna_engine::{
    BehaviorEvent, BehaviorPolicy, CagedState, CursorInteractionState, CursorMode, CustomBehavior,
    EatAnticipateState, EatFileState, EngineEvent, EnvironmentState, HoldStickyNoteState,
    MascotConfig, MascotManager, MoodSpriteState, WeatherSpriteState, WindowNudgeState,
    WindowNudgeTarget,
};
use asuna_integrations::WeatherSnapshot;
use asuna_ui::{
    prompt_sticky_note_localized, DesktopUiHost, StudioCommand, StudioMascotRow, StudioMode,
    StudioSnapshot, UiCommand,
};
use asuna_win32::{
    is_fullscreen_window, CursorEvent, CursorInteractionController, DragProximityEvent,
    FileDragProximityWatcher, NativeWindowApi, NudgePlan, PointerProvider, WindowHandle,
    WindowNudgeService, WindowsDragSignalProvider, WindowsNativeWindowApi, WindowsPointerProvider,
    STEP_PX,
};
use rand::Rng;

use crate::bridge::{
    build_eat_fallback_message, build_weather_fallback_message, now_epoch_ms,
    start_background_services, BridgeEffect,
};
use crate::control::{ControlServer, StudioLauncher};

const FRAME_DURATION: Duration = Duration::from_millis(40); // 25 FPS matching Shimeji-ee

struct HostState {
    base_dir: std::path::PathBuf,
    img_root: std::path::PathBuf,
    settings: ShimejiSettings,
    theme: ThemeConfig,
    config: Arc<AiConfig>,
    messages: Arc<AiMessages>,
    moved_windows: HashMap<WindowHandle, Point>,
    studio: StudioLauncher,
    control_port: u16,
}

impl HostState {
    fn reload_all(
        &mut self,
        mgr: &mut MascotManager,
        ui: &mut DesktopUiHost,
        bridge: &crate::bridge::BridgeHandle,
        win_api: &WindowsNativeWindowApi,
        work_area: &mut Rect,
    ) {
        self.settings = ShimejiSettings::load_from_path(&self.base_dir.join(DEFAULT_SETTINGS_PATH));
        self.theme = ThemeConfig::load_from_path(
            &self.base_dir.join(DEFAULT_THEME_PATH),
            &self.settings.theme_preset,
        );
        self.config = Arc::new(AiConfig::load_from_base_dir(&self.base_dir));
        self.messages = Arc::new(AiMessages::load_for_language(
            &self.base_dir,
            &self.settings.language,
        ));

        *work_area = win_api.get_work_area(self.settings.multiscreen);
        let new_img_root = self.settings.active_mascot_dir(&self.base_dir);
        if new_img_root != self.img_root {
            if let Ok(new_cfg) = MascotConfig::load_from_dir(&new_img_root.join("conf")) {
                let mut rebuilt = MascotManager::new(
                    Arc::new(new_cfg),
                    new_img_root.clone(),
                    EnvironmentState::with_work_area(*work_area),
                );
                let spawn_pt = Point::new(work_area.x + work_area.width / 2, work_area.y + 120);
                let _ = rebuilt.spawn_mascot(spawn_pt, "Fall", false);
                *mgr = rebuilt;
                self.img_root = new_img_root;
            }
        } else {
            mgr.env_mut().work_area = *work_area;
        }

        mgr.set_policy(BehaviorPolicy::from_settings(&self.settings));
        if mgr
            .sprites_mut()
            .set_scaling(self.settings.scaling, self.settings.filter)
        {
            mgr.invalidate_cached_frames();
        }
        ui.set_theme(self.theme.clone());
        ui.set_opacity_percent(self.settings.opacity);
        ui.update_tray(
            &self.settings.resolve_icon_path(&self.base_dir),
            &self.settings.display_app_title(),
        );
        bridge.reload_config(
            Arc::clone(&self.config),
            Arc::clone(&self.messages),
            self.settings.active_mascot_name().to_string(),
        );
    }

    fn save_settings(&self) {
        let _ = self
            .settings
            .save_to_path(&self.base_dir.join(DEFAULT_SETTINGS_PATH));
    }

    fn restore_moved_windows(&mut self, win_api: &WindowsNativeWindowApi) {
        let entries: Vec<(WindowHandle, Point)> = self.moved_windows.drain().collect();
        for (handle, orig_pos) in entries {
            win_api.move_window_no_focus(handle, orig_pos.x, orig_pos.y);
        }
    }
}

/// Runs the native Windows desktop Shimeji application.
pub fn run_desktop_app(base_dir: &Path) -> ExitCode {
    asuna_win32::enable_dpi_awareness();
    ShimejiSettings::ensure_default_files(base_dir);

    let settings = ShimejiSettings::load_from_path(&base_dir.join(DEFAULT_SETTINGS_PATH));
    let theme =
        ThemeConfig::load_from_path(&base_dir.join(DEFAULT_THEME_PATH), &settings.theme_preset);
    let config = Arc::new(AiConfig::load_from_base_dir(base_dir));
    let messages = Arc::new(AiMessages::load_for_language(base_dir, &settings.language));
    let img_root = settings.active_mascot_dir(base_dir);
    let mascot_conf_dir = img_root.join("conf");

    let mascot_cfg = match MascotConfig::load_from_dir(&mascot_conf_dir) {
        Ok(c) => Arc::new(c),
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
    };

    let win_api = WindowsNativeWindowApi::new();
    let pointer_api = WindowsPointerProvider::new();
    let nudge_svc = WindowNudgeService::new(WindowsNativeWindowApi::new());
    let mut work_area = win_api.get_work_area(settings.multiscreen);
    let my_pid = win_api.get_current_process_id();

    let mut mgr = MascotManager::new(
        Arc::clone(&mascot_cfg),
        img_root.clone(),
        EnvironmentState::with_work_area(work_area),
    );
    mgr.set_policy(BehaviorPolicy::from_settings(&settings));
    let _ = mgr
        .sprites_mut()
        .set_scaling(settings.scaling, settings.filter);
    let start_pos = Point::new(work_area.x + work_area.width / 2, work_area.y + 120);
    let _ = mgr.spawn_mascot(start_pos, "Fall", false);

    let icon_path = settings.resolve_icon_path(base_dir);
    let tray_title = settings.display_app_title();
    let mut ui =
        match DesktopUiHost::new_with_title(&icon_path, &tray_title, config.bubble_duration_ms()) {
            Ok(mut h) => {
                h.set_theme(theme.clone());
                h.set_opacity_percent(settings.opacity);
                h
            }
            Err(err) => {
                eprintln!(
                    "{}",
                    messages.format(
                        "CliWin32InitError",
                        "ERROR: failed to initialize Win32 window: {0}",
                        &[&err.to_string()],
                    )
                );
                return ExitCode::FAILURE;
            }
        };

    let sticky_store = StickyNoteStore::new(base_dir.join(&config.sticky_note_file));
    if let Some(saved) = sticky_store.load() {
        activate_sticky_note(
            &saved,
            false,
            &sticky_store,
            &mut mgr,
            &mut ui,
            &config,
            work_area,
        );
    }

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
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

    let control_res = runtime.block_on(ControlServer::start());
    let (control_server, mut studio_cmd_rx) = match control_res {
        Ok((srv, rx)) => (Some(srv), Some(rx)),
        Err(err) => {
            tracing::warn!(%err, "Studio control server unavailable");
            (None, None)
        }
    };
    let control_port = control_server.as_ref().map(|s| s.port()).unwrap_or(0);
    let control_port_file = std::env::temp_dir().join("shimeji_control_port.txt");
    if control_port > 0 {
        let _ = std::fs::write(&control_port_file, control_port.to_string());
    }

    let trash_guard = Arc::new(TrashSafetyGuard::new(base_dir));
    let (bridge, mut effect_rx) = start_background_services(
        Arc::clone(&config),
        Arc::clone(&messages),
        trash_guard,
        runtime.handle().clone(),
    );

    let mut host = HostState {
        base_dir: base_dir.to_path_buf(),
        img_root,
        settings,
        theme,
        config,
        messages,
        moved_windows: HashMap::new(),
        studio: StudioLauncher::default(),
        control_port,
    };
    bridge.reload_config(
        Arc::clone(&host.config),
        Arc::clone(&host.messages),
        host.settings.active_mascot_name().to_string(),
    );

    let mut cursor_ctrl =
        CursorInteractionController::from_config(&host.config, WindowsPointerProvider::new());
    let mut drag_watcher = FileDragProximityWatcher::new(WindowsDragSignalProvider::new());
    let mut active_nudge: Option<(NudgePlan, String)> = None;
    let mut last_cursor_poll_ms = 0u64;
    let mut last_drag_poll_ms = 0u64;
    let mut throw_vx = 0.0_f64;
    let mut throw_vy = 0.0_f64;
    let mut running = true;
    let mut frame_count = 0u64;
    let mut fps_timer = Instant::now();
    let mut measured_fps = 25.0_f32;

    if host.settings.always_show_info {
        host.studio
            .open(StudioMode::Stats, &host.base_dir, host.control_port);
    }

    while running {
        let frame_start = Instant::now();
        let now_ms = now_epoch_ms();

        // Update environment cursor & smoothed throw velocity once per tick
        if let Some(pt) = pointer_api.get_pointer_location() {
            let prev = mgr.env().cursor.pos;
            let raw_dx = (pt.x - prev.x) as f64;
            let raw_dy = (pt.y - prev.y) as f64;
            throw_vx = (throw_vx * 0.4 + raw_dx * 0.6).clamp(-40.0, 40.0);
            throw_vy = (throw_vy * 0.4 + raw_dy * 0.6).clamp(-40.0, 40.0);
            mgr.env_mut().update_cursor(pt);
        }
        let fg = win_api.get_foreground_window_info();
        let active_ie = fg.as_ref().and_then(|win| {
            let full = win_api.get_monitor_full_bounds(win);
            if WindowNudgeService::<WindowsNativeWindowApi>::is_eligible(
                win,
                full,
                Some(work_area),
                my_pid,
            ) && host.settings.is_window_interactive(&win.title)
            {
                Some(win.rect)
            } else {
                None
            }
        });
        mgr.env_mut().update_active_window(active_ie);

        // Drain UI commands
        let commands = ui.pump_events(now_ms);
        for cmd in commands {
            handle_ui_command(
                cmd,
                &mut running,
                &mut mgr,
                &mut ui,
                &bridge,
                &mut host,
                &win_api,
                &sticky_store,
                work_area,
                now_ms,
                (throw_vx.round() as i32, throw_vy.round() as i32),
            );
        }

        // Drain commands from Studio subprocess
        if let Some(ref mut rx) = studio_cmd_rx {
            while let Ok(scmd) = rx.try_recv() {
                match scmd {
                    StudioCommand::ReloadAll => {
                        host.reload_all(&mut mgr, &mut ui, &bridge, &win_api, &mut work_area);
                    }
                    StudioCommand::SpawnAnother => {
                        handle_ui_command(
                            UiCommand::SpawnAnother,
                            &mut running,
                            &mut mgr,
                            &mut ui,
                            &bridge,
                            &mut host,
                            &win_api,
                            &sticky_store,
                            work_area,
                            now_ms,
                            (0, 0),
                        );
                    }
                    StudioCommand::FollowCursor => {
                        let active = mgr.toggle_follow_cursor();
                        ui.set_following_cursor(active);
                    }
                    StudioCommand::ReduceToOne => {
                        mgr.reduce_to_one();
                    }
                    StudioCommand::RestoreWindows => {
                        host.restore_moved_windows(&win_api);
                    }
                    StudioCommand::TogglePause => {
                        mgr.set_paused(!mgr.is_paused());
                    }
                    StudioCommand::DismissAll => {
                        running = false;
                    }
                    StudioCommand::EvaluateLol => {
                        bridge.evaluate_lol_now();
                    }
                    StudioCommand::ReconnectOllama => {
                        bridge.reconnect_ollama();
                    }
                    StudioCommand::ToggleCage => {
                        handle_ui_command(
                            UiCommand::ToggleCage,
                            &mut running,
                            &mut mgr,
                            &mut ui,
                            &bridge,
                            &mut host,
                            &win_api,
                            &sticky_store,
                            work_area,
                            now_ms,
                            (0, 0),
                        );
                    }
                    StudioCommand::SetBehavior { name } => {
                        if let Some(id) = mgr.primary_mascot().map(|m| m.id) {
                            let _ = mgr.trigger_behavior_for_test(id, &name);
                            ui.set_following_cursor(mgr.is_following_cursor());
                        }
                    }
                    StudioCommand::ToggleAllowed { flag } => {
                        host.settings.toggle_allowed(flag);
                        host.save_settings();
                        mgr.set_policy(BehaviorPolicy::from_settings(&host.settings));
                    }
                    StudioCommand::RestoreAllowedDefaults => {
                        host.settings.restore_allowed_defaults();
                        host.save_settings();
                        mgr.set_policy(BehaviorPolicy::from_settings(&host.settings));
                    }
                    StudioCommand::SetLanguage { language } => {
                        host.settings.language = language;
                        host.save_settings();
                        host.messages = Arc::new(AiMessages::load_for_language(
                            &host.base_dir,
                            &host.settings.language,
                        ));
                    }
                }
            }
        }

        // Poll cursor interaction (~100ms) and drag proximity (~120ms)
        let primary_bounds = mgr.primary_mascot().map(|m| m.bounds());
        let primary_idle = mgr
            .primary_mascot()
            .is_some_and(|m| m.is_idle_for_interaction(mgr.env()));
        let fg_fullscreen = fg
            .as_ref()
            .is_some_and(|w| is_fullscreen_window(w, win_api.get_monitor_full_bounds(w), my_pid));

        if !mgr.is_paused() && now_ms.saturating_sub(last_cursor_poll_ms) >= 100 {
            last_cursor_poll_ms = now_ms;
            if let Some(bounds) = primary_bounds {
                let suppressed =
                    bridge.is_in_lol_game() || fg_fullscreen || mgr.is_following_cursor();
                if let Some(ev) = cursor_ctrl.tick(now_ms, bounds, primary_idle, suppressed) {
                    handle_cursor_event(
                        ev,
                        &mut mgr,
                        &mut ui,
                        &host.config,
                        &host.messages,
                        work_area,
                        now_ms,
                    );
                }
            }
        }

        if !mgr.is_paused() && now_ms.saturating_sub(last_drag_poll_ms) >= 120 {
            last_drag_poll_ms = now_ms;
            if let Some(ev) = drag_watcher.poll_once(primary_bounds) {
                match ev {
                    DragProximityEvent::Near(cursor) => {
                        trigger_eat_anticipate(&mut mgr, &host.config, Some(cursor.x));
                    }
                    DragProximityEvent::Away => {
                        close_eat_anticipate(&mut mgr);
                    }
                }
            }
        }

        // Drain async bridge effects
        while let Ok(effect) = effect_rx.try_recv() {
            handle_bridge_effect(
                effect,
                &mut mgr,
                &mut ui,
                &host.config,
                &host.messages,
                &mut active_nudge,
                work_area,
                now_ms,
            );
        }

        // Advance simulation & process engine events
        let engine_events = mgr.tick(now_ms);
        for ev in engine_events {
            match ev {
                EngineEvent::BehaviorEvent { event, .. } => match event {
                    BehaviorEvent::StruggleSpeech => {
                        let keys = ["AiCageStruggle1", "AiCageStruggle2", "AiCageStruggle3"];
                        let defs = [
                            "*rattles bars* Hey! Let me out of here!",
                            "Argh, these bars will not budge! Help, get me out!",
                            "No fair! I promise to behave if you let me out~",
                        ];
                        let i = rand::thread_rng().gen_range(0..keys.len());
                        let text = host.messages.get(keys[i], defs[i]);
                        let bounds = mgr.primary_mascot().map(|m| m.bounds());
                        ui.show_bubble(&text, Some(4500), bounds, work_area, now_ms);
                    }
                    BehaviorEvent::CageReleased => {
                        let keys = ["AiCageReleased1", "AiCageReleased2"];
                        let defs = [
                            "Free!! Finally got out of that cage!",
                            "Phew, freedom! Do not lock me in there again~",
                        ];
                        let i = rand::thread_rng().gen_range(0..keys.len());
                        let text = host.messages.get(keys[i], defs[i]);
                        let bounds = mgr.primary_mascot().map(|m| m.bounds());
                        ui.show_bubble(&text, Some(5000), bounds, work_area, now_ms);
                    }
                    BehaviorEvent::NudgeWindowStep(step_idx) => {
                        if let Some((ref plan, _)) = active_nudge {
                            host.moved_windows
                                .entry(plan.target.handle)
                                .or_insert(Point::new(plan.target.rect.x, plan.target.rect.y));
                            nudge_svc.execute_step(plan, step_idx);
                        }
                    }
                    BehaviorEvent::NudgeCompleted => {
                        if let Some((_, speech)) = active_nudge.take() {
                            let bounds = mgr.primary_mascot().map(|m| m.bounds());
                            ui.show_bubble(&speech, Some(7000), bounds, work_area, now_ms);
                        }
                    }
                    BehaviorEvent::CursorInteractionDone => {
                        cursor_ctrl.reset_state_to_idle();
                    }
                },
                EngineEvent::MoveActiveWindow { dx, dy } => {
                    if let Some(win) = fg.as_ref() {
                        let full = win_api.get_monitor_full_bounds(win);
                        if WindowNudgeService::<WindowsNativeWindowApi>::is_eligible(
                            win,
                            full,
                            Some(work_area),
                            my_pid,
                        ) && host.settings.is_window_interactive(&win.title)
                        {
                            let new_x =
                                WindowNudgeService::<WindowsNativeWindowApi>::compute_clamped_x(
                                    win.rect.x + dx,
                                    win.rect.width,
                                    work_area,
                                );
                            let min_y = work_area.y;
                            let max_y = min_y.max(work_area.bottom() - win.rect.height);
                            let new_y = (win.rect.y + dy).clamp(min_y, max_y);
                            if new_x != win.rect.x || new_y != win.rect.y {
                                host.moved_windows
                                    .entry(win.handle)
                                    .or_insert(Point::new(win.rect.x, win.rect.y));
                                win_api.move_window_no_focus(win.handle, new_x, new_y);
                            }
                        }
                    }
                }
                EngineEvent::MascotSpawned { .. } | EngineEvent::MascotRemoved { .. } => {}
            }
        }

        // Render sprites & reposition overlays
        ui.set_following_cursor(mgr.is_following_cursor());
        ui.sync_mascots(mgr.mascots(), work_area);

        // Publish telemetry snapshot to Studio control endpoint every ~10 frames
        frame_count += 1;
        let fps_elapsed = fps_timer.elapsed().as_secs_f32();
        if fps_elapsed >= 1.0 {
            measured_fps = (frame_count as f32) / fps_elapsed;
            frame_count = 0;
            fps_timer = Instant::now();
        }
        if frame_count % 10 == 0 {
            if let Some(ref srv) = control_server {
                let estats = mgr.snapshot_stats();
                let bstat = bridge.status_snapshot();
                srv.update_snapshot(StudioSnapshot {
                    total_mascots: estats.total_mascots,
                    primary_count: estats.primary_count,
                    transient_count: estats.transient_count,
                    paused: estats.paused,
                    following_cursor: estats.following_cursor,
                    fps: measured_fps,
                    ollama_status: bstat.ollama_status,
                    ollama_detail: bstat.ollama_detail,
                    lol_in_game: bstat.lol_in_game,
                    webhook_port: bstat.webhook_port,
                    last_weather: bstat.last_weather,
                    last_media: bstat.last_media,
                    recent_logs: bstat.recent_logs,
                    mascots: estats
                        .mascots
                        .into_iter()
                        .map(|m| StudioMascotRow {
                            id: m.id,
                            behavior: m.behavior,
                            x: m.anchor.x,
                            y: m.anchor.y,
                            transient: m.transient,
                            dragging: m.dragging,
                            caged: m.caged,
                        })
                        .collect(),
                });
            }
        }

        let elapsed = frame_start.elapsed();
        if elapsed < FRAME_DURATION {
            std::thread::sleep(FRAME_DURATION - elapsed);
        }
    }

    host.studio.close();
    if control_port > 0 {
        let _ = std::fs::remove_file(&control_port_file);
    }
    if let Some(srv) = control_server {
        runtime.block_on(srv.stop());
    }
    bridge.shutdown();
    drop(ui);
    runtime.shutdown_timeout(Duration::from_millis(500));
    ExitCode::SUCCESS
}

/// Runs a headless end-to-end verification of core + win32 + engine + bridge + UI helpers.
pub fn run_headless_smoke(base_dir: &Path) -> ExitCode {
    let config = AiConfig::load_from_base_dir(base_dir);
    let messages = AiMessages::load_from_base_dir(base_dir);
    let img_root = base_dir.join("img/Asuna");
    let mascot_cfg = match MascotConfig::load_from_dir(&img_root.join("conf")) {
        Ok(c) => Arc::new(c),
        Err(err) => {
            eprintln!(
                "{}",
                messages.format(
                    "CliXmlLoadError",
                    "ERROR: failed to load mascot XML ({0}): {1}",
                    &[
                        &img_root.join("conf").display().to_string(),
                        &err.to_string()
                    ],
                )
            );
            return ExitCode::FAILURE;
        }
    };

    let work = Rect::new(0, 0, 1920, 1040);
    let mut mgr = MascotManager::with_seed(
        mascot_cfg,
        img_root.clone(),
        EnvironmentState::with_work_area(work),
        2026,
    );
    let id = match mgr.spawn_mascot(Point::new(600, 200), "Fall", false) {
        Ok(id) => id,
        Err(err) => {
            eprintln!(
                "{}",
                messages.format(
                    "CliSpawnError",
                    "ERROR: failed to spawn mascot: {0}",
                    &[&err.to_string()],
                )
            );
            return ExitCode::FAILURE;
        }
    };

    for i in 0..300u64 {
        mgr.tick(i * 40);
        if mgr.mascot(id).is_some_and(|m| m.anchor.y >= work.bottom()) {
            break;
        }
    }
    let landed_y = mgr.mascot(id).map(|m| m.anchor.y).unwrap_or(-1);

    let _ = mgr.set_behavior(id, "PlayGame");
    let mut tv_spawned = false;
    for i in 0..30u64 {
        for ev in mgr.tick(4000 + i * 40) {
            if matches!(
                ev,
                EngineEvent::MascotSpawned {
                    transient: true,
                    behavior,
                    ..
                } if behavior == "PlayGameTV"
            ) {
                tv_spawned = true;
            }
        }
    }

    let cage_frames = mgr
        .sprites_mut()
        .get_sheet(Path::new(&config.cage_sprites_sheet), 4, 3);
    mgr.set_custom_behavior(
        id,
        CustomBehavior::Caged(CagedState::new(cage_frames, Point::new(600, 1040), Some(1))),
    );
    let released_ok = mgr.release_cage(id);
    for i in 0..30u64 {
        mgr.tick(8000 + i * 40);
    }

    let eat_msg = build_eat_fallback_message(&[base_dir.join("old.tmp")], &messages);
    let weather_msg = build_weather_fallback_message(
        &WeatherSnapshot {
            condition: WeatherCondition::MildSun,
            temperature_c: 24.0,
            wmo_code: 0,
            date: chrono::Local::now().date_naive(),
        },
        &messages,
    );

    println!(
        "{}",
        messages.get(
            "CliSmokeHeader",
            "=== Headless E2E Smoke — Shimeji-Asuna (Rust) ==="
        )
    );
    println!("Fall landing  : y={landed_y} (floor={})", work.bottom());
    println!("PlayGame TV   : spawned={tv_spawned}");
    println!("Cage release  : ok={released_ok}");
    println!("Eat fallback  : {eat_msg}");
    println!("Weather msg   : {weather_msg}");

    if landed_y != work.bottom() || !tv_spawned || !released_ok {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// Runs a comprehensive 9-part validation of assets, animations, behaviors, UI, Win32,
/// loopback webhook, LoL/weather parsers, and live Ollama connectivity.
pub fn run_validate_all(base_dir: &Path) -> ExitCode {
    use std::collections::BTreeSet;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    use asuna_core::{parse_action_and_text, MoodSchedule, DEFAULT_SYSTEM_PROMPT};
    use asuna_engine::{ActionDef, ActionNode, ALPHA_CUTOFF};
    use asuna_integrations::{
        parse_open_meteo_json, LlmService, LocalWebhookServer, LolGameStateTracker,
    };
    use asuna_ui::{build_context_menu, MenuEntry};
    use asuna_win32::{MediaSessionProvider, WindowsSmtcMediaProvider};

    fn collect_poses(action: &ActionDef, out: &mut BTreeSet<(String, i32, i32)>) {
        for anim in &action.animations {
            for pose in &anim.poses {
                out.insert((pose.image.clone(), pose.image_anchor.x, pose.image_anchor.y));
            }
        }
        for child in &action.children {
            if let ActionNode::Inline(def) = child {
                collect_poses(def, out);
            }
        }
    }

    fn verify_bgra(bytes: &[u8]) -> bool {
        !bytes.is_empty()
            && bytes.len() % 4 == 0
            && bytes.chunks_exact(4).all(|px| {
                let [b, g, r, a] = [px[0], px[1], px[2], px[3]];
                (a == 0 || a >= ALPHA_CUTOFF) && b <= a && g <= a && r <= a
            })
    }

    fn initial_anchor(name: &str, work: Rect, ie: Rect) -> Point {
        let lower = name.to_ascii_lowercase();
        if lower.contains("ie") && lower.contains("ceiling") {
            Point::new(ie.x + ie.width / 2, ie.bottom())
        } else if lower.contains("ie") && lower.contains("right") {
            Point::new(ie.right(), ie.y + ie.height / 2)
        } else if lower.contains("ie") && (lower.contains("left") || lower.contains("wall")) {
            Point::new(ie.x, ie.y + ie.height / 2)
        } else if lower.contains("ie") {
            Point::new(ie.x + ie.width / 2, ie.y)
        } else if lower.contains("ceiling") {
            Point::new(work.x + work.width / 2, work.y)
        } else if lower.contains("right") && lower.contains("wall") {
            Point::new(work.right(), work.y + work.height / 2)
        } else if lower.contains("wall") {
            Point::new(work.x, work.y + work.height / 2)
        } else if lower.contains("fall") || lower.contains("thrown") || lower.contains("drag") {
            Point::new(work.x + work.width / 2, work.y + 180)
        } else {
            Point::new(work.x + work.width / 2, work.bottom())
        }
    }

    fn report(step: usize, label: &str, ok: bool, detail: &str) -> bool {
        let tag = if ok { "PASS" } else { "FAIL" };
        println!("[{step}/9] {tag} — {label}: {detail}");
        ok
    }

    let messages = AiMessages::load_from_base_dir(base_dir);
    println!(
        "{}",
        messages.get(
            "CliValHeader",
            "=== Full Validation — Shimeji-Asuna (Rust) ==="
        )
    );
    let mut passed = 0usize;

    // [1/9] Config + i18n + Mood + StickyNote + TrashGuard
    let config = AiConfig::load_from_base_dir(base_dir);
    let mood = MoodSchedule::load(
        base_dir.join(&config.mood_schedule_file),
        config.mood_schedule_enabled,
        &messages,
    );
    let sticky = StickyNoteStore::new(base_dir.join(&config.sticky_note_file));
    let guard = TrashSafetyGuard::new(base_dir);
    let root_blocked = !guard.check(guard.shimeji_root(), &messages).allowed;
    let sep = messages.get("AiLolTipJoinSeparator", " and ");
    let step1_ok = !messages.is_empty() && root_blocked && sep.contains(' ');
    if report(
        1,
        "Config & Core",
        step1_ok,
        &format!(
            "lang={:?} ({} chaves), sep={sep:?}, mood_blocks={}, sticky_exists={}, trash_root_blocked={root_blocked}",
            messages.active_language(),
            messages.len(),
            mood.blocks().len(),
            sticky.load().is_some()
        ),
    ) {
        passed += 1;
    }

    // Load XML once for steps [2..5]
    let img_root = base_dir.join("img/Asuna");
    let mascot_cfg = match MascotConfig::load_from_dir(&img_root.join("conf")) {
        Ok(c) => Arc::new(c),
        Err(err) => {
            eprintln!("[2/9] FAIL — XML: {err}");
            return ExitCode::FAILURE;
        }
    };
    let work = Rect::new(0, 0, 1920, 1040);

    // [2/9] All 71 pose PNGs + all 6 sheets + eat1..12 / eat_open_*
    let mut poses = BTreeSet::new();
    for action in mascot_cfg.actions.values() {
        collect_poses(action, &mut poses);
    }
    let mut sprites = asuna_engine::SpriteCache::new(img_root.clone());
    let mut bad_sprites = 0usize;
    for (img, ax, ay) in &poses {
        match sprites.get_pose_sprite(img, Point::new(*ax, *ay)) {
            Some(pair)
                if verify_bgra(&pair.left.premultiplied_bgra)
                    && verify_bgra(&pair.right.premultiplied_bgra) => {}
            _ => bad_sprites += 1,
        }
    }
    let cage_n = sprites
        .get_sheet(&base_dir.join(&config.cage_sprites_sheet), 4, 3)
        .len();
    let cursor_n = sprites
        .get_sheet(&base_dir.join(&config.cursor_sprites_sheet), 4, 2)
        .len();
    let sticky_n = sprites
        .get_sheet(&base_dir.join(&config.sticky_note_sprites_sheet), 2, 2)
        .len();
    let mood_n = sprites
        .get_sheet(&base_dir.join(&config.mood_sprites_sheet), 2, 2)
        .len();
    let weather_n = sprites
        .get_sheet(&base_dir.join(&config.weather_sprites_sheet), 2, 2)
        .len();
    let nudge_n = sprites
        .get_sheet(&base_dir.join(&config.window_nudge_sprites_sheet), 2, 2)
        .len();
    let eat_n = sprites
        .get_eat_sprites(Some(&base_dir.join(&config.eat_sprites_dir)))
        .len();
    let eat_open_n = sprites
        .get_eat_open_sprites(Some(&base_dir.join(&config.eat_sprites_dir)))
        .len();
    let step2_ok = bad_sprites == 0
        && poses.len() >= 71
        && cage_n == 12
        && cursor_n == 8
        && sticky_n == 4
        && mood_n == 4
        && weather_n == 4
        && nudge_n == 4
        && eat_n == 12
        && eat_open_n > 0;
    if report(
        2,
        &messages.get("CliValSpritesLabel", "Premultiplied BGRA sprites"),
        step2_ok,
        &format!(
            "poses={} (bad={bad_sprites}), cage={cage_n}, cursor={cursor_n}, sticky={sticky_n}, mood={mood_n}, weather={weather_n}, nudge={nudge_n}, eat={eat_n}, eat_open={eat_open_n}",
            poses.len()
        ),
    ) {
        passed += 1;
    }

    // [3/9] All 68 behaviors in behaviors.xml
    let ie = Rect::new(600, 400, 600, 400);
    let mut beh_failures = 0usize;
    for (idx, beh) in mascot_cfg.behaviors.iter().enumerate() {
        let mut env = EnvironmentState::with_work_area(work);
        env.update_active_window(Some(ie));
        let mut m = MascotManager::with_seed(
            Arc::clone(&mascot_cfg),
            img_root.clone(),
            env,
            200 + idx as u64,
        );
        let is_transient = matches!(beh.name.as_str(), "PlayGameDestroy" | "PlayGameTV");
        if let Ok(mid) =
            m.spawn_mascot(initial_anchor(&beh.name, work, ie), &beh.name, is_transient)
        {
            let mut rendered = false;
            let mut removed = false;
            for t in 0..80u64 {
                let evs = m.tick(t * 40);
                if evs.iter().any(
                    |e| matches!(e, EngineEvent::MascotRemoved { mascot_id } if *mascot_id == mid),
                ) {
                    removed = true;
                    break;
                }
                if m.mascot(mid).is_some_and(|x| x.current_frame.is_some()) {
                    rendered = true;
                }
            }
            if !is_transient && !removed && !rendered {
                beh_failures += 1;
            }
        } else {
            beh_failures += 1;
        }
    }
    let menu_count = mascot_cfg.visible_menu_behaviors().len();
    let step3_ok = beh_failures == 0 && mascot_cfg.behaviors.len() == 68 && menu_count == 13;
    if report(
        3,
        "Behaviors XML",
        step3_ok,
        &format!(
            "behaviors={}, menu={menu_count}, failures={beh_failures}",
            mascot_cfg.behaviors.len()
        ),
    ) {
        passed += 1;
    }

    // [4/9] All 8 custom behaviors with real sheets
    let mut cmgr = MascotManager::with_seed(
        Arc::clone(&mascot_cfg),
        img_root.clone(),
        EnvironmentState::with_work_area(work),
        999,
    );
    let floor = Point::new(800, work.bottom());
    let mut custom_ok = false;
    if let Ok(cid) = cmgr.spawn_mascot(floor, "StandUp", false) {
        let cage_f = cmgr
            .sprites_mut()
            .get_sheet(&base_dir.join(&config.cage_sprites_sheet), 4, 3);
        let cur_f =
            cmgr.sprites_mut()
                .get_sheet(&base_dir.join(&config.cursor_sprites_sheet), 4, 2);
        let eo_f = cmgr
            .sprites_mut()
            .get_eat_open_sprites(Some(&base_dir.join(&config.eat_sprites_dir)));
        let e_f = cmgr
            .sprites_mut()
            .get_eat_sprites(Some(&base_dir.join(&config.eat_sprites_dir)));
        let st_f =
            cmgr.sprites_mut()
                .get_sheet(&base_dir.join(&config.sticky_note_sprites_sheet), 2, 2);
        let mo_f = cmgr
            .sprites_mut()
            .get_sheet(&base_dir.join(&config.mood_sprites_sheet), 2, 2);
        let we_f =
            cmgr.sprites_mut()
                .get_sheet(&base_dir.join(&config.weather_sprites_sheet), 2, 2);
        let nu_f =
            cmgr.sprites_mut()
                .get_sheet(&base_dir.join(&config.window_nudge_sprites_sheet), 2, 2);

        cmgr.set_custom_behavior(
            cid,
            CustomBehavior::Caged(CagedState::new(cage_f, floor, Some(1))),
        );
        let dragged_out = cmgr.start_drag(cid, Point::new(800, 960));
        cmgr.release_drag(cid);

        cmgr.set_custom_behavior(
            cid,
            CustomBehavior::CursorInteraction(CursorInteractionState::new(
                cur_f,
                CursorMode::PushCursor,
                Some(Point::new(890, floor.y - 20)),
            )),
        );
        for t in 0..200u64 {
            cmgr.tick(1000 + t * 40);
        }
        let cur_done = cmgr
            .mascot(cid)
            .is_some_and(|m| m.custom_behavior.is_none());

        cmgr.set_custom_behavior(
            cid,
            CustomBehavior::EatAnticipate(EatAnticipateState::new(eo_f)),
        );
        let eo_near = cmgr.update_eat_anticipate_near(cid, Some(1100));
        let eo_close = cmgr.request_close_eat_anticipate(cid);
        for t in 0..40u64 {
            cmgr.tick(10_000 + t * 40);
        }

        cmgr.set_custom_behavior(cid, CustomBehavior::EatFile(EatFileState::new(e_f)));
        for t in 0..140u64 {
            cmgr.tick(12_000 + t * 40);
        }

        cmgr.set_custom_behavior(
            cid,
            CustomBehavior::HoldStickyNote(HoldStickyNoteState::new(st_f)),
        );
        let st_dismiss = cmgr.dismiss_sticky_note(cid);
        for t in 0..30u64 {
            cmgr.tick(18_000 + t * 40);
        }

        cmgr.set_custom_behavior(
            cid,
            CustomBehavior::MoodSprite(MoodSpriteState::new(mo_f[0..2].to_vec(), "StandUp".into())),
        );
        for t in 0..60u64 {
            cmgr.tick(20_000 + t * 40);
        }

        cmgr.set_custom_behavior(
            cid,
            CustomBehavior::WeatherSprite(WeatherSpriteState::new(we_f.first().cloned())),
        );
        for t in 0..80u64 {
            cmgr.tick(24_000 + t * 40);
        }

        cmgr.set_custom_behavior(
            cid,
            CustomBehavior::WindowNudge(WindowNudgeState::new(
                nu_f,
                WindowNudgeTarget {
                    target_rect: Rect::new(860, 500, 400, 300),
                    direction: 1,
                    step_count: 3,
                    step_px: STEP_PX,
                },
            )),
        );
        let mut nudge_done = false;
        for t in 0..140u64 {
            for ev in cmgr.tick(28_000 + t * 40) {
                if matches!(
                    ev,
                    EngineEvent::BehaviorEvent {
                        event: BehaviorEvent::NudgeCompleted,
                        ..
                    }
                ) {
                    nudge_done = true;
                }
            }
        }
        custom_ok = dragged_out && cur_done && eo_near && eo_close && st_dismiss && nudge_done;
    }
    if report(
        4,
        "8 custom behaviors",
        custom_ok,
        "cage+drag_out, cursor, eat_open, eat, sticky, mood, weather, nudge",
    ) {
        passed += 1;
    }

    // [5/9] Physics lifecycle (fall, walk, climb wall, throw into wall, PlayGame+TV)
    let mut pmgr = MascotManager::with_seed(
        Arc::clone(&mascot_cfg),
        img_root,
        EnvironmentState::with_work_area(work),
        2026,
    );
    let mut landed = false;
    let mut climbed = false;
    let mut wall_grab = false;
    let mut tv_spawned = false;
    if let Ok(pid) = pmgr.spawn_mascot(Point::new(600, 200), "Fall", false) {
        for t in 0..300u64 {
            pmgr.tick(t * 40);
            if pmgr
                .mascot(pid)
                .is_some_and(|m| m.anchor.y >= work.bottom())
            {
                landed = true;
                break;
            }
        }
        let _ = pmgr.set_behavior(pid, "PlayGame");
        for t in 0..30u64 {
            for ev in pmgr.tick(12_000 + t * 40) {
                if matches!(
                    ev,
                    EngineEvent::MascotSpawned {
                        transient: true,
                        behavior,
                        ..
                    } if behavior == "PlayGameTV"
                ) {
                    tv_spawned = true;
                }
            }
        }
        pmgr.start_drag(pid, Point::new(work.right() - 25, 420));
        pmgr.tick(14_000);
        pmgr.env_mut().cursor.dx = 30;
        pmgr.env_mut().cursor.dy = -2;
        pmgr.release_drag(pid);
        for t in 0..40u64 {
            pmgr.tick(14_040 + t * 40);
            if pmgr.mascot(pid).is_some_and(|m| {
                pmgr.env().is_on_work_right(m.anchor) && m.anchor.y < 1000 && m.look_right
            }) {
                wall_grab = true;
                break;
            }
        }
        pmgr.remove_mascot(pid);
    }
    if let Ok(cid) = pmgr.spawn_mascot(Point::new(work.x, 900), "ClimbAlongWall", false) {
        for t in 0..600u64 {
            pmgr.tick(20_000 + t * 40);
            if pmgr.mascot(cid).is_some_and(|m| m.anchor.y <= work.y + 40) {
                climbed = true;
                break;
            }
        }
    }
    let step5_ok = landed && climbed && wall_grab && tv_spawned;
    if report(
        5,
        &messages.get("CliValPhysicsLabel", "Physics & PlayGame+TV"),
        step5_ok,
        &format!(
            "landed={landed}, climbed={climbed}, wall_grab={wall_grab}, tv_spawned={tv_spawned}"
        ),
    ) {
        passed += 1;
    }

    // [6/9] Live Win32 DesktopUiHost + PT-BR menu + themed menu surface + settings/theme round-trip
    let settings = ShimejiSettings::load_from_path(&base_dir.join(DEFAULT_SETTINGS_PATH));
    let theme =
        ThemeConfig::load_from_path(&base_dir.join(DEFAULT_THEME_PATH), &settings.theme_preset);
    let visible = mascot_cfg.visible_menu_behaviors();
    let menu = build_context_menu(
        &messages,
        &visible,
        &settings,
        false,
        false,
        true,
        pmgr.primary_mascot().map(|m| m.id),
    );
    let menu_ok = menu
        .entries
        .iter()
        .any(|e| matches!(e, MenuEntry::Submenu { .. }));
    let (menu_surf, _menu_layout) = asuna_ui::render_menu_surface(
        &asuna_ui::FontRenderer::fallback_only(),
        &menu.entries,
        Some(0),
        &theme,
    );
    let themed_ok = !menu_surf.premultiplied_bgra.is_empty();
    let ui_ok = match DesktopUiHost::new(&base_dir.join("asuna.ico"), config.bubble_duration_ms()) {
        Ok(mut ui) => {
            ui.set_theme(theme);
            ui.sync_mascots(pmgr.mascots(), work);
            let bounds = pmgr.primary_mascot().map(|m| m.bounds());
            ui.show_bubble(
                &messages.get("CliValUiOk", "UI validation OK!"),
                Some(3000),
                bounds,
                work,
                1000,
            );
            let note_ok = ui
                .show_sticky_note(
                    &messages.get("CliValStickyNote", "Validation note"),
                    bounds,
                    work,
                )
                .is_some()
                && ui.has_sticky_note()
                && ui.active_sticky_text().is_some();
            ui.hide_sticky_note();
            ui.hide_bubble();
            let _ = ui.pump_events(2000);
            drop(ui);
            note_ok && menu_ok && themed_ok
        }
        Err(_) => false,
    };
    if report(
        6,
        "Win32 DesktopUiHost",
        ui_ok,
        &format!("layered_window/bubble/sticky/tray + menu_ok={menu_ok}"),
    ) {
        passed += 1;
    }

    // [7/9] Win32 OS integrations (foreground window, cursor, WindowNudgeService, WinRT SMTC)
    let win_api = WindowsNativeWindowApi::new();
    let fg_title = win_api.read_active_window_title();
    let pointer = WindowsPointerProvider::new().get_pointer_location();
    let media_info = WindowsSmtcMediaProvider::new().fetch_current_media();
    let media_line = media_info.format_display(&messages);
    let step7_ok = pointer.is_some();
    if report(
        7,
        &messages.get("CliValWin32Label", "Win32 integrations"),
        step7_ok,
        &format!(
            "fg='{fg_title}', pointer={pointer:?}, media='{}'",
            media_line.lines().next().unwrap_or("")
        ),
    ) {
        passed += 1;
    }

    // [8/9] Loopback LocalWebhookServer (/health + /event) + LoL + Weather parser
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let step8_ok = match runtime {
        Ok(rt) => rt.block_on(async {
            async fn http_exchange(port: u16, req: String) -> bool {
                let Ok(Ok(mut stream)) = tokio::time::timeout(
                    Duration::from_secs(2),
                    TcpStream::connect(("127.0.0.1", port)),
                )
                .await
                else {
                    return false;
                };
                if stream.write_all(req.as_bytes()).await.is_err() {
                    return false;
                }
                let mut buf = Vec::new();
                if tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut buf))
                    .await
                    .is_err()
                {
                    return false;
                }
                let text = String::from_utf8_lossy(&buf);
                text.contains("200 OK")
            }

            let received = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let rec_clone = Arc::clone(&received);
            let server = match LocalWebhookServer::start(
                0,
                Arc::new(move |_ev| {
                    rec_clone.store(true, std::sync::atomic::Ordering::SeqCst);
                    true
                }),
            )
            .await
            {
                Ok(s) => s,
                Err(_) => return false,
            };
            let port = server.bound_port();
            let health_req = format!(
                "GET /health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
            );
            let health_ok = http_exchange(port, health_req).await;

            let body = r#"{"type":"git_push","repo":"shimeji-asuna-rust","message":"validate"}"#;
            let event_req = format!(
                "POST /event HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let event_ok = http_exchange(port, event_req).await;
            server.stop().await;

            let lol_ok = LolGameStateTracker::evaluate_match_and_build(
                LolGameStateTracker::build_simulated_match_json(),
                &messages,
            )
            .is_some();
            let weather_ok = parse_open_meteo_json(
                r#"{"current":{"temperature_2m":24.5,"weather_code":0}}"#,
                chrono::Local::now().date_naive(),
            )
            .is_some();

            health_ok
                && event_ok
                && received.load(std::sync::atomic::Ordering::SeqCst)
                && lol_ok
                && weather_ok
        }),
        Err(_) => false,
    };
    if report(
        8,
        &messages.get("CliValWebhookLabel", "Loopback webhook + LoL + Weather"),
        step8_ok,
        "GET /health + POST /event + LolGameStateTracker + Open-Meteo parser",
    ) {
        passed += 1;
    }

    // [9/9] Live OpenAI-compatible LLM provider connectivity & ACTION|PHRASE check
    let step9_ok = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt.block_on(async {
            let svc = LlmService::new(config.clone());
            let init = svc.initialize().await;
            let llm_label = messages.get("CliValLlmLabel", "Live LLM (/chat/completions)");
            if !init.is_ok() {
                let detail = messages.format(
                    "CliValLlmUnavailable",
                    "unavailable ({0}): {1}",
                    &[&format!("{:?}", init.status), &init.detail],
                );
                report(9, &llm_label, false, &detail);
                svc.shutdown();
                return false;
            }
            match svc
                .ask(
                    DEFAULT_SYSTEM_PROMPT,
                    "Say a short friendly greeting in Portuguese in ACTION|PHRASE format.",
                )
                .await
            {
                Ok(reply) => {
                    let parsed = parse_action_and_text(Some(&reply.content), &messages);
                    let detail = format!(
                        "provider='{}', model='{}', action={:?}, valid={}, text='{}'",
                        reply.provider_name,
                        reply.model,
                        parsed.action,
                        parsed.valid_format,
                        parsed.text
                    );
                    report(9, &llm_label, true, &detail);
                    svc.shutdown();
                    true
                }
                Err(err) => {
                    report(
                        9,
                        &llm_label,
                        false,
                        &messages.format(
                            "CliValLlmQueryErr",
                            "query error: {0}",
                            &[&err.to_string()],
                        ),
                    );
                    svc.shutdown();
                    false
                }
            }
        }),
        Err(err) => report(
            9,
            &messages.get("CliValLlmLabel", "Live LLM (/chat/completions)"),
            false,
            &format!("tokio error: {err}"),
        ),
    };
    if step9_ok {
        passed += 1;
    }

    let _ = win_api.get_work_area(true);
    println!(
        "{}",
        messages.format(
            "CliValResult",
            "=== Result: {0}/9 checks PASS ===",
            &[&passed.to_string()],
        )
    );
    if passed == 9 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_ui_command(
    cmd: UiCommand,
    running: &mut bool,
    mgr: &mut MascotManager,
    ui: &mut DesktopUiHost,
    bridge: &crate::bridge::BridgeHandle,
    host: &mut HostState,
    win_api: &WindowsNativeWindowApi,
    sticky_store: &StickyNoteStore,
    work_area: Rect,
    now_ms: u64,
    throw_vel: (i32, i32),
) {
    match cmd {
        UiCommand::Exit => {
            *running = false;
        }
        UiCommand::SpawnAnother => {
            let x =
                work_area.x + rand::thread_rng().gen_range(160..(work_area.width - 160).max(161));
            let _ = mgr.spawn_mascot(Point::new(x, work_area.y + 80), "Fall", false);
        }
        UiCommand::FollowCursor => {
            let active = mgr.toggle_follow_cursor();
            ui.set_following_cursor(active);
        }
        UiCommand::ReduceToOne => {
            mgr.reduce_to_one();
        }
        UiCommand::RestoreWindows => {
            host.restore_moved_windows(win_api);
        }
        UiCommand::OpenSettings => {
            host.studio
                .open(StudioMode::Settings, &host.base_dir, host.control_port);
        }
        UiCommand::OpenStats => {
            host.studio
                .open(StudioMode::Stats, &host.base_dir, host.control_port);
        }
        UiCommand::OpenTrayPanel(_) => {
            host.studio
                .open(StudioMode::TrayPanel, &host.base_dir, host.control_port);
        }
        UiCommand::TogglePause => {
            mgr.set_paused(!mgr.is_paused());
        }
        UiCommand::ToggleAllowed(flag) => {
            host.settings.toggle_allowed(flag);
            host.save_settings();
            mgr.set_policy(BehaviorPolicy::from_settings(&host.settings));
        }
        UiCommand::RestoreAllowedDefaults => {
            host.settings.restore_allowed_defaults();
            host.save_settings();
            mgr.set_policy(BehaviorPolicy::from_settings(&host.settings));
        }
        UiCommand::SetLanguage(lang) => {
            host.settings.language = lang;
            host.save_settings();
            host.messages = Arc::new(AiMessages::load_for_language(
                &host.base_dir,
                &host.settings.language,
            ));
        }
        UiCommand::SetBehavior { mascot_id, name } => {
            if let Some(id) = mascot_id.or_else(|| mgr.primary_mascot().map(|m| m.id)) {
                let _ = mgr.trigger_behavior_for_test(id, &name);
                ui.set_following_cursor(mgr.is_following_cursor());
            }
        }
        UiCommand::DismissMascot(id) => {
            mgr.remove_mascot(id);
            if mgr.primary_mascot().is_none() {
                *running = false;
            }
        }
        UiCommand::DismissOthers(keep_id) | UiCommand::DismissAllOthers(keep_id) => {
            mgr.dismiss_others(keep_id);
        }
        UiCommand::DragStart { mascot_id, cursor } => {
            let was_caged = mgr.start_drag(mascot_id, cursor);
            if was_caged {
                let keys = ["AiCageReleased1", "AiCageReleased2"];
                let defs = [
                    "Free!! Finally got out of that cage!",
                    "Phew, freedom! Do not lock me in there again~",
                ];
                let i = rand::thread_rng().gen_range(0..keys.len());
                let text = host.messages.get(keys[i], defs[i]);
                let bounds = mgr.mascot(mascot_id).map(|m| m.bounds());
                ui.show_bubble(&text, Some(5000), bounds, work_area, now_ms);
            }
        }
        UiCommand::DragMove { .. } => {
            // Cursor position and smoothed throw velocity are updated once per frame tick.
        }
        UiCommand::DragEnd { mascot_id } => {
            mgr.env_mut().cursor.dx = throw_vel.0;
            mgr.env_mut().cursor.dy = throw_vel.1;
            mgr.release_drag(mascot_id);
        }
        UiCommand::BubbleClicked => {
            ui.hide_bubble();
        }
        UiCommand::StickyNoteClicked(local_pt) => {
            if ui.is_sticky_close_hit(local_pt) {
                handle_ui_command(
                    UiCommand::StickyNoteDismissClicked,
                    running,
                    mgr,
                    ui,
                    bridge,
                    host,
                    win_api,
                    sticky_store,
                    work_area,
                    now_ms,
                    throw_vel,
                );
            }
        }
        UiCommand::EvaluateLol => {
            bridge.evaluate_lol_now();
        }
        UiCommand::ReconnectOllama => {
            let bounds = mgr.primary_mascot().map(|m| m.bounds());
            let msg = host
                .messages
                .get("AiReconnecting", "Trying to reconnect my brain (Ollama)...");
            ui.show_bubble(&msg, Some(4000), bounds, work_area, now_ms);
            bridge.reconnect_ollama();
        }
        UiCommand::PromptStickyNote | UiCommand::MiddleClickMascot(_) => {
            let mascot_name = host.settings.active_mascot_name();
            let title = host
                .messages
                .get("AiStickyPromptTitle", &format!("{mascot_name} Sticky Note"));
            let prompt = host.messages.get(
                "AiStickyPromptMessage",
                &format!("Enter a quick reminder for {mascot_name} to hold:"),
            );
            let initial = ui.active_sticky_text().unwrap_or("");
            let ok_label = host.messages.get("DialogOk", "OK");
            let cancel_label = host.messages.get("DialogCancel", "Cancel");
            if let Some(text) =
                prompt_sticky_note_localized(&title, &prompt, initial, &ok_label, &cancel_label)
            {
                if asuna_core::normalize_note_text(&text).is_empty() {
                    if ui.has_sticky_note() {
                        handle_ui_command(
                            UiCommand::StickyNoteDismissClicked,
                            running,
                            mgr,
                            ui,
                            bridge,
                            host,
                            win_api,
                            sticky_store,
                            work_area,
                            now_ms,
                            throw_vel,
                        );
                    }
                } else {
                    activate_sticky_note(
                        &text,
                        true,
                        sticky_store,
                        mgr,
                        ui,
                        &host.config,
                        work_area,
                    );
                }
            }
        }
        UiCommand::DismissStickyNote | UiCommand::StickyNoteDismissClicked => {
            let _ = sticky_store.clear();
            ui.hide_sticky_note();
            if let Some(id) = mgr.primary_mascot().map(|m| m.id) {
                mgr.dismiss_sticky_note(id);
            }
            let bounds = mgr.primary_mascot().map(|m| m.bounds());
            let msg = host
                .messages
                .get("AiStickyDoneBubble", "Task done! Put the sticky note away~");
            ui.show_bubble(&msg, Some(4500), bounds, work_area, now_ms);
        }
        UiCommand::ToggleCage => {
            if let Some(id) = mgr.primary_mascot().map(|m| m.id) {
                if !mgr.release_cage(id) {
                    let anchor = mgr.mascot(id).map(|m| m.anchor).unwrap_or_default();
                    let cage_path = host.config.resolve_sheet_path(
                        &host.base_dir,
                        &host.img_root,
                        &host.config.cage_sprites_sheet,
                        "cage_sheet.png",
                    );
                    let frames = mgr.sprites_mut().get_sheet(&cage_path, 4, 3);
                    mgr.set_custom_behavior(
                        id,
                        CustomBehavior::Caged(CagedState::new(frames, anchor, None)),
                    );
                    let keys = ["AiCageTrapped1", "AiCageTrapped2", "AiCageTrapped3"];
                    let defs = [
                        "Hey!! Why did you lock me in a cage?! Let me out!",
                        "Nooo! I am trapped! Click here and pull me out of this cage~",
                        "Hmph! Are you really putting me in timeout in here?!",
                    ];
                    let i = rand::thread_rng().gen_range(0..keys.len());
                    let msg = host.messages.get(keys[i], defs[i]);
                    let bounds = mgr.primary_mascot().map(|m| m.bounds());
                    ui.show_bubble(&msg, Some(5500), bounds, work_area, now_ms);
                }
            }
        }
        UiCommand::FilesDragEnter => {
            trigger_eat_anticipate(mgr, &host.config, None);
        }
        UiCommand::FilesDragLeave => {
            close_eat_anticipate(mgr);
        }
        UiCommand::FilesDropped(paths) => {
            bridge.process_dropped_files(paths);
        }
        UiCommand::TextDropped(text) => {
            activate_sticky_note(&text, true, sticky_store, mgr, ui, &host.config, work_area);
        }
        UiCommand::TrayMenuRequested(pos) => {
            let primary_id = mgr.primary_mascot().map(|m| m.id);
            let is_caged = is_primary_caged(mgr);
            let is_paused = mgr.is_paused();
            let visible = mgr.visible_menu_behaviors();
            let msgs = Arc::clone(&host.messages);
            let settings_snap = host.settings.clone();
            if let Some(chosen) = ui.show_context_menu(
                pos,
                work_area,
                &msgs,
                &visible,
                &settings_snap,
                is_paused,
                is_caged,
                primary_id,
            ) {
                handle_ui_command(
                    chosen,
                    running,
                    mgr,
                    ui,
                    bridge,
                    host,
                    win_api,
                    sticky_store,
                    work_area,
                    now_ms,
                    throw_vel,
                );
            }
        }
        UiCommand::MascotMenuRequested { mascot_id, cursor } => {
            let is_caged = mgr
                .mascot(mascot_id)
                .is_some_and(|m| matches!(m.custom_behavior, Some(CustomBehavior::Caged(_))));
            let is_paused = mgr.is_paused();
            let visible = mgr.visible_menu_behaviors();
            let msgs = Arc::clone(&host.messages);
            let settings_snap = host.settings.clone();
            if let Some(chosen) = ui.show_context_menu(
                cursor,
                work_area,
                &msgs,
                &visible,
                &settings_snap,
                is_paused,
                is_caged,
                Some(mascot_id),
            ) {
                handle_ui_command(
                    chosen,
                    running,
                    mgr,
                    ui,
                    bridge,
                    host,
                    win_api,
                    sticky_store,
                    work_area,
                    now_ms,
                    throw_vel,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_bridge_effect(
    effect: BridgeEffect,
    mgr: &mut MascotManager,
    ui: &mut DesktopUiHost,
    config: &AiConfig,
    messages: &AiMessages,
    active_nudge: &mut Option<(NudgePlan, String)>,
    work_area: Rect,
    now_ms: u64,
) {
    let bounds = mgr.primary_mascot().map(|m| m.bounds());
    match effect {
        BridgeEffect::ShowBubble { text, duration_ms } => {
            ui.show_bubble(&text, duration_ms, bounds, work_area, now_ms);
        }
        BridgeEffect::ApplyAiReply {
            action,
            text,
            duration_ms,
        } => {
            apply_ai_action_safely(mgr, action);
            if let Some(t) = text {
                ui.show_bubble(&t, duration_ms, bounds, work_area, now_ms);
            }
        }
        BridgeEffect::TriggerMood { animation, text } => {
            if let Some(id) = mgr.primary_mascot().map(|m| m.id) {
                if !is_primary_blocked(mgr) {
                    let all =
                        mgr.sprites_mut()
                            .get_sheet(Path::new(&config.mood_sprites_sheet), 2, 2);
                    let norm = animation.trim().to_ascii_uppercase();
                    if norm == "MOOD_STRETCH" && all.len() >= 2 {
                        mgr.set_custom_behavior(
                            id,
                            CustomBehavior::MoodSprite(MoodSpriteState::new(
                                all[0..2].to_vec(),
                                "StandUp".into(),
                            )),
                        );
                    } else if norm == "MOOD_YAWN" && all.len() >= 4 {
                        mgr.set_custom_behavior(
                            id,
                            CustomBehavior::MoodSprite(MoodSpriteState::new(
                                all[2..4].to_vec(),
                                "Sleep".into(),
                            )),
                        );
                    } else {
                        let fallback = MoodSpriteState::resolve_fallback_behavior_name(
                            &norm,
                            &mgr.config().behavior_names(),
                        );
                        let _ = mgr.set_behavior(id, fallback);
                    }
                }
            }
            if !text.is_empty() {
                ui.show_bubble(&text, Some(7500), bounds, work_area, now_ms);
            }
        }
        BridgeEffect::TriggerWeather { condition, text } => {
            if let Some(id) = mgr.primary_mascot().map(|m| m.id) {
                if !is_primary_blocked(mgr) {
                    let all =
                        mgr.sprites_mut()
                            .get_sheet(Path::new(&config.weather_sprites_sheet), 2, 2);
                    let frame = all.get(condition.sheet_index()).cloned();
                    mgr.set_custom_behavior(
                        id,
                        CustomBehavior::WeatherSprite(WeatherSpriteState::new(frame)),
                    );
                }
            }
            ui.show_bubble(&text, Some(7500), bounds, work_area, now_ms);
        }
        BridgeEffect::TriggerWindowNudge { plan, speech } => {
            if let Some(id) = mgr.primary_mascot().map(|m| m.id) {
                if !is_primary_blocked(mgr) {
                    let frames = mgr.sprites_mut().get_sheet(
                        Path::new(&config.window_nudge_sprites_sheet),
                        2,
                        2,
                    );
                    let target = WindowNudgeTarget {
                        target_rect: plan.target.rect,
                        direction: plan.direction,
                        step_count: plan.step_target_xs.len(),
                        step_px: STEP_PX,
                    };
                    *active_nudge = Some((plan, speech));
                    mgr.set_custom_behavior(
                        id,
                        CustomBehavior::WindowNudge(WindowNudgeState::new(frames, target)),
                    );
                }
            }
        }
        BridgeEffect::FilesProcessed {
            eaten,
            rejected_reason,
            ..
        } => {
            if let Some(reason) = rejected_reason {
                close_eat_anticipate(mgr);
                let msg = messages.format(
                    "AiDropRejected",
                    "No way, I am not eating that! ({0})",
                    &[&reason],
                );
                ui.show_bubble(&msg, Some(7000), bounds, work_area, now_ms);
                return;
            }
            if !eaten.is_empty() {
                if let Some(id) = mgr.primary_mascot().map(|m| m.id) {
                    let frames = mgr
                        .sprites_mut()
                        .get_eat_sprites(Some(Path::new(&config.eat_sprites_dir)));
                    if !frames.is_empty() {
                        mgr.set_custom_behavior(
                            id,
                            CustomBehavior::EatFile(EatFileState::new(frames)),
                        );
                    } else {
                        let fallback = EatFileState::resolve_fallback_behavior_name(
                            &mgr.config().behavior_names(),
                        );
                        let _ = mgr.set_behavior(id, fallback);
                    }
                }
            }
        }
    }
}

fn handle_cursor_event(
    ev: CursorEvent,
    mgr: &mut MascotManager,
    ui: &mut DesktopUiHost,
    config: &AiConfig,
    messages: &AiMessages,
    work_area: Rect,
    now_ms: u64,
) {
    let Some(id) = mgr.primary_mascot().map(|m| m.id) else {
        return;
    };
    let (mode, target, msg) = match ev {
        CursorEvent::DizzyTriggered(pt) => {
            let keys = ["AiCursorDizzy1", "AiCursorDizzy2", "AiCursorDizzy3"];
            let defs = [
                "Hey, stop spinning that mouse! I am getting dizzy~",
                "Whoa! Everything is spinning, slow down with that cursor!",
                "So dizzy! Are you trying to hypnotize me?!",
            ];
            let i = rand::thread_rng().gen_range(0..keys.len());
            (CursorMode::Dizzy, pt, messages.get(keys[i], defs[i]))
        }
        CursorEvent::PushCursorTriggered(pt) => {
            let keys = ["AiCursorPush1", "AiCursorPush2", "AiCursorPush3"];
            let defs = [
                "Hey, why is that cursor just sitting there? Shoo!",
                "*pokes cursor* Back to work, lazy mouse~",
                "What is this tiny arrow doing here? Let me push it aside!",
            ];
            let i = rand::thread_rng().gen_range(0..keys.len());
            (CursorMode::PushCursor, pt, messages.get(keys[i], defs[i]))
        }
    };

    let frames = mgr
        .sprites_mut()
        .get_sheet(Path::new(&config.cursor_sprites_sheet), 4, 2);
    if frames.len() >= 8 {
        mgr.set_custom_behavior(
            id,
            CustomBehavior::CursorInteraction(CursorInteractionState::new(
                frames,
                mode,
                Some(target),
            )),
        );
    } else {
        let fallback = CursorInteractionState::resolve_fallback_behavior_name(
            mode,
            &mgr.config().behavior_names(),
        );
        let _ = mgr.set_behavior(id, fallback);
    }
    let bounds = mgr.primary_mascot().map(|m| m.bounds());
    ui.show_bubble(&msg, Some(5000), bounds, work_area, now_ms);
}

fn activate_sticky_note(
    raw_text: &str,
    persist: bool,
    store: &StickyNoteStore,
    mgr: &mut MascotManager,
    ui: &mut DesktopUiHost,
    config: &AiConfig,
    work_area: Rect,
) {
    let bounds = mgr.primary_mascot().map(|m| m.bounds());
    let Some(clean) = ui.show_sticky_note(raw_text, bounds, work_area) else {
        return;
    };
    if persist {
        let _ = store.save(&clean);
    }
    if let Some(id) = mgr.primary_mascot().map(|m| m.id) {
        if !is_primary_caged(mgr) {
            let frames =
                mgr.sprites_mut()
                    .get_sheet(Path::new(&config.sticky_note_sprites_sheet), 2, 2);
            mgr.set_custom_behavior(
                id,
                CustomBehavior::HoldStickyNote(HoldStickyNoteState::new(frames)),
            );
        }
    }
}

fn trigger_eat_anticipate(mgr: &mut MascotManager, config: &AiConfig, cursor_x: Option<i32>) {
    let Some(id) = mgr.primary_mascot().map(|m| m.id) else {
        return;
    };
    if mgr.update_eat_anticipate_near(id, cursor_x) {
        return;
    }
    if let Some(m) = mgr.mascot(id) {
        if matches!(
            m.custom_behavior,
            Some(CustomBehavior::EatFile(_)) | Some(CustomBehavior::Caged(_))
        ) {
            return;
        }
    }
    if is_primary_blocked(mgr) {
        return;
    }
    let frames = mgr
        .sprites_mut()
        .get_eat_open_sprites(Some(Path::new(&config.eat_sprites_dir)));
    if !frames.is_empty() {
        mgr.set_custom_behavior(
            id,
            CustomBehavior::EatAnticipate(EatAnticipateState::new(frames)),
        );
        let _ = mgr.update_eat_anticipate_near(id, cursor_x);
    }
}

fn close_eat_anticipate(mgr: &mut MascotManager) {
    if let Some(id) = mgr.primary_mascot().map(|m| m.id) {
        let _ = mgr.request_close_eat_anticipate(id);
    }
}

fn apply_ai_action_safely(mgr: &mut MascotManager, action: AiAction) {
    if is_primary_blocked(mgr) {
        return;
    }
    let Some(m) = mgr.primary_mascot() else {
        return;
    };
    let id = m.id;
    let anchor = m.anchor;
    let cur_beh = m.current_behavior.as_str();

    // Never override behavior when climbing walls/ceilings or airborne (bubble still renders).
    if !mgr.env().is_on_any_floor(anchor) {
        return;
    }

    // Avoid interrupting active locomotion with purely stationary idle AI replies.
    let is_locomotion = cur_beh.starts_with("Walk")
        || cur_beh.starts_with("Run")
        || cur_beh.starts_with("Dash")
        || cur_beh.starts_with("Grab")
        || cur_beh.starts_with("Climb")
        || cur_beh.starts_with("Jump");
    let is_idle_action = matches!(
        action,
        AiAction::Wave | AiAction::Stand | AiAction::Sit | AiAction::Sleep
    );
    if is_locomotion && is_idle_action {
        return;
    }

    let _ = mgr.set_behavior(id, action.behavior_name());
}

fn is_primary_caged(mgr: &MascotManager) -> bool {
    mgr.primary_mascot()
        .is_some_and(|m| matches!(m.custom_behavior, Some(CustomBehavior::Caged(_))))
}

fn is_primary_blocked(mgr: &MascotManager) -> bool {
    let Some(m) = mgr.primary_mascot() else {
        return true;
    };
    if m.dragging || m.removed || m.custom_behavior.is_some() {
        return true;
    }
    UNINTERRUPTABLE_BEHAVIORS
        .iter()
        .any(|b| m.current_behavior == *b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_manager() -> MascotManager {
        let img = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("img")
            .join("Asuna");
        let cfg = Arc::new(MascotConfig::load_from_dir(&img.join("conf")).unwrap());
        let env = EnvironmentState::with_work_area(Rect::new(0, 0, 1920, 1040));
        MascotManager::with_seed(cfg, img, env, 42)
    }

    #[test]
    fn apply_ai_action_safely_preserves_locomotion_and_wall_states() {
        let mut mgr = test_manager();
        let id = mgr
            .spawn_mascot(Point::new(800, 1040), "WalkAlongWorkAreaFloor", false)
            .unwrap();

        // Idle AI replies must not interrupt active walking
        apply_ai_action_safely(&mut mgr, AiAction::Wave);
        assert_eq!(
            mgr.mascot(id).unwrap().current_behavior,
            "WalkAlongWorkAreaFloor"
        );
        apply_ai_action_safely(&mut mgr, AiAction::Sit);
        assert_eq!(
            mgr.mascot(id).unwrap().current_behavior,
            "WalkAlongWorkAreaFloor"
        );

        // Non-idle AI actions may still upgrade walking to running
        apply_ai_action_safely(&mut mgr, AiAction::Run);
        assert_eq!(
            mgr.mascot(id).unwrap().current_behavior,
            "RunAlongWorkAreaFloor"
        );

        // Idle AI reply applies normally when grounded and standing still
        mgr.set_behavior(id, "StandUp").unwrap();
        apply_ai_action_safely(&mut mgr, AiAction::Sit);
        assert_eq!(mgr.mascot(id).unwrap().current_behavior, "SitDown");

        // Never override behavior when mascot is on a wall
        mgr.remove_mascot(id);
        let wall_id = mgr
            .spawn_mascot(Point::new(1920, 500), "HoldOntoWall", false)
            .unwrap();
        apply_ai_action_safely(&mut mgr, AiAction::Sit);
        assert_eq!(
            mgr.mascot(wall_id).unwrap().current_behavior,
            "HoldOntoWall"
        );
    }
}
