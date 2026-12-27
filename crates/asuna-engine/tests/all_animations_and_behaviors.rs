//! Comprehensive end-to-end tests validating every real animation pose, every XML behavior,
//! all 8 custom behaviors with real sprite sheets, and the full physics/interaction lifecycle.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use asuna_core::{AiConfig, Point, Rect, WeatherCondition};
use asuna_engine::{
    ActionDef, ActionNode, BehaviorEvent, CagedState, CursorInteractionState, CursorMode,
    CustomBehavior, EatAnticipateState, EatFileState, EngineEvent, EnvironmentState,
    HoldStickyNoteState, MascotConfig, MascotManager, MoodSpriteState, SpriteCache,
    WeatherSpriteState, WindowNudgeState, WindowNudgeTarget, ALPHA_CUTOFF,
};

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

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

fn verify_premultiplied_bgra(label: &str, bytes: &[u8]) {
    assert!(!bytes.is_empty(), "{label}: buffer vazio");
    assert_eq!(bytes.len() % 4, 0, "{label}: tamanho BGRA inválido");
    for px in bytes.chunks_exact(4) {
        let [b, g, r, a] = [px[0], px[1], px[2], px[3]];
        assert!(
            a == 0 || a >= ALPHA_CUTOFF,
            "{label}: alpha residual {a} < ALPHA_CUTOFF ({ALPHA_CUTOFF})"
        );
        assert!(
            b <= a && g <= a && r <= a,
            "{label}: pixel não pré-multiplicado [B={b}, G={g}, R={r}, A={a}]"
        );
    }
}

fn initial_anchor_for_behavior(name: &str, work: Rect, ie: Rect) -> (Point, bool) {
    let lower = name.to_ascii_lowercase();
    if lower.contains("ie") && lower.contains("ceiling") {
        (Point::new(ie.x + ie.width / 2, ie.bottom()), false)
    } else if lower.contains("ie") && lower.contains("left") {
        (Point::new(ie.x, ie.y + ie.height / 2), true)
    } else if lower.contains("ie") && lower.contains("right") {
        (Point::new(ie.right(), ie.y + ie.height / 2), false)
    } else if lower.contains("ie") && lower.contains("wall") {
        (Point::new(ie.x, ie.y + ie.height / 2), true)
    } else if lower.contains("ie") {
        (Point::new(ie.x + ie.width / 2, ie.y), false)
    } else if lower.contains("ceiling") {
        (Point::new(work.x + work.width / 2, work.y), false)
    } else if lower.contains("left") && lower.contains("wall") {
        (Point::new(work.x, work.y + work.height / 2), false)
    } else if lower.contains("right") && lower.contains("wall") {
        (Point::new(work.right(), work.y + work.height / 2), true)
    } else if lower.contains("wall") {
        (Point::new(work.x, work.y + work.height / 2), false)
    } else if lower.contains("fall") || lower.contains("thrown") || lower.contains("drag") {
        (Point::new(work.x + work.width / 2, work.y + 180), false)
    } else {
        (Point::new(work.x + work.width / 2, work.bottom()), false)
    }
}

#[test]
fn every_pose_sprite_in_actions_xml_loads_and_premultiplies_cleanly() {
    let root = workspace_root();
    let img_root = root.join("img/Asuna");
    let cfg = MascotConfig::load_from_dir(&img_root.join("conf")).expect("load XML");

    let mut poses = BTreeSet::new();
    for action in cfg.actions.values() {
        collect_poses(action, &mut poses);
    }
    assert!(
        poses.len() >= 71,
        "esperado >= 71 poses únicas em actions.xml, obtido {}",
        poses.len()
    );

    let mut unique_files = BTreeSet::new();
    let mut cache = SpriteCache::new(img_root);
    for (img, ax, ay) in &poses {
        unique_files.insert(img.as_str());
        let pair = cache
            .get_pose_sprite(img, Point::new(*ax, *ay))
            .unwrap_or_else(|| panic!("falha ao carregar sprite '{img}'"));
        assert!(pair.left.width > 0 && pair.left.height > 0);
        assert_eq!(pair.left.width, pair.right.width);
        assert_eq!(pair.left.height, pair.right.height);
        verify_premultiplied_bgra(&format!("{img} (L)"), &pair.left.premultiplied_bgra);
        verify_premultiplied_bgra(&format!("{img} (R)"), &pair.right.premultiplied_bgra);
    }
    assert!(
        unique_files.len() >= 71,
        "esperado >= 71 PNGs únicos, obtido {}",
        unique_files.len()
    );
}

