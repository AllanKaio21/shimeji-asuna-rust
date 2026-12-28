//! Modern `eframe`/`egui` Tray Control Panel, Settings Studio, Theme & Menu Designer,
//! Behavior Policy editor, and Live Stats window styled to match Shimeji-Asuna.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use asuna_core::{
    AiConfig, AiMessages, AiProviderConfig, AllowedFlag, MoodBlock, MoodSchedule, RgbaColor,
    ScalingFilter, ShimejiSettings, ThemeConfig, ThemePreset, DEFAULT_CONFIG_PATH,
    DEFAULT_SETTINGS_PATH, DEFAULT_THEME_PATH,
};
use asuna_integrations::{
    build_geocoding_url, parse_geocoding_json, parse_installed_models, GeoLocation,
    OpenAiCompatibleClient,
};
use asuna_win32::{is_shimeji_startup_enabled, set_shimeji_run_on_startup};
use eframe::egui::{
    self, Color32, ColorImage, Margin, RichText, Rounding, Stroke, TextureHandle, Vec2,
};
use serde::{Deserialize, Serialize};

/// Startup mode for the Studio subprocess.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudioMode {
    TrayPanel,
    Settings,
    Stats,
}

impl StudioMode {
    pub fn from_arg(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "panel" | "tray" => Self::TrayPanel,
            "stats" | "info" => Self::Stats,
            _ => Self::Settings,
        }
    }

    pub fn as_arg(self) -> &'static str {
        match self {
            Self::TrayPanel => "panel",
            Self::Settings => "settings",
            Self::Stats => "stats",
        }
    }
}

/// Live telemetry snapshot served by the main mascot host at `GET /state`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StudioMascotRow {
    pub id: u64,
    pub behavior: String,
    pub x: i32,
    pub y: i32,
    pub transient: bool,
    pub dragging: bool,
    pub caged: bool,
}

/// Aggregate runtime snapshot returned by the main mascot process.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StudioSnapshot {
    pub total_mascots: usize,
    pub primary_count: usize,
    pub transient_count: usize,
    pub paused: bool,
    #[serde(default)]
    pub following_cursor: bool,
    pub fps: f32,
    pub ollama_status: String,
    pub ollama_detail: String,
    pub lol_in_game: bool,
    pub webhook_port: u16,
    pub last_weather: String,
    pub last_media: String,
    pub recent_logs: Vec<String>,
    pub mascots: Vec<StudioMascotRow>,
}

/// Control commands sent from Studio to the main mascot host via `POST /command`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum StudioCommand {
    ReloadAll,
    SpawnAnother,
    FollowCursor,
    ReduceToOne,
    RestoreWindows,
    TogglePause,
    DismissAll,
    EvaluateLol,
    ReconnectOllama,
    ToggleCage,
    SetBehavior { name: String },
    ToggleAllowed { flag: AllowedFlag },
    RestoreAllowedDefaults,
    SetLanguage { language: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    Behaviors,
    Windows,
    AiConfig,
    MoodSchedule,
    ThemeDesigner,
    StatsAbout,
}

