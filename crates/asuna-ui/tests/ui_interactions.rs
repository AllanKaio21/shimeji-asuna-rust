//! Integration tests for PT-BR context menu localization and live Win32 `DesktopUiHost`.

use std::path::PathBuf;
use std::sync::Arc;

use asuna_core::{AiMessages, Point, Rect, ShimejiSettings};
use asuna_engine::{EnvironmentState, MascotConfig, MascotId, MascotManager};
use asuna_ui::{build_context_menu, DesktopUiHost, MenuEntry, UiCommand};

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

fn find_label(entries: &[MenuEntry], target: &str) -> bool {
    for entry in entries {
        match entry {
            MenuEntry::Item { label, .. } if label == target => return true,
            MenuEntry::Submenu { label, items } => {
                if label == target || find_label(items, target) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

#[test]
fn context_menu_pt_br_localization_and_all_commands() {
    let root = workspace_root();
    let messages = AiMessages::load_from_base_dir(&root);
    let mcfg = MascotConfig::load_from_dir(&root.join("img/Asuna/conf")).expect("load XML");
    let visible = mcfg.visible_menu_behaviors();
    assert_eq!(visible.len(), 13);

    let target_id = MascotId(42);
    let settings = ShimejiSettings::default();
    let uncaged = build_context_menu(
        &messages,
        &visible,
        &settings,
        false,
        false,
        false,
        Some(target_id),
    );
    let expected_trap = messages.get("AiMenuTrapInCage", "Trap in Cage");
    let expected_eval = messages.get("AiMenuEvaluateLol", "AI: Evaluate (LoL)");
    let expected_sticky = messages.get("AiMenuHoldStickyNote", "Hold Sticky Note");
    let expected_reconnect = messages.get("AiMenuReconnectOllama", "AI: Reconnect Ollama");

    assert!(find_label(&uncaged.entries, &expected_trap));
    assert!(find_label(&uncaged.entries, &expected_eval));
    assert!(find_label(&uncaged.entries, &expected_sticky));
    assert!(find_label(&uncaged.entries, &expected_reconnect));
    assert!(find_label(&uncaged.entries, "PlayGame") || visible.contains(&"PlayGame"));

    let caged = build_context_menu(
        &messages,
        &visible,
        &settings,
        true,
        true,
        true,
        Some(target_id),
    );
    let expected_release = messages.get("AiMenuReleaseFromCage", "Release from Cage");
    let expected_dismiss_note = messages.get("AiMenuDismissStickyNote", "Dismiss Sticky Note");
    assert!(find_label(&caged.entries, &expected_release));
    assert!(find_label(&caged.entries, &expected_dismiss_note));

    // Every menu item ID resolves cleanly back to its UiCommand, carrying target_id for SetBehavior.
    let mut saw_set_behavior_targeted = false;
    let mut saw_dismiss_mascot = false;
    let mut saw_exit = false;
    for id in 1000..1100 {
        if let Some(cmd) = caged.find_command(id) {
            match cmd {
                UiCommand::SetBehavior { mascot_id, .. } => {
                    assert_eq!(mascot_id, Some(target_id));
                    saw_set_behavior_targeted = true;
                }
                UiCommand::DismissMascot(mid) => {
                    assert_eq!(mid, target_id);
                    saw_dismiss_mascot = true;
                }
                UiCommand::Exit => saw_exit = true,
                _ => {}
            }
        }
    }
    assert!(saw_set_behavior_targeted);
    assert!(saw_dismiss_mascot);
    assert!(saw_exit);
}

#[cfg(windows)]
#[test]
fn live_win32_ui_host_renders_mascots_overlays_and_cleans_up() {
    let root = workspace_root();
    let icon_path = root.join("asuna.ico");
    let img_root = root.join("img/Asuna");
    let mcfg = Arc::new(MascotConfig::load_from_dir(&img_root.join("conf")).expect("load XML"));
    let work = Rect::new(0, 0, 1920, 1040);

    let mut mgr =
        MascotManager::with_seed(mcfg, img_root, EnvironmentState::with_work_area(work), 99);
    let id = mgr
        .spawn_mascot(Point::new(700, work.bottom()), "PlayGame", false)
        .expect("spawn PlayGame");

    let mut ui = DesktopUiHost::new(&icon_path, 3500).expect("create DesktopUiHost");

    // Advance PlayGame until the transient TV spawns, then sync both layered windows.
    let mut saw_tv = false;
    for t in 0..30u64 {
        mgr.tick(t * 40);
        if mgr.mascots().iter().any(|m| m.transient) {
            saw_tv = true;
            break;
        }
    }
    assert!(saw_tv, "PlayGame deveria gerar janela transiente de TV");
    ui.sync_mascots(mgr.mascots(), work);
    let _ = ui.pump_events(1200);

    // Speech bubble near bottom (tail below) then near top (tail_above flip) then expiration.
    let bottom_bounds = mgr.mascot(id).map(|m| m.bounds());
    ui.show_bubble(
        "Teste de balão na base!",
        Some(3000),
        bottom_bounds,
        work,
        1000,
    );
    let _ = ui.pump_events(1040);

    let top_bounds = Some(Rect::new(500, 10, 128, 128));
    ui.show_bubble("Teste perto do topo!", Some(3000), top_bounds, work, 2000);
    let _ = ui.pump_events(2040);
    // Expire bubble (3000ms after 2000 -> 5000ms)
    let _ = ui.pump_events(6000);

    // Sticky note lifecycle, active text getter, and close-button hit test.
    assert!(!ui.has_sticky_note());
    assert_eq!(ui.active_sticky_text(), None);
    let saved = ui.show_sticky_note("Lembrar de revisar testes!", bottom_bounds, work);
    assert_eq!(saved.as_deref(), Some("Lembrar de revisar testes!"));
    assert!(ui.has_sticky_note());
    assert_eq!(ui.active_sticky_text(), Some("Lembrar de revisar testes!"));
    // Top-right corner region of the sticky note shouldn't panic when hit-tested.
    let _ = ui.is_sticky_close_hit(Point::new(10, 10));
    ui.hide_sticky_note();
    assert!(!ui.has_sticky_note());
    assert_eq!(ui.active_sticky_text(), None);

    // Remove mascot and confirm sync cleans up without panicking.
    assert!(mgr.remove_mascot(id));
    ui.sync_mascots(mgr.mascots(), work);
    drop(ui);
}

#[test]
fn themed_menu_and_bubble_render_all_presets_cleanly() {
    use asuna_core::{ThemeConfig, ThemePreset};
    use asuna_ui::{render_menu_surface, render_speech_bubble_themed, FontRenderer};

    let root = workspace_root();
    let messages = AiMessages::load_from_base_dir(&root);
    let settings = ShimejiSettings::default();
    let menu = build_context_menu(
        &messages,
        &["StandUp", "PlayGame"],
        &settings,
        false,
        false,
        true,
        Some(MascotId(1)),
    );
    let font = FontRenderer::fallback_only();

    for &preset in ThemePreset::all_presets() {
        let theme = ThemeConfig::from_preset(preset);
        let (msurf, layout) = render_menu_surface(&font, &menu.entries, Some(0), &theme);
        assert!(msurf.width >= 210 && msurf.height > 120);
        assert!(!layout.rows.is_empty());
        for px in msurf.premultiplied_bgra.chunks_exact(4) {
            assert!(px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3]);
        }

        let (bsurf, bmet) = render_speech_bubble_themed(&font, "Olá!", false, 40, &theme);
        assert!(bmet.width > 40 && bmet.height > 20);
        for px in bsurf.premultiplied_bgra.chunks_exact(4) {
            assert!(px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3]);
        }
    }
}