#[test]
fn every_behavior_in_behaviors_xml_executes_without_panic() {
    let root = workspace_root();
    let img_root = root.join("img/Asuna");
    let cfg = Arc::new(MascotConfig::load_from_dir(&img_root.join("conf")).expect("load XML"));
    assert_eq!(
        cfg.behaviors.len(),
        68,
        "behaviors.xml deveria ter 68 behaviors"
    );
    assert_eq!(
        cfg.visible_menu_behaviors().len(),
        13,
        "behaviors.xml deveria ter 13 itens visíveis no menu"
    );

    let work = Rect::new(0, 0, 1920, 1040);
    let ie = Rect::new(600, 400, 600, 400);

    for (idx, beh) in cfg.behaviors.iter().enumerate() {
        let mut env = EnvironmentState::with_work_area(work);
        env.update_active_window(Some(ie));

        let mut mgr =
            MascotManager::with_seed(Arc::clone(&cfg), img_root.clone(), env, 1000 + idx as u64);
        let (anchor, _look_right) = initial_anchor_for_behavior(&beh.name, work, ie);
        let is_transient = matches!(beh.name.as_str(), "PlayGameDestroy" | "PlayGameTV");
        let id = mgr
            .spawn_mascot(anchor, &beh.name, is_transient)
            .unwrap_or_else(|e| panic!("falha ao spawnar behavior '{}': {e}", beh.name));

        let mut rendered_any = false;
        let mut removed = false;
        for tick in 0..120u64 {
            let events = mgr.tick(tick * 40);
            if events
                .iter()
                .any(|e| matches!(e, EngineEvent::MascotRemoved { mascot_id } if *mascot_id == id))
            {
                removed = true;
                break;
            }
            if let Some(m) = mgr.mascot(id) {
                if m.current_frame.is_some() {
                    rendered_any = true;
                }
                let b = m.bounds();
                assert!(
                    b.width > 0 && b.height > 0,
                    "behavior '{}' produziu bounds inválidos: {:?}",
                    beh.name,
                    b
                );
            } else {
                removed = true;
                break;
            }
        }

        if !is_transient && !removed {
            assert!(
                rendered_any,
                "behavior '{}' não produziu nenhum frame em 120 ticks",
                beh.name
            );
        }
    }
}