/// Launches the `eframe`/`egui` Studio window.
pub fn run_studio(
    mode: StudioMode,
    base_dir: PathBuf,
    control_port: Option<u16>,
    behavior_names: Vec<String>,
) -> Result<(), String> {
    ShimejiSettings::ensure_default_files(&base_dir);
    let settings = ShimejiSettings::load_from_path(&base_dir.join(DEFAULT_SETTINGS_PATH));
    let theme =
        ThemeConfig::load_from_path(&base_dir.join(DEFAULT_THEME_PATH), &settings.theme_preset);
    let ai_config = AiConfig::load_from_base_dir(&base_dir);
    let messages = AiMessages::load_for_language(&base_dir, &settings.language);
    let mood_blocks = MoodSchedule::load(
        base_dir.join(&ai_config.mood_schedule_file),
        ai_config.mood_schedule_enabled,
        &messages,
    )
    .blocks()
    .to_vec();
    let image_sets = ShimejiSettings::discover_image_sets(&base_dir);
    let languages = AiMessages::available_languages(&base_dir);
    let app_title = settings.display_app_title();
    let run_on_startup = is_shimeji_startup_enabled(&app_title);
    let weather_city_query = ai_config.weather_city.clone();

    let (title, initial_size) = match mode {
        StudioMode::TrayPanel => (format!("{app_title} — Painel"), [344.0, 590.0]),
        StudioMode::Settings | StudioMode::Stats => {
            (format!("{app_title} — Configurações"), [980.0, 700.0])
        }
    };

    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size(initial_size)
        .with_min_inner_size(if mode == StudioMode::TrayPanel {
            [320.0, 500.0]
        } else {
            [820.0, 580.0]
        })
        .with_title(title.clone())
        .with_always_on_top();
    if let Some(icon) = load_window_icon(&base_dir, &settings) {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let control_port = control_port.or_else(discover_live_control_port);
    let app_state = StudioApp {
        mode,
        active_tab: if mode == StudioMode::Stats {
            SettingsTab::StatsAbout
        } else {
            SettingsTab::General
        },
        base_dir,
        control_port,
        settings,
        theme,
        ai_config,
        messages,
        mood_blocks,
        image_sets,
        languages,
        behavior_names,
        behavior_search: String::new(),
        new_whitelist: String::new(),
        new_blacklist: String::new(),
        panel_show_allowed: false,
        panel_show_lang: false,
        run_on_startup,
        installed_models: Vec::new(),
        weather_city_query,
        city_results: Vec::new(),
        city_search_rx: None,
        city_search_status: None,
        status_toast: None,
        ollama_test_rx: None,
        ollama_test_status: None,
        provider_test_rx: None,
        provider_test_status: None,
        snapshot: StudioSnapshot::default(),
        last_poll: Instant::now() - Duration::from_secs(5),
        avatar_tex: None,
        avatar_set_key: String::new(),
        applied_theme_sig: None,
    };

    eframe::run_native(
        &title,
        options,
        Box::new(move |cc| {
            configure_system_fonts(&cc.egui_ctx);
            Ok(Box::new(app_state))
        }),
    )
    .map_err(|e| format!("eframe error: {e}"))
}

struct StudioApp {
    mode: StudioMode,
    active_tab: SettingsTab,
    base_dir: PathBuf,
    control_port: Option<u16>,
    settings: ShimejiSettings,
    theme: ThemeConfig,
    ai_config: AiConfig,
    messages: AiMessages,
    mood_blocks: Vec<MoodBlock>,
    image_sets: Vec<String>,
    languages: Vec<String>,
    behavior_names: Vec<String>,
    behavior_search: String,
    new_whitelist: String,
    new_blacklist: String,
    panel_show_allowed: bool,
    panel_show_lang: bool,
    run_on_startup: bool,
    installed_models: Vec<String>,
    weather_city_query: String,
    city_results: Vec<GeoLocation>,
    city_search_rx: Option<Receiver<Result<Vec<GeoLocation>, String>>>,
    city_search_status: Option<String>,
    status_toast: Option<(String, Instant)>,
    ollama_test_rx: Option<Receiver<(String, Vec<String>)>>,
    ollama_test_status: Option<String>,
    provider_test_rx: Option<Receiver<(usize, String)>>,
    provider_test_status: Option<(usize, String)>,
    snapshot: StudioSnapshot,
    last_poll: Instant,
    avatar_tex: Option<TextureHandle>,
    avatar_set_key: String,
    applied_theme_sig: Option<String>,
}

impl StudioApp {
    fn ensure_avatar(&mut self, ctx: &egui::Context) {
        let dir = self.settings.active_mascot_dir(&self.base_dir);
        let key = dir.to_string_lossy().to_string();
        if self.avatar_set_key == key {
            return;
        }
        self.avatar_set_key = key;
        self.avatar_tex = None;
        let candidates = [dir.join("shime1.png"), self.base_dir.join("img/icon.png")];
        for path in candidates {
            if path.is_file() {
                if let Ok(img) = image::open(&path) {
                    let rgba = img.to_rgba8();
                    let size = [rgba.width() as usize, rgba.height() as usize];
                    let color_img = ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                    self.avatar_tex = Some(ctx.load_texture(
                        "mascot_avatar",
                        color_img,
                        egui::TextureOptions::LINEAR,
                    ));
                    return;
                }
            }
        }
    }

    fn apply_theme_visuals(&mut self, ctx: &egui::Context) {
        let sig = format!(
            "{:?}-{}-{}-{}-{}-{}",
            self.theme.preset,
            self.theme.primary1.to_hex_rgb(),
            self.theme.secondary3.to_hex_rgb(),
            self.theme.text_color.to_hex_rgb(),
            self.theme.corner_radius as i32,
            self.theme.font_size as i32
        );
        if self.applied_theme_sig.as_deref() == Some(sig.as_str()) {
            return;
        }
        self.applied_theme_sig = Some(sig);

        let mut visuals = if self.theme.is_dark() {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };

        let bg = to_c32(self.theme.secondary3);
        let panel = to_c32(self.theme.secondary2);
        let p1 = to_c32(self.theme.primary1);
        let p3 = to_c32(self.theme.primary3);
        let s1 = to_c32(self.theme.secondary1);
        let txt = to_c32(self.theme.text_color);
        let list_bg = to_c32(self.theme.list_bg);
        let radius = self.theme.corner_radius.clamp(2.0, 16.0);
        let cr = Rounding::same(radius);
        let widget_cr = Rounding::same((radius * 0.65).clamp(2.0, 12.0));

        visuals.window_fill = bg;
        visuals.panel_fill = bg;
        visuals.extreme_bg_color = list_bg;
        visuals.faint_bg_color = panel;
        visuals.override_text_color = Some(txt);
        visuals.selection.bg_fill = p3;
        visuals.selection.stroke = Stroke::new(2.0, p1);
        visuals.window_rounding = cr;

        visuals.widgets.noninteractive.bg_fill = panel;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, s1);
        visuals.widgets.noninteractive.rounding = widget_cr;
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, txt);

        visuals.widgets.inactive.bg_fill = list_bg;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.2, s1);
        visuals.widgets.inactive.rounding = widget_cr;
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, txt);

        visuals.widgets.hovered.bg_fill = p3;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.5, p1);
        visuals.widgets.hovered.rounding = widget_cr;
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.5, p1);

        visuals.widgets.active.bg_fill = p1;
        visuals.widgets.active.bg_stroke = Stroke::new(1.5, p1);
        visuals.widgets.active.rounding = widget_cr;
        visuals.widgets.active.fg_stroke = Stroke::new(1.5, Color32::WHITE);

        ctx.set_visuals(visuals);

        let body_px = self.theme.font_size.max(14.0);
        ctx.style_mut(|style| {
            style.spacing.item_spacing = Vec2::new(10.0, 10.0);
            style.spacing.button_padding = Vec2::new(14.0, 8.0);
            style.spacing.interact_size = Vec2::new(56.0, 32.0);
            style.spacing.slider_width = 250.0;
            style.spacing.combo_width = 240.0;
            style.spacing.text_edit_width = 320.0;
            style.spacing.icon_width = 18.0;
            style.spacing.icon_spacing = 8.0;
            style
                .text_styles
                .insert(egui::TextStyle::Heading, egui::FontId::proportional(18.0));
            style
                .text_styles
                .insert(egui::TextStyle::Body, egui::FontId::proportional(body_px));
            style
                .text_styles
                .insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));
            style
                .text_styles
                .insert(egui::TextStyle::Small, egui::FontId::proportional(12.5));
            style
                .text_styles
                .insert(egui::TextStyle::Monospace, egui::FontId::monospace(13.5));
        });
    }

    fn poll_snapshot(&mut self) {
        if self.last_poll.elapsed() < Duration::from_millis(900) {
            return;
        }
        self.last_poll = Instant::now();
        let Some(port) = self.control_port.or_else(discover_live_control_port) else {
            return;
        };
        self.control_port = Some(port);
        if let Some(json) = http_get_loopback(port, "/state") {
            if let Ok(snap) = serde_json::from_str::<StudioSnapshot>(&json) {
                self.snapshot = snap;
            }
        }
    }

    fn send_command(&mut self, cmd: StudioCommand) -> bool {
        let Ok(body) = serde_json::to_string(&cmd) else {
            return false;
        };
        let port = self.control_port.or_else(discover_live_control_port);
        if let Some(p) = port {
            self.control_port = Some(p);
            if http_post_loopback(p, "/command", &body) {
                return true;
            }
        }
        // Retry once after re-discovering a restarted host's control port
        if let Some(p) = discover_live_control_port() {
            self.control_port = Some(p);
            if http_post_loopback(p, "/command", &body) {
                return true;
            }
        }
        false
    }

    fn set_toast(&mut self, msg: impl Into<String>) {
        self.status_toast = Some((msg.into(), Instant::now()));
    }

    fn save_all(&mut self) -> bool {
        self.settings.theme_preset = self.theme.preset.id().to_string();
        let r1 = self
            .settings
            .save_to_path(&self.base_dir.join(DEFAULT_SETTINGS_PATH));
        let r2 = self
            .theme
            .save_to_path(&self.base_dir.join(DEFAULT_THEME_PATH));
        let r3 = self
            .ai_config
            .save_to_path(&self.base_dir.join(DEFAULT_CONFIG_PATH));
        let r3b = self
            .ai_config
            .save_providers_to_path(&self.base_dir.join(&self.ai_config.ai_providers_file));
        let r4 = MoodSchedule::save_blocks_to_path(
            &self.mood_blocks,
            &self.base_dir.join(&self.ai_config.mood_schedule_file),
        );
        match (r1, r2, r3, r3b, r4) {
            (Ok(()), Ok(()), Ok(()), Ok(()), Ok(())) => {
                if self.run_on_startup {
                    if let Ok(exe) = std::env::current_exe() {
                        let app_title = self.settings.display_app_title();
                        let _ = set_shimeji_run_on_startup(&app_title, &exe, &self.base_dir, true);
                    }
                }
                self.messages =
                    AiMessages::load_for_language(&self.base_dir, &self.settings.language);
                self.send_command(StudioCommand::ReloadAll);
                self.set_toast("Configurações salvas e aplicadas ao vivo!");
                true
            }
            (e1, e2, e3, e3b, e4) => {
                self.set_toast(format!(
                    "Erro ao salvar: {:?} {:?} {:?} {:?} {:?}",
                    e1.err(),
                    e2.err(),
                    e3.err(),
                    e3b.err(),
                    e4.err()
                ));
                false
            }
        }
    }

    fn switch_to_mode(&mut self, ctx: &egui::Context, new_mode: StudioMode) {
        self.mode = new_mode;
        match new_mode {
            StudioMode::TrayPanel => {
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(330.0, 560.0)));
            }
            StudioMode::Settings => {
                self.active_tab = SettingsTab::General;
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(940.0, 680.0)));
            }
            StudioMode::Stats => {
                self.active_tab = SettingsTab::StatsAbout;
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(940.0, 680.0)));
            }
        }
    }

    fn poll_ollama_test(&mut self) {
        if let Some(ref rx) = self.ollama_test_rx {
            if let Ok((result, models)) = rx.try_recv() {
                self.ollama_test_status = Some(result);
                if !models.is_empty() {
                    self.installed_models = models;
                }
                self.ollama_test_rx = None;
            }
        }
        if let Some(ref rx) = self.provider_test_rx {
            if let Ok((idx, msg)) = rx.try_recv() {
                self.provider_test_status = Some((idx, msg));
                self.provider_test_rx = None;
            }
        }
        if let Some(ref rx) = self.city_search_rx {
            if let Ok(res) = rx.try_recv() {
                match res {
                    Ok(list) if !list.is_empty() => {
                        self.city_search_status =
                            Some(format!("{} cidade(s) encontrada(s)", list.len()));
                        self.city_results = list;
                    }
                    Ok(_) => {
                        self.city_results.clear();
                        self.city_search_status = Some("Nenhuma cidade encontrada.".into());
                    }
                    Err(err) => {
                        self.city_results.clear();
                        self.city_search_status = Some(err);
                    }
                }
                self.city_search_rx = None;
            }
        }
    }

    fn trigger_ollama_test(&mut self) {
        let url = self.ai_config.ollama_url.clone();
        let (tx, rx) = mpsc::channel();
        self.ollama_test_rx = Some(rx);
        self.ollama_test_status = Some("Conectando e listando modelos...".into());
        std::thread::spawn(move || {
            let res = test_and_list_ollama_models(&url);
            let _ = tx.send(res);
        });
    }

    fn trigger_provider_test(&mut self, idx: usize) {
        let Some(provider) = self.ai_config.ai_providers.get(idx).cloned() else {
            return;
        };
        let timeout_secs = self.ai_config.ai_timeout_seconds.clamp(1, 30) as u64;
        let max_tokens = self.ai_config.ai_max_tokens.clamp(16, 128);
        let temperature = self.ai_config.ai_temperature;
        let (tx, rx) = mpsc::channel();
        self.provider_test_rx = Some(rx);
        self.provider_test_status = Some((idx, "Testando /chat/completions...".into()));
        std::thread::spawn(move || {
            let msg =
                test_openai_provider_blocking(&provider, max_tokens, temperature, timeout_secs);
            let _ = tx.send((idx, msg));
        });
    }

    fn trigger_city_search(&mut self) {
        let query = self.weather_city_query.trim().to_string();
        if query.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.city_search_rx = Some(rx);
        self.city_search_status = Some("Buscando cidade...".into());
        std::thread::spawn(move || {
            let _ = tx.send(search_city_blocking(&query));
        });
    }

    fn render_tray_panel(&mut self, ctx: &egui::Context) {
        let p1 = to_c32(self.theme.primary1);
        let panel_bg = to_c32(self.theme.secondary2);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::default()
                    .fill(to_c32(self.theme.secondary3))
                    .inner_margin(Margin::same(14.0)),
            )
            .show(ctx, |ui| {
                // Header Card
                egui::Frame::default()
                    .fill(panel_bg)
                    .stroke(Stroke::new(1.0, to_c32(self.theme.secondary1)))
                    .rounding(Rounding::same(12.0))
                    .inner_margin(Margin::same(10.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if let Some(ref tex) = self.avatar_tex {
                                ui.add(
                                    egui::Image::new(tex)
                                        .max_size(Vec2::new(48.0, 48.0))
                                        .rounding(Rounding::same(10.0)),
                                );
                            }
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(self.settings.display_app_title())
                                        .size(18.0)
                                        .strong()
                                        .color(p1),
                                );
                                let status = if self.control_port.is_some() {
                                    format!(
                                        "{} ativa(s) • Ollama: {}",
                                        self.snapshot.total_mascots,
                                        if self.snapshot.ollama_status.is_empty() {
                                            "..."
                                        } else {
                                            &self.snapshot.ollama_status
                                        }
                                    )
                                } else {
                                    "Modo standalone".into()
                                };
                                ui.label(RichText::new(status).size(11.5));
                            });
                        });
                    });

                ui.add_space(10.0);

                egui::ScrollArea::vertical().show(ui, |ui| {
                    let bw = ui.available_width();
                    let bh = 36.0;

                    if full_btn(ui, bw, bh, "Chamar Shimeji", true, &self.theme) {
                        self.send_command(StudioCommand::SpawnAnother);
                    }
                    let follow_label = if self.snapshot.following_cursor {
                        "Seguir o cursor ✓"
                    } else {
                        "Seguir o cursor"
                    };
                    if full_btn(
                        ui,
                        bw,
                        bh,
                        follow_label,
                        self.snapshot.following_cursor,
                        &self.theme,
                    ) && !self.send_command(StudioCommand::FollowCursor)
                    {
                        self.set_toast(
                            "Não foi possível conectar ao Shimeji em execução. Abra o shimeji.exe primeiro.",
                        );
                    }
                    if full_btn(ui, bw, bh, "Reduzir para um", false, &self.theme) {
                        self.send_command(StudioCommand::ReduceToOne);
                    }
                    if full_btn(ui, bw, bh, "Restaurar janelas", false, &self.theme) {
                        self.send_command(StudioCommand::RestoreWindows);
                    }

                    ui.separator();

                    let allowed_label = if self.panel_show_allowed {
                        "Comportamentos permitidos ▾"
                    } else {
                        "Comportamentos permitidos ▸"
                    };
                    if full_btn(ui, bw, bh, allowed_label, false, &self.theme) {
                        self.panel_show_allowed = !self.panel_show_allowed;
                    }
                    if self.panel_show_allowed {
                        egui::Frame::default()
                            .fill(to_c32(self.theme.list_bg))
                            .stroke(Stroke::new(1.0, to_c32(self.theme.secondary1)))
                            .rounding(Rounding::same(8.0))
                            .inner_margin(Margin::same(8.0))
                            .show(ui, |ui| {
                                for (flag, label) in [
                                    (AllowedFlag::Breeding, "Reprodução / Clonagem"),
                                    (AllowedFlag::Transients, "Transientes (TV)"),
                                    (AllowedFlag::Transformation, "Transformação"),
                                    (AllowedFlag::Throwing, "Jogar janelas"),
                                    (AllowedFlag::Sounds, "Efeitos sonoros"),
                                    (AllowedFlag::Multiscreen, "Múltiplas telas"),
                                ] {
                                    let mut checked = self.settings.get_allowed(flag);
                                    if ui.checkbox(&mut checked, label).changed() {
                                        self.settings.toggle_allowed(flag);
                                        let _ = self.settings.save_to_path(
                                            &self.base_dir.join(DEFAULT_SETTINGS_PATH),
                                        );
                                        self.send_command(StudioCommand::ReloadAll);
                                    }
                                }
                            });
                    }

                    if full_btn(ui, bw, bh, "Escolher Shimeji...", false, &self.theme) {
                        self.switch_to_mode(ctx, StudioMode::Settings);
                        self.active_tab = SettingsTab::General;
                    }
                    if full_btn(ui, bw, bh, "Configurações...", true, &self.theme) {
                        self.switch_to_mode(ctx, StudioMode::Settings);
                    }

                    let lang_label = if self.panel_show_lang {
                        format!("Idioma ({}) ▾", self.settings.language)
                    } else {
                        format!("Idioma ({}) ▸", self.settings.language)
                    };
                    if full_btn(ui, bw, bh, &lang_label, false, &self.theme) {
                        self.panel_show_lang = !self.panel_show_lang;
                    }
                    if self.panel_show_lang {
                        ui.horizontal_wrapped(|ui| {
                            let langs = self.languages.clone();
                            for lang in langs {
                                let selected = self.settings.language == lang;
                                if ui.selectable_label(selected, &lang).clicked() {
                                    self.settings.language = lang.clone();
                                    let _ = self
                                        .settings
                                        .save_to_path(&self.base_dir.join(DEFAULT_SETTINGS_PATH));
                                    self.send_command(StudioCommand::ReloadAll);
                                }
                            }
                        });
                    }

                    ui.separator();

                    let pause_label = if self.snapshot.paused {
                        "Retomar animações"
                    } else {
                        "Pausar animações"
                    };
                    if full_btn(ui, bw, bh, pause_label, false, &self.theme) {
                        self.send_command(StudioCommand::TogglePause);
                    }
                    if full_btn(ui, bw, bh, "Dispensar todos (Sair)", false, &self.theme) {
                        self.send_command(StudioCommand::DismissAll);
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            });
    }

    fn render_studio(&mut self, ctx: &egui::Context) {
        let p1 = to_c32(self.theme.primary1);
        let side_bg = to_c32(self.theme.secondary2);
        let border_c = to_c32(self.theme.secondary1);

        // Bottom Footer Bar
        egui::TopBottomPanel::bottom("studio_footer")
            .frame(
                egui::Frame::default()
                    .fill(side_bg)
                    .stroke(Stroke::new(1.0, border_c))
                    .inner_margin(Margin::symmetric(14.0, 10.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Restaurar padrão").clicked() {
                        match self.active_tab {
                            SettingsTab::ThemeDesigner => {
                                self.theme = ThemeConfig::from_preset(ThemePreset::AsunaCrimson);
                                self.applied_theme_sig = None;
                            }
                            SettingsTab::Behaviors => {
                                self.settings.restore_allowed_defaults();
                            }
                            SettingsTab::AiConfig => {
                                self.ai_config = AiConfig::default();
                            }
                            _ => {
                                self.settings = ShimejiSettings::default();
                            }
                        }
                        self.set_toast("Valores padrão restaurados (clique em Aplicar/Salvar).");
                    }

                    if let Some((ref msg, when)) = self.status_toast {
                        if when.elapsed() < Duration::from_secs(5) {
                            ui.add_space(12.0);
                            ui.label(RichText::new(msg).color(p1).strong());
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let save_btn = egui::Button::new(
                            RichText::new("Salvar e Fechar")
                                .color(Color32::WHITE)
                                .strong(),
                        )
                        .fill(p1)
                        .min_size(Vec2::new(124.0, 30.0));
                        if ui.add(save_btn).clicked() && self.save_all() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        if ui
                            .add(egui::Button::new("Aplicar").min_size(Vec2::new(86.0, 30.0)))
                            .clicked()
                        {
                            self.save_all();
                        }
                        if ui
                            .add(egui::Button::new("Cancelar").min_size(Vec2::new(86.0, 30.0)))
                            .clicked()
                        {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    });
                });
            });

        // Left Sidebar with Asuna Avatar & Navigation
        egui::SidePanel::left("studio_sidebar")
            .exact_width(224.0)
            .resizable(false)
            .frame(
                egui::Frame::default()
                    .fill(side_bg)
                    .stroke(Stroke::new(1.0, border_c))
                    .inner_margin(Margin::same(16.0)),
            )
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    if let Some(ref tex) = self.avatar_tex {
                        ui.add(
                            egui::Image::new(tex)
                                .max_size(Vec2::new(76.0, 76.0))
                                .rounding(Rounding::same(14.0)),
                        );
                    }
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(self.settings.display_app_title())
                            .size(17.0)
                            .strong()
                            .color(p1),
                    );
                    ui.label(RichText::new("Configurações • Rust").size(11.5));
                });

                ui.add_space(14.0);
                ui.separator();
                ui.add_space(6.0);

                for (tab, label) in [
                    (SettingsTab::General, "Geral"),
                    (SettingsTab::Behaviors, "Comportamentos & Ações"),
                    (SettingsTab::Windows, "Janelas Interativas"),
                    (SettingsTab::AiConfig, "IA & ai_config"),
                    (SettingsTab::MoodSchedule, "Humor (Horários)"),
                    (SettingsTab::ThemeDesigner, "Tema & Menu"),
                    (SettingsTab::StatsAbout, "Estatísticas & Sobre"),
                ] {
                    let selected = self.active_tab == tab;
                    let btn = egui::Button::new(RichText::new(label).strong().color(if selected {
                        Color32::WHITE
                    } else {
                        to_c32(self.theme.text_color)
                    }))
                    .fill(if selected { p1 } else { Color32::TRANSPARENT })
                    .min_size(Vec2::new(ui.available_width(), 34.0));
                    if ui.add(btn).clicked() {
                        self.active_tab = tab;
                    }
                    ui.add_space(3.0);
                }
            });

        // Main Content Area
        egui::CentralPanel::default()
            .frame(
                egui::Frame::default()
                    .fill(to_c32(self.theme.secondary3))
                    .inner_margin(Margin::same(18.0)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| match self.active_tab {
                    SettingsTab::General => self.tab_general(ui),
                    SettingsTab::Behaviors => self.tab_behaviors(ui),
                    SettingsTab::Windows => self.tab_windows(ui),
                    SettingsTab::AiConfig => self.tab_ai_config(ui),
                    SettingsTab::MoodSchedule => self.tab_mood_schedule(ui),
                    SettingsTab::ThemeDesigner => self.tab_theme_designer(ui),
                    SettingsTab::StatsAbout => self.tab_stats_about(ui),
                });
            });
    }

    fn tab_general(&mut self, ui: &mut egui::Ui) {
        let mut pending_toast: Option<String> = None;
        section_title(ui, "Configurações Gerais", &self.theme);
        card(ui, &self.theme, |ui| {
            ui.checkbox(
                &mut self.settings.always_show_chooser,
                "Sempre mostrar \"Escolher Shimeji\" ao iniciar",
            );
            ui.checkbox(
                &mut self.settings.always_show_info,
                "Sempre mostrar tela de informações",
            );
            if ui
                .checkbox(&mut self.run_on_startup, "Iniciar com o Windows")
                .changed()
            {
                if let Ok(exe) = std::env::current_exe() {
                    let app_title = self.settings.display_app_title();
                    match set_shimeji_run_on_startup(
                        &app_title,
                        &exe,
                        &self.base_dir,
                        self.run_on_startup,
                    ) {
                        Ok(()) => {
                            let msg = if self.run_on_startup {
                                format!("Inicialização automática ativada como \"{app_title}\".")
                            } else {
                                "Inicialização automática desativada.".to_string()
                            };
                            pending_toast = Some(msg);
                        }
                        Err(err) => {
                            pending_toast =
                                Some(format!("Falha ao configurar inicialização: {err}"));
                        }
                    }
                }
            }
            ui.add_space(6.0);
            form_grid(ui, "general_form_grid", |ui| {
                ui.label("Nome exibido:");
                styled_text_edit(
                    ui,
                    &mut self.settings.shimeji_name_override,
                    "Ex: Asuna, Miku, Rem...",
                    280.0,
                );
                ui.end_row();

                ui.label("Idioma:");
                egui::ComboBox::from_id_salt("lang_combo")
                    .selected_text(&self.settings.language)
                    .width(240.0)
                    .show_ui(ui, |ui| {
                        let langs = self.languages.clone();
                        for l in langs {
                            ui.selectable_value(&mut self.settings.language, l.clone(), l);
                        }
                    });
                ui.end_row();

                ui.label("Conjunto de imagens:");
                let cur = self
                    .settings
                    .active_shimeji
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "Asuna".into());
                egui::ComboBox::from_id_salt("imgset_combo")
                    .selected_text(&cur)
                    .width(240.0)
                    .show_ui(ui, |ui| {
                        let sets = self.image_sets.clone();
                        for s in sets {
                            if ui.selectable_label(cur == s, &s).clicked() {
                                self.settings.active_shimeji = vec![s];
                            }
                        }
                    });
                ui.end_row();
            });
        });

        if let Some(msg) = pending_toast {
            self.set_toast(msg);
        }

        ui.add_space(14.0);
        section_title(ui, "Aparência do Mascote (Aplicação ao Vivo)", &self.theme);
        card(ui, &self.theme, |ui| {
            form_grid(ui, "appearance_grid", |ui| {
                ui.label("Opacidade:");
                let mut op = self.settings.opacity as f32;
                if ui
                    .add(egui::Slider::new(&mut op, 10.0..=100.0).suffix("%"))
                    .changed()
                {
                    self.settings.opacity = op.round() as u8;
                }
                ui.end_row();

                ui.label("Escala:");
                ui.add(
                    egui::Slider::new(&mut self.settings.scaling, 0.5..=4.0)
                        .step_by(0.1)
                        .suffix("x"),
                );
                ui.end_row();
            });
            ui.add_space(6.0);
            ui.label(RichText::new("Filtro de redimensionamento:").strong());
            ui.horizontal(|ui| {
                ui.radio_value(
                    &mut self.settings.filter,
                    ScalingFilter::Nearest,
                    ScalingFilter::Nearest.display_name_pt(),
                );
                ui.radio_value(
                    &mut self.settings.filter,
                    ScalingFilter::Bicubic,
                    ScalingFilter::Bicubic.display_name_pt(),
                );
                ui.radio_value(
                    &mut self.settings.filter,
                    ScalingFilter::Hqx,
                    ScalingFilter::Hqx.display_name_pt(),
                );
            });
        });

        ui.add_space(14.0);
        section_title(ui, "Modo Janela (Opcional)", &self.theme);
        card(ui, &self.theme, |ui| {
            ui.checkbox(
                &mut self.settings.windowed_mode,
                "Ativar modo janela (confinar Shimeji em uma área)",
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                num_field(
                    ui,
                    "Largura",
                    egui::DragValue::new(&mut self.settings.windowed_width)
                        .range(320..=3840)
                        .suffix(" px"),
                );
                num_field(
                    ui,
                    "Altura",
                    egui::DragValue::new(&mut self.settings.windowed_height)
                        .range(240..=2160)
                        .suffix(" px"),
                );
                ui.label("Cor fundo:");
                styled_text_edit(ui, &mut self.settings.windowed_bg_hex, "#FFF9F2", 120.0);
            });
        });
    }

    fn tab_behaviors(&mut self, ui: &mut egui::Ui) {
        section_title(ui, "Comportamentos Permitidos (Categorias)", &self.theme);
        card(ui, &self.theme, |ui| {
            ui.columns(2, |cols| {
                cols[0].checkbox(
                    &mut self.settings.breeding,
                    "Reprodução / Clonagem (Mysterious Shadow)",
                );
                cols[0].checkbox(
                    &mut self.settings.transients,
                    "Transientes (TV do PlayGame)",
                );
                cols[0].checkbox(&mut self.settings.transformation, "Transformação");
                cols[1].checkbox(&mut self.settings.throwing, "Jogar / empurrar janelas");
                cols[1].checkbox(&mut self.settings.sounds, "Efeitos sonoros");
                cols[1].checkbox(&mut self.settings.multiscreen, "Múltiplas telas");
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("Desativar clonagem rápido").clicked() {
                    self.settings.breeding = false;
                    self.settings
                        .disabled_behaviors
                        .insert("Mysterious Shadow".into());
                }
                if ui.button("Permitir todos").clicked() {
                    self.settings.restore_allowed_defaults();
                }
                ui.label(format!(
                    "{} ação(ões) desativada(s) individualmente",
                    self.settings.disabled_behaviors.len()
                ));
            });
        });

        ui.add_space(12.0);
        section_title(
            ui,
            "Controle Individual por Ação (behaviors.xml)",
            &self.theme,
        );
        let theme_copy = self.theme.clone();
        let mut test_behavior: Option<String> = None;
        card(ui, &theme_copy, |ui| {
            ui.horizontal(|ui| {
                ui.label("Buscar ação:");
                let search_w = (ui.available_width() - 105.0).max(160.0);
                styled_text_edit(
                    ui,
                    &mut self.behavior_search,
                    "Ex: PlayGame, dormir, sombra...",
                    search_w,
                );
                if ui.button("Limpar").clicked() {
                    self.behavior_search.clear();
                }
            });
            ui.add_space(6.0);

            let needle = self.behavior_search.trim().to_ascii_lowercase();
            let names = self.behavior_names.clone();

            egui::ScrollArea::vertical()
                .max_height(340.0)
                .show(ui, |ui| {
                    for name in names {
                        let label = self.messages.get(&name, &name);
                        if !needle.is_empty()
                            && !name.to_ascii_lowercase().contains(&needle)
                            && !label.to_ascii_lowercase().contains(&needle)
                        {
                            continue;
                        }
                        egui::Frame::default()
                            .fill(to_c32(theme_copy.secondary2))
                            .rounding(Rounding::same(8.0))
                            .inner_margin(Margin::symmetric(10.0, 5.0))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let mut enabled =
                                        !self.settings.disabled_behaviors.contains(&name);
                                    let display = if label != name {
                                        format!("{label}  ({name})")
                                    } else {
                                        name.clone()
                                    };
                                    if ui.checkbox(&mut enabled, display).changed() {
                                        if enabled {
                                            self.settings.disabled_behaviors.remove(&name);
                                        } else {
                                            self.settings.disabled_behaviors.insert(name.clone());
                                        }
                                    }
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.button("Testar").clicked() {
                                                test_behavior = Some(name.clone());
                                            }
                                        },
                                    );
                                });
                            });
                    }
                });
        });
        if let Some(name) = test_behavior {
            if self.send_command(StudioCommand::SetBehavior { name: name.clone() }) {
                self.set_toast(format!(
                    "Executando '{name}' em {}!",
                    self.settings.active_mascot_name()
                ));
            } else {
                self.set_toast(
                    "Não foi possível conectar ao Shimeji em execução. Abra o shimeji.exe primeiro.",
                );
            }
        }
    }

    fn tab_windows(&mut self, ui: &mut egui::Ui) {
        section_title(
            ui,
            "Janelas Interativas (Whitelist / Blacklist)",
            &self.theme,
        );
        card(ui, &self.theme, |ui| {
            ui.label(
                "Lista de permissões: títulos que contêm qualquer termo abaixo viram chão/parede. Deixe vazio para aceitar todas as janelas não bloqueadas.",
            );
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 120.0).max(200.0);
                styled_text_edit(
                    ui,
                    &mut self.new_whitelist,
                    "Ex: Chrome, VS Code, Discord...",
                    w,
                );
                if ui.button("Adicionar").clicked() {
                    let t = self.new_whitelist.trim().to_string();
                    if !t.is_empty() && !self.settings.interactive_windows.contains(&t) {
                        self.settings.interactive_windows.push(t);
                        self.new_whitelist.clear();
                    }
                }
            });
            ui.add_space(4.0);
            let mut remove_wl = None;
            for (i, item) in self.settings.interactive_windows.iter().enumerate() {
                if chip_row(ui, item, &self.theme) {
                    remove_wl = Some(i);
                }
            }
            if let Some(i) = remove_wl {
                self.settings.interactive_windows.remove(i);
            }
        });

        ui.add_space(14.0);
        card(ui, &self.theme, |ui| {
            ui.label("Lista de bloqueios (sempre ignoradas — tem prioridade sobre a whitelist):");
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 120.0).max(200.0);
                styled_text_edit(ui, &mut self.new_blacklist, "Ex: BongoCat, Overlay...", w);
                if ui.button("Adicionar").clicked() {
                    let t = self.new_blacklist.trim().to_string();
                    if !t.is_empty() && !self.settings.interactive_windows_blacklist.contains(&t) {
                        self.settings.interactive_windows_blacklist.push(t);
                        self.new_blacklist.clear();
                    }
                }
            });
            ui.add_space(4.0);
            let mut remove_bl = None;
            for (i, item) in self
                .settings
                .interactive_windows_blacklist
                .iter()
                .enumerate()
            {
                if chip_row(ui, item, &self.theme) {
                    remove_bl = Some(i);
                }
            }
            if let Some(i) = remove_bl {
                self.settings.interactive_windows_blacklist.remove(i);
            }
        });
    }

    fn tab_ai_config(&mut self, ui: &mut egui::Ui) {
        section_title(
            ui,
            "IA Unificada (OpenAI /chat/completions — Multi-Provedor com Fallback)",
            &self.theme,
        );
        let theme_copy = self.theme.clone();
        let mut do_test_ollama = false;
        let mut do_reconnect_ollama = false;
        let mut test_provider_idx: Option<usize> = None;
        let mut move_up_idx: Option<usize> = None;
        let mut move_down_idx: Option<usize> = None;
        let mut remove_idx: Option<usize> = None;
        let installed_snapshot = self.installed_models.clone();
        let p_status = self.provider_test_status.clone();

        card(ui, &theme_copy, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.ai_config.enabled, "Ativar cérebro IA");
                if ui.button("Detectar modelos Ollama").clicked() {
                    do_test_ollama = true;
                }
                if ui.button("Reconectar no mascote").clicked() {
                    do_reconnect_ollama = true;
                }
                if let Some(ref status) = self.ollama_test_status {
                    ui.label(RichText::new(status).strong());
                }
            });
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                num_field(
                    ui,
                    "Cooldown",
                    egui::DragValue::new(&mut self.ai_config.cooldown_seconds)
                        .range(5..=3600)
                        .suffix(" s"),
                );
                num_field(
                    ui,
                    "Timeout",
                    egui::DragValue::new(&mut self.ai_config.ai_timeout_seconds)
                        .range(1..=60)
                        .suffix(" s"),
                );
                num_field(
                    ui,
                    "Max tokens",
                    egui::DragValue::new(&mut self.ai_config.ai_max_tokens).range(16..=512),
                );
                num_field(
                    ui,
                    "Temperatura",
                    egui::DragValue::new(&mut self.ai_config.ai_temperature)
                        .range(0.0..=2.0)
                        .speed(0.05),
                );
            });
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Personalidade / System Prompt (opcional — use {name} para o nome do mascote):",
                )
                .strong(),
            );
            styled_multiline(
                ui,
                &mut self.ai_config.system_prompt,
                "Deixe vazio para usar a personalidade padrão localizada...",
                4,
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "Arquivo de provedores: {}  (suporta comentários // e variáveis env:NOME_DA_VAR)",
                    self.ai_config.ai_providers_file
                ))
                .size(12.0),
            );
        });

        ui.add_space(12.0);
        section_title(
            ui,
            "Lista Ordenada de Provedores (Fallback Automático)",
            &self.theme,
        );
        card(ui, &theme_copy, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Adicionar preset:").strong());
                if ui.button("+ Gemini (AI Studio)").clicked() {
                    self.ai_config
                        .ai_providers
                        .push(AiProviderConfig::preset_gemini());
                }
                if ui.button("+ OpenRouter").clicked() {
                    self.ai_config
                        .ai_providers
                        .push(AiProviderConfig::preset_openrouter());
                }
                if ui.button("+ Groq").clicked() {
                    self.ai_config
                        .ai_providers
                        .push(AiProviderConfig::preset_groq());
                }
                if ui.button("+ Cerebras").clicked() {
                    self.ai_config
                        .ai_providers
                        .push(AiProviderConfig::preset_cerebras());
                }
                if ui.button("+ Ollama Local").clicked() {
                    self.ai_config
                        .ai_providers
                        .push(AiProviderConfig::preset_ollama(&self.ai_config.model));
                }
            });
            ui.add_space(8.0);

            let total = self.ai_config.ai_providers.len();
            for (idx, provider) in self.ai_config.ai_providers.iter_mut().enumerate() {
                egui::Frame::default()
                    .fill(to_c32(theme_copy.secondary2))
                    .stroke(Stroke::new(1.0, to_c32(theme_copy.secondary1)))
                    .rounding(Rounding::same(10.0))
                    .inner_margin(Margin::same(12.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(format!("#{}", idx + 1))
                                    .strong()
                                    .color(to_c32(theme_copy.primary1)),
                            );
                            ui.checkbox(&mut provider.enabled, "Ativo");
                            ui.label(RichText::new(provider.api_key_status_label()).size(12.0));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.button("Remover").clicked() {
                                        remove_idx = Some(idx);
                                    }
                                    if ui.button("Testar").clicked() {
                                        test_provider_idx = Some(idx);
                                    }
                                    if idx + 1 < total && ui.button("↓").clicked() {
                                        move_down_idx = Some(idx);
                                    }
                                    if idx > 0 && ui.button("↑").clicked() {
                                        move_up_idx = Some(idx);
                                    }
                                },
                            );
                        });
                        ui.add_space(4.0);
                        form_grid(ui, &format!("provider_grid_{idx}"), |ui| {
                            ui.label("Nome:");
                            styled_text_edit(
                                ui,
                                &mut provider.name,
                                "ex: gemini, groq, ollama",
                                240.0,
                            );
                            ui.end_row();

                            ui.label("Base URL:");
                            let url_w = (ui.available_width() - 8.0).max(260.0);
                            styled_text_edit(
                                ui,
                                &mut provider.base_url,
                                "https://.../chat/completions",
                                url_w,
                            );
                            ui.end_row();

                            ui.label("Modelo:");
                            ui.horizontal(|ui| {
                                if provider.is_local() && !installed_snapshot.is_empty() {
                                    egui::ComboBox::from_id_salt(format!("prov_model_{idx}"))
                                        .selected_text("Modelos...")
                                        .width(120.0)
                                        .show_ui(ui, |ui| {
                                            for m in &installed_snapshot {
                                                ui.selectable_value(
                                                    &mut provider.model,
                                                    m.clone(),
                                                    m,
                                                );
                                            }
                                        });
                                }
                                let mw = if provider.is_local() && !installed_snapshot.is_empty() {
                                    220.0
                                } else {
                                    320.0
                                };
                                styled_text_edit(ui, &mut provider.model, "qwen2.5:0.5b", mw);
                            });
                            ui.end_row();

                            ui.label("API Key (ou env:VAR):");
                            styled_text_edit(
                                ui,
                                &mut provider.api_key,
                                "Vazio para local, ou env:GEMINI_API_KEY",
                                320.0,
                            );
                            ui.end_row();
                        });
                        if let Some((sidx, ref smsg)) = p_status {
                            if sidx == idx {
                                ui.add_space(4.0);
                                ui.label(RichText::new(smsg).strong());
                            }
                        }
                    });
                ui.add_space(6.0);
            }
        });

        if let Some(i) = move_up_idx {
            self.ai_config.ai_providers.swap(i, i - 1);
        }
        if let Some(i) = move_down_idx {
            self.ai_config.ai_providers.swap(i, i + 1);
        }
        if let Some(i) = remove_idx {
            self.ai_config.ai_providers.remove(i);
        }
        if let Some(i) = test_provider_idx {
            self.trigger_provider_test(i);
        }
        if do_test_ollama {
            self.trigger_ollama_test();
        }
        if do_reconnect_ollama {
            self.send_command(StudioCommand::ReconnectOllama);
        }

        ui.add_space(14.0);
        section_title(ui, "Monitoramento & Balões", &self.theme);
        card(ui, &self.theme, |ui| {
            ui.horizontal_wrapped(|ui| {
                num_field(
                    ui,
                    "Intervalo",
                    egui::DragValue::new(&mut self.ai_config.monitor_interval_seconds)
                        .range(2..=60)
                        .suffix(" s"),
                );
                num_field(
                    ui,
                    "Marco pausa",
                    egui::DragValue::new(&mut self.ai_config.milestone_minutes)
                        .range(1..=240)
                        .suffix(" min"),
                );
                num_field(
                    ui,
                    "Duração balão",
                    egui::DragValue::new(&mut self.ai_config.bubble_duration_seconds)
                        .range(3..=20)
                        .suffix(" s"),
                );
                num_field(
                    ui,
                    "App novo",
                    egui::DragValue::new(&mut self.ai_config.new_app_cooldown_seconds)
                        .range(5..=600)
                        .suffix(" s"),
                );
            });
        });

        ui.add_space(14.0);
        section_title(
            ui,
            "Integrações (LoL, Mídia, Webhook, Clima, Humor & Cursor)",
            &self.theme,
        );
        let theme_int = self.theme.clone();
        let mut do_city_search = false;
        let city_hits = self.city_results.clone();
        let city_status = self.city_search_status.clone();
        card(ui, &theme_int, |ui| {
            ui.checkbox(
                &mut self.ai_config.lol_enabled,
                "League of Legends (Live Client API)",
            );
            labeled_edit(ui, "LoL URL:", &mut self.ai_config.lol_url);
            ui.horizontal_wrapped(|ui| {
                num_field(
                    ui,
                    "Poll LoL",
                    egui::DragValue::new(&mut self.ai_config.lol_poll_interval_seconds)
                        .range(5..=120)
                        .suffix(" s"),
                );
                num_field(
                    ui,
                    "Cooldown LoL",
                    egui::DragValue::new(&mut self.ai_config.lol_cooldown_seconds)
                        .range(15..=600)
                        .suffix(" s"),
                );
            });
            ui.separator();

            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.ai_config.media_enabled, "Mídia (SMTC)");
                num_field(
                    ui,
                    "Poll mídia",
                    egui::DragValue::new(&mut self.ai_config.media_poll_interval_seconds)
                        .range(5..=120)
                        .suffix(" s"),
                );
            });
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(
                    &mut self.ai_config.webhook_enabled,
                    "Webhook local (127.0.0.1)",
                );
                num_field(
                    ui,
                    "Porta",
                    egui::DragValue::new(&mut self.ai_config.webhook_port).range(0..=65535),
                );
                num_field(
                    ui,
                    "Cooldown",
                    egui::DragValue::new(&mut self.ai_config.webhook_cooldown_seconds)
                        .range(0..=300)
                        .suffix(" s"),
                );
            });
            ui.separator();

            ui.checkbox(
                &mut self.ai_config.weather_enabled,
                "Clima real (Open-Meteo)",
            );
            ui.horizontal_wrapped(|ui| {
                ui.label("Cidade:");
                styled_text_edit(
                    ui,
                    &mut self.weather_city_query,
                    "Ex: São Paulo, Goiânia, Lisboa...",
                    280.0,
                );
                if ui.button("Buscar cidade").clicked() {
                    do_city_search = true;
                }
                if let Some(ref st) = city_status {
                    ui.label(st);
                }
            });
            if !city_hits.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    for loc in &city_hits {
                        if ui.button(loc.display_label()).clicked() {
                            self.ai_config.weather_city = loc.display_label();
                            self.ai_config.weather_latitude = loc.latitude;
                            self.ai_config.weather_longitude = loc.longitude;
                            self.city_results.clear();
                            self.city_search_status =
                                Some(format!("Selecionado: {}", loc.display_label()));
                        }
                    }
                });
            }
            ui.horizontal_wrapped(|ui| {
                num_field(
                    ui,
                    "Latitude",
                    egui::DragValue::new(&mut self.ai_config.weather_latitude).speed(0.01),
                );
                num_field(
                    ui,
                    "Longitude",
                    egui::DragValue::new(&mut self.ai_config.weather_longitude).speed(0.01),
                );
                num_field(
                    ui,
                    "Poll clima",
                    egui::DragValue::new(&mut self.ai_config.weather_poll_interval_minutes)
                        .range(5..=1440)
                        .suffix(" min"),
                );
            });
            ui.separator();

            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.ai_config.mood_schedule_enabled, "Agenda de humor");
                ui.checkbox(
                    &mut self.ai_config.window_nudge_enabled,
                    "Empurrar janela (pausa)",
                );
                ui.checkbox(
                    &mut self.ai_config.cursor_interaction_enabled,
                    "Interação com cursor",
                );
            });
            num_field(
                ui,
                "Cooldown cursor",
                egui::DragValue::new(&mut self.ai_config.cursor_cooldown_seconds)
                    .range(3..=300)
                    .suffix(" s"),
            );
            ui.separator();
            form_grid(ui, "paths_grid", |ui| {
                ui.label("eat.sprites_dir:");
                styled_text_edit(
                    ui,
                    &mut self.ai_config.eat_sprites_dir,
                    "img/Asuna/eat",
                    360.0,
                );
                ui.end_row();
                ui.label("cage.sprites_sheet:");
                styled_text_edit(
                    ui,
                    &mut self.ai_config.cage_sprites_sheet,
                    "img/Asuna/cage_sheet.png",
                    360.0,
                );
                ui.end_row();
                ui.label("mood.schedule.file:");
                styled_text_edit(
                    ui,
                    &mut self.ai_config.mood_schedule_file,
                    "conf/mood_schedule.json",
                    360.0,
                );
                ui.end_row();
                ui.label("sticky.note.file:");
                styled_text_edit(
                    ui,
                    &mut self.ai_config.sticky_note_file,
                    "conf/sticky_note.json",
                    360.0,
                );
                ui.end_row();
            });
        });
        if do_city_search {
            self.trigger_city_search();
        }
    }

    fn tab_mood_schedule(&mut self, ui: &mut egui::Ui) {
        section_title(
            ui,
            "Agenda de Humor por Horário (mood_schedule.json)",
            &self.theme,
        );
        let theme_copy = self.theme.clone();
        let mut remove_idx = None;
        let mut add_block = false;
        card(ui, &theme_copy, |ui| {
            ui.checkbox(
                &mut self.ai_config.mood_schedule_enabled,
                "Ativar agenda de humor automática",
            );
            ui.add_space(6.0);
            for (idx, block) in self.mood_blocks.iter_mut().enumerate() {
                egui::Frame::default()
                    .fill(to_c32(theme_copy.secondary2))
                    .stroke(Stroke::new(1.0, to_c32(theme_copy.secondary1)))
                    .rounding(Rounding::same(10.0))
                    .inner_margin(Margin::same(14.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Bloco:");
                            styled_text_edit(ui, &mut block.name, "NOME_DO_HUMOR", 190.0);
                            let mut sh = block.start_hour as i32;
                            if num_field(
                                ui,
                                "De",
                                egui::DragValue::new(&mut sh).range(0..=23).suffix("h"),
                            ) {
                                block.start_hour = sh as u8;
                            }
                            let mut eh = block.end_hour as i32;
                            if num_field(
                                ui,
                                "Até",
                                egui::DragValue::new(&mut eh).range(0..=23).suffix("h"),
                            ) {
                                block.end_hour = eh as u8;
                            }
                            ui.label("Anim:");
                            styled_text_edit(ui, &mut block.default_animation, "WAVE", 130.0);
                            if ui.button("Remover").clicked() {
                                remove_idx = Some(idx);
                            }
                        });
                        labeled_edit(ui, "Tom IA:", &mut block.ollama_tone_hint);
                        let mut joined = block.fallback_messages.join("\n");
                        ui.label(RichText::new("Frases offline (1 por linha):").strong());
                        if styled_multiline(ui, &mut joined, "Digite uma frase por linha...", 2)
                            .changed()
                        {
                            block.fallback_messages = joined
                                .lines()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string)
                                .collect();
                        }
                    });
                ui.add_space(6.0);
            }
            if ui.button("+ Adicionar bloco de humor").clicked() {
                add_block = true;
            }
        });
        if let Some(i) = remove_idx {
            self.mood_blocks.remove(i);
        }
        if add_block {
            self.mood_blocks.push(MoodBlock::new(
                "CUSTOM_MOOD",
                12,
                14,
                "WAVE",
                1.0,
                "friendly and playful",
                vec!["Olá! Hora de um intervalo~".into()],
            ));
        }
    }

    fn tab_theme_designer(&mut self, ui: &mut egui::Ui) {
        section_title(ui, "Presets de Tema", &self.theme);
        let theme_copy = self.theme.clone();
        card(ui, &theme_copy, |ui| {
            ui.checkbox(
                &mut self.settings.use_custom_themed_menu,
                "Usar Menu Estilizado (bordas arredondadas, sombra suave e cores do tema)",
            );
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for &preset in ThemePreset::all_presets() {
                    let selected = self.theme.preset == preset;
                    let pal = ThemeConfig::from_preset(preset);
                    let btn = egui::Button::new(RichText::new(preset.display_name_pt()).color(
                        if selected {
                            Color32::WHITE
                        } else {
                            to_c32(self.theme.text_color)
                        },
                    ))
                    .fill(if selected {
                        to_c32(pal.primary1)
                    } else {
                        to_c32(self.theme.list_bg)
                    });
                    if ui.add(btn).clicked() {
                        self.theme = pal;
                        self.applied_theme_sig = None;
                    }
                }
            });
        });

        ui.add_space(12.0);
        ui.columns(2, |cols| {
            // Left: Colors & Sliders
            let theme_left = self.theme.clone();
            card(&mut cols[0], &theme_left, |ui| {
                ui.label(RichText::new("Cores & Designer").strong());
                let mut changed = false;
                changed |= color_row(ui, "Destaque / Borda (p1)", &mut self.theme.primary1);
                changed |= color_row(ui, "Realce / Botão (p2)", &mut self.theme.primary2);
                changed |= color_row(ui, "Hover suave (p3)", &mut self.theme.primary3);
                changed |= color_row(ui, "Borda sutil (s1)", &mut self.theme.secondary1);
                changed |= color_row(ui, "Superfície / Abas (s2)", &mut self.theme.secondary2);
                changed |= color_row(ui, "Fundo do menu (s3)", &mut self.theme.secondary3);
                changed |= color_row(ui, "Cor do texto", &mut self.theme.text_color);
                changed |= color_row(ui, "Fundo de listas", &mut self.theme.list_bg);
                changed |= color_row(ui, "Fundo do balão", &mut self.theme.bubble_bg);
                changed |= color_row(ui, "Borda do balão", &mut self.theme.bubble_border);
                changed |= color_row(ui, "Texto do balão", &mut self.theme.bubble_text);

                let mut op = self.theme.menu_opacity as f32;
                if ui
                    .add(egui::Slider::new(&mut op, 160.0..=255.0).text("Opacidade do menu"))
                    .changed()
                {
                    self.theme.menu_opacity = op.round() as u8;
                    changed = true;
                }
                if ui
                    .add(
                        egui::Slider::new(&mut self.theme.corner_radius, 0.0..=20.0)
                            .suffix("px")
                            .text("Arredondamento"),
                    )
                    .changed()
                {
                    changed = true;
                }
                if ui
                    .add(
                        egui::Slider::new(&mut self.theme.font_size, 11.0..=18.0)
                            .suffix("px")
                            .text("Tamanho da fonte"),
                    )
                    .changed()
                {
                    changed = true;
                }
                if changed {
                    self.theme.preset = ThemePreset::Custom;
                    self.applied_theme_sig = None;
                }
            });

            // Right: Live Preview of Menu + Speech Bubble
            card(&mut cols[1], &self.theme, |ui| {
                ui.label(RichText::new("Prévia ao Vivo").strong());
                ui.add_space(6.0);

                // Speech bubble preview
                let bubble_r = self.theme.corner_radius.clamp(4.0, 18.0);
                egui::Frame::default()
                    .fill(to_c32(self.theme.bubble_bg))
                    .stroke(Stroke::new(2.0, to_c32(self.theme.bubble_border)))
                    .rounding(Rounding::same(bubble_r))
                    .inner_margin(Margin::symmetric(14.0, 10.0))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("Adorei esse novo visual! ♥")
                                .color(to_c32(self.theme.bubble_text))
                                .size(self.theme.font_size),
                        );
                    });

                ui.add_space(12.0);

                // Menu preview
                let menu_alpha = self.theme.menu_opacity;
                let bg = Color32::from_rgba_unmultiplied(
                    self.theme.secondary3.r,
                    self.theme.secondary3.g,
                    self.theme.secondary3.b,
                    menu_alpha,
                );
                egui::Frame::default()
                    .fill(bg)
                    .stroke(Stroke::new(1.5, to_c32(self.theme.primary1)))
                    .rounding(Rounding::same(bubble_r))
                    .inner_margin(Margin::same(8.0))
                    .show(ui, |ui| {
                        let items = [
                            ("Chamar outro", false, None),
                            ("Seguir o cursor", true, None),
                            ("Reprodução/Clonagem", false, Some(self.settings.breeding)),
                            ("Jogar videogame", false, Some(true)),
                            ("Configurações...", false, None),
                        ];
                        for (label, hover, check) in items {
                            let row_bg = if hover {
                                to_c32(self.theme.primary3)
                            } else {
                                Color32::TRANSPARENT
                            };
                            let fg = if hover && !self.theme.is_dark() {
                                to_c32(self.theme.primary1)
                            } else {
                                to_c32(self.theme.text_color)
                            };
                            egui::Frame::default()
                                .fill(row_bg)
                                .rounding(Rounding::same((bubble_r * 0.5).max(4.0)))
                                .inner_margin(Margin::symmetric(10.0, 6.0))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        let prefix = match check {
                                            Some(true) => "☑ ",
                                            Some(false) => "☐ ",
                                            None => "   ",
                                        };
                                        ui.label(
                                            RichText::new(format!("{prefix}{label}"))
                                                .color(fg)
                                                .size(self.theme.font_size),
                                        );
                                    });
                                });
                        }
                    });
            });
        });
    }

    fn tab_stats_about(&mut self, ui: &mut egui::Ui) {
        section_title(ui, "Estatísticas em Tempo Real", &self.theme);
        card(ui, &self.theme, |ui| {
            ui.columns(4, |cols| {
                stat_box(
                    &mut cols[0],
                    "Mascotes Ativas",
                    &format!("{}", self.snapshot.total_mascots),
                    &self.theme,
                );
                stat_box(
                    &mut cols[1],
                    "FPS",
                    &format!("{:.1}", self.snapshot.fps),
                    &self.theme,
                );
                stat_box(
                    &mut cols[2],
                    "Webhook",
                    &if self.snapshot.webhook_port > 0 {
                        format!(":{}", self.snapshot.webhook_port)
                    } else {
                        "Off".into()
                    },
                    &self.theme,
                );
                stat_box(
                    &mut cols[3],
                    "Estado",
                    if self.snapshot.paused {
                        "Pausada"
                    } else {
                        "Rodando"
                    },
                    &self.theme,
                );
            });
            ui.add_space(6.0);
            ui.label(format!(
                "Ollama: {} {}",
                self.snapshot.ollama_status, self.snapshot.ollama_detail
            ));
            ui.label(format!("LoL em partida: {}", self.snapshot.lol_in_game));
            ui.label(format!("Último clima: {}", self.snapshot.last_weather));
            ui.label(format!("Última mídia: {}", self.snapshot.last_media));
        });

        ui.add_space(10.0);
        section_title(ui, "Instâncias Ativas", &self.theme);
        card(ui, &self.theme, |ui| {
            if self.snapshot.mascots.is_empty() {
                ui.label("Sem conexão com a instância em execução (ou nenhuma mascote ativa).");
            } else {
                for m in &self.snapshot.mascots {
                    ui.label(format!(
                        "#{} — {}  ({}, {})  {}{}{}",
                        m.id,
                        m.behavior,
                        m.x,
                        m.y,
                        if m.transient { "[TV] " } else { "" },
                        if m.dragging { "[Arrastando] " } else { "" },
                        if m.caged { "[Gaiola]" } else { "" },
                    ));
                }
            }
        });

        ui.add_space(10.0);
        section_title(ui, "Log Recente da IA", &self.theme);
        card(ui, &self.theme, |ui| {
            if self.snapshot.recent_logs.is_empty() {
                ui.label("Nenhum evento recente ainda.");
            } else {
                for line in self.snapshot.recent_logs.iter().rev().take(12) {
                    ui.label(RichText::new(line).size(12.0));
                }
            }
        });

        ui.add_space(10.0);
        section_title(ui, "Sobre", &self.theme);
        card(ui, &self.theme, |ui| {
            ui.label(
                RichText::new(format!(
                    "{} — Rust Edition",
                    self.settings.display_app_title()
                ))
                .strong()
                .color(to_c32(self.theme.primary1)),
            );
            ui.label("Reescrita nativa em Rust com Win32 Layered Windows, tiny-skia, egui, WinRT SMTC e Ollama local.");
            ui.label(format!("Diretório base: {}", self.base_dir.display()));
        });
    }
}

impl eframe::App for StudioApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.ensure_avatar(ctx);
        self.apply_theme_visuals(ctx);
        let app_title = self.settings.display_app_title();
        let wanted_title = match self.mode {
            StudioMode::TrayPanel => format!("{app_title} — Painel"),
            StudioMode::Settings | StudioMode::Stats => format!("{app_title} — Configurações"),
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(wanted_title));
        self.poll_snapshot();
        self.poll_ollama_test();

        match self.mode {
            StudioMode::TrayPanel => self.render_tray_panel(ctx),
            StudioMode::Settings | StudioMode::Stats => self.render_studio(ctx),
        }

        ctx.request_repaint_after(Duration::from_millis(500));
    }
}

fn load_window_icon(
    base_dir: &Path,
    settings: &ShimejiSettings,
) -> Option<std::sync::Arc<egui::IconData>> {
    let dir = settings.active_mascot_dir(base_dir);
    let candidates = [
        dir.join("icon.png"),
        dir.join("shime1.png"),
        base_dir.join("img/icon.png"),
    ];
    for path in candidates {
        if path.is_file() {
            if let Ok(img) = image::open(&path) {
                let rgba = img.to_rgba8();
                let resized =
                    image::imageops::resize(&rgba, 64, 64, image::imageops::FilterType::Lanczos3);
                return Some(std::sync::Arc::new(egui::IconData {
                    width: resized.width(),
                    height: resized.height(),
                    rgba: resized.into_raw(),
                }));
            }
        }
    }
    None
}