#[test]
fn all_8_custom_behaviors_load_real_sheets_and_complete_end_to_end() {
    let root = workspace_root();
    let ai_cfg = AiConfig::load_from_path(&root.join("conf/ai_config.properties"));
    let img_root = root.join("img/Asuna");
    let cfg = Arc::new(MascotConfig::load_from_dir(&img_root.join("conf")).expect("load XML"));
    let work = Rect::new(0, 0, 1920, 1040);

    let mut mgr =
        MascotManager::with_seed(cfg, img_root, EnvironmentState::with_work_area(work), 42);
    let floor = Point::new(800, work.bottom());
    let id = mgr.spawn_mascot(floor, "StandUp", false).expect("spawn");

    // Helper resolving paths relative to workspace root
    let p = |rel: &str| root.join(rel);

    // 1. CagedState (release + start_drag returning was_caged = true)
    let cage_frames = mgr
        .sprites_mut()
        .get_sheet(&p(&ai_cfg.cage_sprites_sheet), 4, 3);
    assert_eq!(cage_frames.len(), 12);
    for f in &cage_frames {
        verify_premultiplied_bgra("cage_sheet", &f.left.premultiplied_bgra);
    }
    mgr.set_custom_behavior(
        id,
        CustomBehavior::Caged(CagedState::new(cage_frames.clone(), floor, Some(1))),
    );
    let mut saw_struggle = false;
    let mut saw_released = false;
    for t in 0..260u64 {
        for ev in mgr.tick(t * 40) {
            if matches!(
                ev,
                EngineEvent::BehaviorEvent {
                    event: BehaviorEvent::StruggleSpeech,
                    ..
                }
            ) {
                saw_struggle = true;
            }
            if matches!(
                ev,
                EngineEvent::BehaviorEvent {
                    event: BehaviorEvent::CageReleased,
                    ..
                }
            ) {
                saw_released = true;
            }
        }
        if saw_struggle {
            assert!(mgr.release_cage(id));
            break;
        }
    }
    assert!(saw_struggle, "CagedState deveria emitir StruggleSpeech");
    for t in 260..320u64 {
        for ev in mgr.tick(t * 40) {
            if matches!(
                ev,
                EngineEvent::BehaviorEvent {
                    event: BehaviorEvent::CageReleased,
                    ..
                }
            ) {
                saw_released = true;
            }
        }
        if saw_released {
            break;
        }
    }
    assert!(saw_released, "CagedState deveria emitir CageReleased");

    // Verify dragging out of cage returns true
    mgr.set_custom_behavior(
        id,
        CustomBehavior::Caged(CagedState::new(cage_frames, floor, Some(1))),
    );
    assert!(mgr.start_drag(id, Point::new(800, 960)));
    assert!(!mgr.start_drag(id, Point::new(800, 960)));
    mgr.release_drag(id);
    mgr.set_behavior(id, "StandUp").unwrap();

    // 2. CursorInteractionState (both Dizzy and PushCursor)
    let cursor_frames = mgr
        .sprites_mut()
        .get_sheet(&p(&ai_cfg.cursor_sprites_sheet), 4, 2);
    assert_eq!(cursor_frames.len(), 8);
    for mode in [CursorMode::Dizzy, CursorMode::PushCursor] {
        mgr.set_custom_behavior(
            id,
            CustomBehavior::CursorInteraction(CursorInteractionState::new(
                cursor_frames.clone(),
                mode,
                Some(Point::new(920, floor.y - 30)),
            )),
        );
        let mut done = false;
        for t in 0..220u64 {
            for ev in mgr.tick(10_000 + t * 40) {
                if matches!(
                    ev,
                    EngineEvent::BehaviorEvent {
                        event: BehaviorEvent::CursorInteractionDone,
                        ..
                    }
                ) {
                    done = true;
                }
            }
            if done {
                break;
            }
        }
        assert!(done, "CursorInteraction({mode:?}) deveria concluir");
    }

    // 3. EatAnticipateState (keep_open + look_right + smooth reverse close)
    let eat_open = mgr
        .sprites_mut()
        .get_eat_open_sprites(Some(&p(&ai_cfg.eat_sprites_dir)));
    assert!(!eat_open.is_empty(), "eat_open_*.png ausentes");
    mgr.set_custom_behavior(
        id,
        CustomBehavior::EatAnticipate(EatAnticipateState::new(eat_open)),
    );
    assert!(mgr.update_eat_anticipate_near(id, Some(1200)));
    assert!(mgr.mascot(id).unwrap().look_right);
    for t in 0..20u64 {
        mgr.tick(20_000 + t * 40);
    }
    assert!(mgr.request_close_eat_anticipate(id));
    for t in 20..50u64 {
        mgr.tick(20_000 + t * 40);
    }
    assert!(mgr.mascot(id).unwrap().custom_behavior.is_none());

    // 4. EatFileState (eat1..eat12)
    let eat_frames = mgr
        .sprites_mut()
        .get_eat_sprites(Some(&p(&ai_cfg.eat_sprites_dir)));
    assert_eq!(
        eat_frames.len(),
        12,
        "eat1..12.png deveriam somar 12 frames"
    );
    mgr.set_custom_behavior(id, CustomBehavior::EatFile(EatFileState::new(eat_frames)));
    for t in 0..140u64 {
        mgr.tick(30_000 + t * 40);
    }
    assert!(
        mgr.mascot(id).unwrap().custom_behavior.is_none(),
        "EatFileState deveria finalizar"
    );

    // 5. HoldStickyNoteState
    let sticky_frames = mgr
        .sprites_mut()
        .get_sheet(&p(&ai_cfg.sticky_note_sprites_sheet), 2, 2);
    assert_eq!(sticky_frames.len(), 4);
    mgr.set_custom_behavior(
        id,
        CustomBehavior::HoldStickyNote(HoldStickyNoteState::new(sticky_frames)),
    );
    for t in 0..40u64 {
        mgr.tick(40_000 + t * 40);
    }
    assert!(mgr.dismiss_sticky_note(id));
    for t in 40..80u64 {
        mgr.tick(40_000 + t * 40);
    }
    assert!(
        mgr.mascot(id).unwrap().custom_behavior.is_none(),
        "HoldStickyNoteState deveria concluir após celebração"
    );

    // 6. MoodSpriteState (MOOD_STRETCH + MOOD_YAWN)
    let mood_frames = mgr
        .sprites_mut()
        .get_sheet(&p(&ai_cfg.mood_sprites_sheet), 2, 2);
    assert_eq!(mood_frames.len(), 4);
    for (slice, hint) in [
        (&mood_frames[0..2], "StandUp"),
        (&mood_frames[2..4], "Sleep"),
    ] {
        mgr.set_custom_behavior(
            id,
            CustomBehavior::MoodSprite(MoodSpriteState::new(slice.to_vec(), hint.into())),
        );
        for t in 0..80u64 {
            mgr.tick(50_000 + t * 40);
        }
        assert!(mgr.mascot(id).unwrap().custom_behavior.is_none());
    }

    // 7. WeatherSpriteState (all 4 conditions)
    let weather_frames = mgr
        .sprites_mut()
        .get_sheet(&p(&ai_cfg.weather_sprites_sheet), 2, 2);
    assert_eq!(weather_frames.len(), 4);
    for cond in [
        WeatherCondition::Heat,
        WeatherCondition::MildSun,
        WeatherCondition::Cold,
        WeatherCondition::Rain,
    ] {
        let frame = weather_frames.get(cond.sheet_index()).cloned();
        assert!(frame.is_some());
        mgr.set_custom_behavior(
            id,
            CustomBehavior::WeatherSprite(WeatherSpriteState::new(frame)),
        );
        for t in 0..80u64 {
            mgr.tick(60_000 + t * 40);
        }
        assert!(mgr.mascot(id).unwrap().custom_behavior.is_none());
    }

    // 8. WindowNudgeState (steps 0..2 + NudgeCompleted)
    let nudge_frames = mgr
        .sprites_mut()
        .get_sheet(&p(&ai_cfg.window_nudge_sprites_sheet), 2, 2);
    assert_eq!(nudge_frames.len(), 4);
    mgr.set_custom_behavior(
        id,
        CustomBehavior::WindowNudge(WindowNudgeState::new(
            nudge_frames,
            WindowNudgeTarget {
                target_rect: Rect::new(860, 500, 500, 400),
                direction: 1,
                step_count: 3,
                step_px: 8,
            },
        )),
    );
    let mut nudge_steps = Vec::new();
    let mut nudge_completed = false;
    for t in 0..160u64 {
        for ev in mgr.tick(70_000 + t * 40) {
            if let EngineEvent::BehaviorEvent { event, .. } = ev {
                match event {
                    BehaviorEvent::NudgeWindowStep(s) => nudge_steps.push(s),
                    BehaviorEvent::NudgeCompleted => nudge_completed = true,
                    _ => {}
                }
            }
        }
        if nudge_completed {
            break;
        }
    }
    assert_eq!(nudge_steps, vec![0, 1, 2]);
    assert!(nudge_completed);
}