fn configure_system_fonts(ctx: &egui::Context) {
    let candidates = [
        r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\arial.ttf",
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            let mut fonts = egui::FontDefinitions::default();
            fonts
                .font_data
                .insert("system_ui".into(), egui::FontData::from_owned(bytes).into());
            if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
                family.insert(0, "system_ui".into());
            }
            ctx.set_fonts(fonts);
            return;
        }
    }
}

fn to_c32(c: RgbaColor) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a)
}

fn section_title(ui: &mut egui::Ui, title: &str, theme: &ThemeConfig) {
    ui.label(
        RichText::new(title)
            .size(17.0)
            .strong()
            .color(to_c32(theme.primary1)),
    );
    ui.add_space(4.0);
}

fn card(ui: &mut egui::Ui, theme: &ThemeConfig, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::default()
        .fill(to_c32(theme.list_bg))
        .stroke(Stroke::new(1.0, to_c32(theme.secondary1)))
        .rounding(Rounding::same(12.0))
        .inner_margin(Margin::same(16.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

fn stat_box(ui: &mut egui::Ui, label: &str, value: &str, theme: &ThemeConfig) {
    egui::Frame::default()
        .fill(to_c32(theme.secondary2))
        .stroke(Stroke::new(1.0, to_c32(theme.secondary1)))
        .rounding(Rounding::same(10.0))
        .inner_margin(Margin::same(12.0))
        .show(ui, |ui| {
            ui.label(RichText::new(label).size(12.0));
            ui.label(
                RichText::new(value)
                    .size(20.0)
                    .strong()
                    .color(to_c32(theme.primary1)),
            );
        });
}

fn full_btn(
    ui: &mut egui::Ui,
    width: f32,
    height: f32,
    label: &str,
    accent: bool,
    theme: &ThemeConfig,
) -> bool {
    let text = if accent {
        RichText::new(label).color(Color32::WHITE).strong()
    } else {
        RichText::new(label).color(to_c32(theme.text_color))
    };
    let mut btn = egui::Button::new(text).min_size(Vec2::new(width, height));
    if accent {
        btn = btn.fill(to_c32(theme.primary1));
    }
    let clicked = ui.add(btn).clicked();
    ui.add_space(4.0);
    clicked
}

fn form_grid(ui: &mut egui::Ui, id: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([16.0, 10.0])
        .min_col_width(185.0)
        .show(ui, add);
}

fn styled_text_edit(
    ui: &mut egui::Ui,
    value: &mut String,
    hint: &str,
    width: f32,
) -> egui::Response {
    ui.add_sized(
        [width.max(120.0), 32.0],
        egui::TextEdit::singleline(value)
            .hint_text(hint)
            .margin(Margin::symmetric(10.0, 7.0)),
    )
}

fn styled_multiline(
    ui: &mut egui::Ui,
    value: &mut String,
    hint: &str,
    rows: usize,
) -> egui::Response {
    ui.add(
        egui::TextEdit::multiline(value)
            .hint_text(hint)
            .margin(Margin::symmetric(10.0, 8.0))
            .desired_rows(rows)
            .desired_width(ui.available_width()),
    )
}

fn num_field(ui: &mut egui::Ui, label: &str, widget: egui::DragValue<'_>) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        if ui.add_sized([96.0, 30.0], widget).changed() {
            changed = true;
        }
    });
    changed
}

fn chip_row(ui: &mut egui::Ui, text: &str, theme: &ThemeConfig) -> bool {
    let mut remove = false;
    egui::Frame::default()
        .fill(to_c32(theme.secondary2))
        .stroke(Stroke::new(1.0, to_c32(theme.secondary1)))
        .rounding(Rounding::same(8.0))
        .inner_margin(Margin::symmetric(12.0, 6.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(text).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Remover").clicked() {
                        remove = true;
                    }
                });
            });
        });
    remove
}

fn labeled_edit(ui: &mut egui::Ui, label: &str, value: &mut String) {
    ui.horizontal(|ui| {
        ui.label(label);
        let w = ui.available_width().max(180.0);
        styled_text_edit(ui, value, "", w);
    });
}

fn color_row(ui: &mut egui::Ui, label: &str, color: &mut RgbaColor) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let mut rgb = [color.r, color.g, color.b];
        if ui.color_edit_button_srgb(&mut rgb).changed() {
            color.r = rgb[0];
            color.g = rgb[1];
            color.b = rgb[2];
            changed = true;
        }
        ui.label(format!("{label}  ({})", color.to_hex_rgb()));
    });
    ui.add_space(2.0);
    changed
}

fn discover_live_control_port() -> Option<u16> {
    let path = std::env::temp_dir().join("shimeji_control_port.txt");
    let raw = std::fs::read_to_string(path).ok()?;
    let port = raw.trim().parse::<u16>().ok()?;
    if port == 0 {
        return None;
    }
    http_get_loopback(port, "/state").map(|_| port)
}