#[test]
fn full_end_to_end_physics_and_interaction_lifecycle() {
    let root = workspace_root();
    let img_root = root.join("img/Asuna");
    let cfg = Arc::new(MascotConfig::load_from_dir(&img_root.join("conf")).expect("load XML"));
    let work = Rect::new(0, 0, 1920, 1040);

    let mut mgr =
        MascotManager::with_seed(cfg, img_root, EnvironmentState::with_work_area(work), 777);

    // 1. Fall to floor
    let id = mgr
        .spawn_mascot(Point::new(600, 200), "Fall", false)
        .expect("spawn Fall");
    for t in 0..300u64 {
        mgr.tick(t * 40);
        if mgr.mascot(id).is_some_and(|m| m.anchor.y >= work.bottom()) {
            break;
        }
    }
    assert_eq!(mgr.mascot(id).unwrap().anchor.y, work.bottom());

    // 2. WalkRightAlongFloorAndSit moves right
    let before_walk_x = mgr.mascot(id).unwrap().anchor.x;
    mgr.set_behavior(id, "WalkRightAlongFloorAndSit").unwrap();
    let mut moved_right = false;
    for t in 0..100u64 {
        mgr.tick(12_000 + t * 40);
        if mgr.mascot(id).unwrap().anchor.x > before_walk_x + 20 {
            moved_right = true;
            break;
        }
    }
    assert!(moved_right, "esperado movimento para a direita ao caminhar");

    // 3. Climb left wall up to ceiling
    mgr.set_behavior(id, "GrabWorkAreaBottomLeftWall").unwrap();
    mgr.tick(20_000);
    mgr.mascot(id).expect("still alive");
    mgr.set_behavior(id, "ClimbAlongWall").unwrap();
    let start_climb_x = work.x;
    let start_climb_y = 900;
    // Place mascot cleanly on the left wall before climbing
    mgr.remove_mascot(id);
    let id = mgr
        .spawn_mascot(
            Point::new(start_climb_x, start_climb_y),
            "ClimbAlongWall",
            false,
        )
        .unwrap();
    let mut reached_ceiling = false;
    for t in 0..600u64 {
        mgr.tick(25_000 + t * 40);
        if mgr.mascot(id).is_some_and(|m| m.anchor.y <= work.y + 40) {
            reached_ceiling = true;
            break;
        }
    }
    assert!(
        reached_ceiling,
        "esperado escalar parede esquerda até o teto"
    );

    // 4. FallFromCeiling descends
    mgr.set_behavior(id, "FallFromCeiling").unwrap();
    let ceil_y = mgr.mascot(id).unwrap().anchor.y;
    for t in 0..40u64 {
        mgr.tick(35_000 + t * 40);
    }
    assert!(mgr.mascot(id).unwrap().anchor.y > ceil_y + 20);

    // 5. Drag hangs by collar, then throw into right wall grabs wall
    let cursor = Point::new(work.right() - 25, 420);
    mgr.start_drag(id, cursor);
    mgr.tick(40_000);
    let dragged = mgr.mascot(id).unwrap();
    assert!(dragged.dragging);
    assert!(
        dragged.anchor.y > cursor.y + 50,
        "esperado pendurar pelo colarinho (anchor.y={}, cursor.y={})",
        dragged.anchor.y,
        cursor.y
    );

    mgr.env_mut().cursor.dx = 30;
    mgr.env_mut().cursor.dy = -2;
    mgr.release_drag(id);
    let mut grabbed_right_wall = false;
    for t in 0..40u64 {
        mgr.tick(40_040 + t * 40);
        let m = mgr.mascot(id).unwrap();
        if mgr.env().is_on_work_right(m.anchor) && m.anchor.y < 1000 && m.look_right {
            grabbed_right_wall = true;
            break;
        }
    }
    assert!(
        grabbed_right_wall,
        "arremessar contra a parede direita deveria agarrar a parede"
    );

    // 6. PlayGame spawns transient TV, and interrupting cleans up properly
    mgr.remove_mascot(id);
    let id = mgr
        .spawn_mascot(Point::new(700, work.bottom()), "PlayGame", false)
        .unwrap();
    let mut tv_id = None;
    for t in 0..30u64 {
        for ev in mgr.tick(50_000 + t * 40) {
            if let EngineEvent::MascotSpawned {
                mascot_id,
                transient: true,
                behavior,
            } = ev
            {
                if behavior == "PlayGameTV" {
                    tv_id = Some(mascot_id);
                }
            }
        }
    }
    assert!(
        tv_id.is_some(),
        "PlayGame deveria spawnar PlayGameTV transiente"
    );
    mgr.start_drag(id, Point::new(700, work.bottom() - 60));
    mgr.tick(52_000);
    assert!(mgr.mascot(id).unwrap().affordance.is_none());
    mgr.release_drag(id);

    // 7. Mysterious Shadow breeds a second non-transient mascot
    mgr.remove_mascot(id);
    if let Some(tid) = tv_id {
        mgr.remove_mascot(tid);
    }
    let id = mgr
        .spawn_mascot(Point::new(900, work.bottom()), "Mysterious Shadow", false)
        .unwrap();
    let mut bred = false;
    for t in 0..160u64 {
        for ev in mgr.tick(60_000 + t * 40) {
            if matches!(
                ev,
                EngineEvent::MascotSpawned {
                    transient: false,
                    ..
                }
            ) {
                bred = true;
            }
        }
        if mgr.mascots().iter().filter(|m| !m.transient).count() >= 2 {
            bred = true;
            break;
        }
    }
    assert!(bred, "Mysterious Shadow deveria gerar uma segunda mascote");
    assert!(mgr.mascot(id).is_some());
}