fn http_get_loopback(port: u16, path: &str) -> Option<String> {
    let mut stream = TcpStream::connect_timeout(
        &format!("127.0.0.1:{port}").parse().ok()?,
        Duration::from_millis(250),
    )
    .ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(350)));
    let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).ok()?;
    let _ = stream.flush();
    let mut raw = String::new();
    let _ = stream.read_to_string(&mut raw);
    let (_, body) = raw.split_once("\r\n\r\n")?;
    Some(body.to_string())
}

fn http_post_loopback(port: u16, path: &str, body: &str) -> bool {
    let Ok(addr) = format!("127.0.0.1:{port}").parse() else {
        return false;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(250)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    if stream.write_all(req.as_bytes()).is_err() || stream.flush().is_err() {
        return false;
    }
    let mut raw = String::new();
    let _ = stream.read_to_string(&mut raw);
    raw.contains("200 OK")
}

fn test_and_list_ollama_models(base_url: &str) -> (String, Vec<String>) {
    let trimmed = base_url.trim().trim_end_matches('/');
    let host_port = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .unwrap_or(trimmed)
        .split('/')
        .next()
        .unwrap_or("127.0.0.1:11434");

    let addr = if let Ok(a) = host_port.parse() {
        a
    } else {
        return (format!("Endpoint inválido: {host_port}"), Vec::new());
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_secs(2)) else {
        return (format!("Offline ({host_port})"), Vec::new());
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let req = format!("GET /api/tags HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n\r\n");
    if stream.write_all(req.as_bytes()).is_err() {
        return ("Falha ao enviar request".into(), Vec::new());
    }
    let mut raw = String::new();
    let _ = stream.read_to_string(&mut raw);
    if !raw.contains("200 OK") {
        return ("Respondeu com status inesperado".into(), Vec::new());
    }
    let body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    let models = parse_installed_models(body);
    (
        format!("Online! ({} modelo(s) encontrado(s))", models.len()),
        models,
    )
}

fn test_openai_provider_blocking(
    provider: &AiProviderConfig,
    max_tokens: i32,
    temperature: f32,
    timeout_secs: u64,
) -> String {
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => return format!("Erro runtime: {e}"),
    };
    rt.block_on(async move {
        let client = OpenAiCompatibleClient::new();
        let eff_timeout = provider
            .timeout_seconds
            .unwrap_or(timeout_secs as i32)
            .clamp(1, 120) as u64;
        match client
            .chat_completion(
                provider,
                None,
                "Responda apenas no formato WAVE|Oi!",
                "Diga oi em uma frase curta.",
                max_tokens,
                temperature,
                Duration::from_secs(eff_timeout),
            )
            .await
        {
            Ok(reply) => format!("OK ({}): {}", reply.model, reply.content),
            Err(err) => format!("Falha: {err}"),
        }
    })
}

fn search_city_blocking(query: &str) -> Result<Vec<GeoLocation>, String> {
    let url = build_geocoding_url(query);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("Erro runtime: {e}"))?;
    rt.block_on(async move {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|e| format!("Erro HTTP: {e}"))?;
        let resp = client
            .get(url)
            .send()
            .await
            .map_err(|e| format!("Falha ao buscar cidade: {e}"))?;
        let text = resp
            .text()
            .await
            .map_err(|e| format!("Falha ao ler resposta: {e}"))?;
        Ok(parse_geocoding_json(&text))
    })
}

/// Checks if a sprite exists under `base_dir` for the given settings.
pub fn default_avatar_path(base_dir: &Path) -> Option<PathBuf> {
    let settings = ShimejiSettings::load_from_path(&base_dir.join(DEFAULT_SETTINGS_PATH));
    let p = settings.active_mascot_dir(base_dir).join("shime1.png");
    if p.is_file() {
        Some(p)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn http_post_loopback_waits_for_200_ok_response() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().expect("addr").port();
        let handle = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            let mut buf = [0u8; 1024];
            let n = sock.read(&mut buf).expect("read");
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let resp =
                "HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}";
            sock.write_all(resp.as_bytes()).expect("write");
            let _ = sock.flush();
            req
        });

        let ok = http_post_loopback(port, "/command", r#"{"cmd":"follow_cursor"}"#);
        let received = handle.join().expect("server thread");
        assert!(ok, "expected http_post_loopback to confirm 200 OK");
        assert!(received.contains("POST /command HTTP/1.1"));
        assert!(received.contains(r#"{"cmd":"follow_cursor"}"#));
    }
}
