//! XML action runner, 2D physics, `Affordance` synchronization, and multi-mascot manager.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use asuna_core::{Point, Rect, ShimejiSettings};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use crate::behaviors::{BehaviorEvent, CustomBehavior};
use crate::environment::EnvironmentState;
use crate::error::EngineError;
use crate::expr::{eval_bool, eval_condition, eval_number, EvalContext, ExprValue, MascotEvalView};
use crate::sprites::{MascotFrame, SpriteCache};
use crate::xml::{ActionDef, ActionNode, ActionType, BorderType, MascotConfig, PoseDef};

/// Unique runtime identifier for a mascot instance (including transient props like `PlayGameTV`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MascotId(pub u64);

/// Host-visible events emitted during [`MascotManager::tick`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineEvent {
    BehaviorEvent {
        mascot_id: MascotId,
        event: BehaviorEvent,
    },
    MascotSpawned {
        mascot_id: MascotId,
        transient: bool,
        behavior: String,
    },
    MascotRemoved {
        mascot_id: MascotId,
    },
    MoveActiveWindow {
        dx: i32,
        dy: i32,
    },
}

struct SpawnRequest {
    anchor: Point,
    look_right: bool,
    behavior: String,
    transient: bool,
}

#[derive(Debug, Clone)]
enum RunnerFrame {
    Sequence {
        action: ActionDef,
        child_idx: usize,
        parent_affordance: Option<String>,
        locals: HashMap<String, ExprValue>,
    },
    Leaf {
        action: ActionDef,
        poses: Vec<PoseDef>,
        pose_idx: usize,
        pose_tick: i32,
        total_ticks: i32,
        duration_limit: Option<i32>,
        vx: f64,
        vy: f64,
        fx: f64,
        fy: f64,
        target_x: Option<i32>,
        target_y: Option<i32>,
        target_x_expr: Option<String>,
        target_y_expr: Option<String>,
        foot_x: f64,
        gravity: f64,
        resistance_x: f64,
        resistance_y: f64,
        spawn_emitted: bool,
        parent_affordance: Option<String>,
        locals: HashMap<String, ExprValue>,
    },
}

#[derive(Debug, Clone)]
struct XmlActionRunner {
    stack: Vec<RunnerFrame>,
    finished: bool,
    remove_self: bool,
    lost_ground: bool,
    active_affordance: Option<String>,
}

/// Live runtime state of a single mascot or prop instance.
#[derive(Debug, Clone)]
pub struct Mascot {
    pub id: MascotId,
    pub anchor: Point,
    pub look_right: bool,
    pub transient: bool,
    pub current_behavior: String,
    pub affordance: Option<String>,
    pub dragging: bool,
    pub removed: bool,
    pub current_frame: Option<Arc<MascotFrame>>,
    pub custom_behavior: Option<CustomBehavior>,
    xml_runner: Option<XmlActionRunner>,
}

impl Mascot {
    /// Returns the world-space screen rectangle for this mascot's current rendered frame.
    pub fn bounds(&self) -> Rect {
        match &self.current_frame {
            Some(f) => {
                let tl = f.top_left_for_anchor(self.anchor);
                Rect::new(tl.x, tl.y, f.width as i32, f.height as i32)
            }
            None => Rect::new(self.anchor.x - 64, self.anchor.y - 128, 128, 128),
        }
    }

    /// Returns `true` when the mascot is grounded, not dragged, and not in an uninterruptable state.
    pub fn is_idle_for_interaction(&self, env: &EnvironmentState) -> bool {
        if self.transient || self.dragging || self.removed {
            return false;
        }
        if let Some(ref custom) = self.custom_behavior {
            if !custom.is_finished() {
                return false;
            }
        }
        if self.affordance.is_some() {
            return false;
        }
        env.is_on_any_floor(self.anchor)
    }
}

/// Runtime policy governing which autonomous behaviors and spawns are allowed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BehaviorPolicy {
    pub breeding: bool,
    pub transients: bool,
    pub transformation: bool,
    pub throwing: bool,
    pub sounds: bool,
    pub multiscreen: bool,
    pub disabled_behaviors: HashSet<String>,
}

impl Default for BehaviorPolicy {
    fn default() -> Self {
        Self {
            breeding: true,
            transients: true,
            transformation: true,
            throwing: true,
            sounds: true,
            multiscreen: true,
            disabled_behaviors: HashSet::new(),
        }
    }
}

impl BehaviorPolicy {
    /// Constructs a [`BehaviorPolicy`] from persisted [`ShimejiSettings`].
    pub fn from_settings(settings: &ShimejiSettings) -> Self {
        Self {
            breeding: settings.breeding,
            transients: settings.transients,
            transformation: settings.transformation,
            throwing: settings.throwing,
            sounds: settings.sounds,
            multiscreen: settings.multiscreen,
            disabled_behaviors: settings.disabled_behaviors.iter().cloned().collect(),
        }
    }

    /// Returns `true` when `name` is permitted by both global toggles and per-behavior disables.
    pub fn is_behavior_allowed(&self, name: &str) -> bool {
        if self.disabled_behaviors.contains(name) {
            return false;
        }
        if !self.breeding
            && matches!(
                name,
                "Mysterious Shadow" | "PullUpShimeji" | "SplitIntoTwo" | "Divided"
            )
        {
            return false;
        }
        if !self.transients && matches!(name, "PlayGame" | "PlayGameTV" | "PlayGameDestroy") {
            return false;
        }
        if !self.throwing && (name.starts_with("ThrowIE") || name.starts_with("ThrowWindow")) {
            return false;
        }
        true
    }
}

/// Snapshot of one live mascot for statistics / Studio UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MascotStatSnapshot {
    pub id: u64,
    pub behavior: String,
    pub anchor: Point,
    pub transient: bool,
    pub dragging: bool,
    pub caged: bool,
}

/// Aggregate snapshot of the engine state for statistics / Studio UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineStats {
    pub total_mascots: usize,
    pub primary_count: usize,
    pub transient_count: usize,
    pub paused: bool,
    pub following_cursor: bool,
    pub mascots: Vec<MascotStatSnapshot>,
}

/// Manages all active mascots, physics, XML behaviors, custom behaviors, and `Affordance` sync.
pub struct MascotManager {
    config: Arc<MascotConfig>,
    sprites: SpriteCache,
    env: EnvironmentState,
    policy: BehaviorPolicy,
    paused: bool,
    follow_cursor_mode: bool,
    allow_next_breed_once: bool,
    mascots: Vec<Mascot>,
    rng: StdRng,
    next_id: u64,
}

impl MascotManager {
    /// Creates a new manager using OS-seeded randomness.
    pub fn new(config: Arc<MascotConfig>, image_root: PathBuf, env: EnvironmentState) -> Self {
        Self {
            config,
            sprites: SpriteCache::new(image_root),
            env,
            policy: BehaviorPolicy::default(),
            paused: false,
            follow_cursor_mode: false,
            allow_next_breed_once: false,
            mascots: Vec::new(),
            rng: StdRng::from_entropy(),
            next_id: 1,
        }
    }

    /// Creates a deterministic manager seeded with `seed` (ideal for unit tests).
    pub fn with_seed(
        config: Arc<MascotConfig>,
        image_root: PathBuf,
        env: EnvironmentState,
        seed: u64,
    ) -> Self {
        Self {
            config,
            sprites: SpriteCache::new(image_root),
            env,
            policy: BehaviorPolicy::default(),
            paused: false,
            follow_cursor_mode: false,
            allow_next_breed_once: false,
            mascots: Vec::new(),
            rng: StdRng::seed_from_u64(seed),
            next_id: 1,
        }
    }

    pub fn policy(&self) -> &BehaviorPolicy {
        &self.policy
    }

    pub fn set_policy(&mut self, policy: BehaviorPolicy) {
        self.policy = policy;
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    pub fn is_following_cursor(&self) -> bool {
        self.follow_cursor_mode
    }

    /// Enables or disables continuous cursor-following mode.
    pub fn set_follow_cursor_mode(&mut self, enabled: bool) -> usize {
        self.follow_cursor_mode = enabled;
        if !enabled {
            return 0;
        }
        self.paused = false;
        let ids: Vec<MascotId> = self
            .mascots
            .iter()
            .filter(|m| {
                !m.transient
                    && !m.removed
                    && !matches!(m.custom_behavior, Some(CustomBehavior::Caged(_)))
            })
            .map(|m| m.id)
            .collect();
        let mut count = 0;
        for id in ids {
            if self.set_behavior(id, "ChaseMouse").is_ok() {
                count += 1;
            }
        }
        count
    }

    /// Toggles continuous cursor-following mode and returns the new state.
    pub fn toggle_follow_cursor(&mut self) -> bool {
        let next = !self.follow_cursor_mode;
        self.set_follow_cursor_mode(next);
        next
    }

    /// Commands all non-transient, non-caged mascots to chase the mouse cursor continuously.
    pub fn follow_cursor_all(&mut self) -> usize {
        self.set_follow_cursor_mode(true)
    }

    /// Triggers a behavior from the Settings Studio "Testar" button, unpausing, guarding
    /// internal behaviors (`PlayGameDestroy`, `PlayGameTV`, `Dragged`), and positioning the
    /// mascot on a valid surface so it does not abort on tick 1.
    pub fn trigger_behavior_for_test(
        &mut self,
        id: MascotId,
        behavior_name: &str,
    ) -> Result<String, EngineError> {
        self.paused = false;

        if behavior_name == "ChaseMouse" {
            self.set_follow_cursor_mode(true);
            return Ok("ChaseMouse".to_string());
        }
        self.follow_cursor_mode = false;

        let effective_name = match behavior_name {
            "PlayGameDestroy" | "PlayGameTV" => "PlayGame",
            "Dragged" => "Thrown",
            other => other,
        };

        let work_area = self.env.work_area;
        let ie_visible = self.env.active_ie.visible;
        let ie_rect = self.env.active_ie.rect;

        let Some(idx) = self.mascots.iter().position(|m| m.id == id) else {
            return Ok(effective_name.to_string());
        };
        self.mascots[idx].custom_behavior = None;
        self.mascots[idx].dragging = false;

        let mut anchor = self.mascots[idx].anchor;
        let mut look_right = self.mascots[idx].look_right;

        let is_airborne_action = matches!(effective_name, "Fall" | "Thrown" | "PullUp" | "Divided");
        let is_wall_action = matches!(
            effective_name,
            "ClimbAlongWall" | "ClimbHalfwayAlongWall" | "HoldOntoWall" | "FallFromWall"
        );
        let is_ceiling_action = matches!(
            effective_name,
            "ClimbAlongCeiling" | "HoldOntoCeiling" | "FallFromCeiling"
        );
        let is_ie_action = effective_name.contains("IE") || effective_name.contains("Ie");

        if is_airborne_action {
            if anchor.y >= work_area.bottom() - 40 {
                anchor.y = (work_area.y + 180).min(work_area.bottom() - 160);
            }
            if effective_name == "Thrown" {
                self.env.cursor.dx = if look_right { 18 } else { -18 };
                self.env.cursor.dy = -12;
            }
        } else if is_wall_action {
            if !self.env.is_on_any_wall(anchor) {
                let dist_left = (anchor.x - work_area.x).abs();
                let dist_right = (work_area.right() - anchor.x).abs();
                if dist_left <= dist_right {
                    anchor.x = work_area.x;
                    look_right = false;
                } else {
                    anchor.x = work_area.right();
                    look_right = true;
                }
                anchor.y = (work_area.bottom() - 220).max(work_area.y + 120);
            }
        } else if is_ceiling_action {
            if !self.env.is_on_any_ceiling(anchor) {
                anchor.x = anchor.x.clamp(work_area.x + 140, work_area.right() - 140);
                anchor.y = work_area.y;
            }
        } else if is_ie_action {
            if ie_visible {
                let mid_x = (ie_rect.x + ie_rect.right()) / 2;
                let mid_y = (ie_rect.y + ie_rect.bottom()) / 2;
                if effective_name.contains("IEBottom") {
                    anchor.x = anchor.x.clamp(ie_rect.x + 64, ie_rect.right() - 64);
                    anchor.y = ie_rect.bottom();
                } else if effective_name.contains("IELeftWall")
                    || effective_name.contains("ThrowIEFromLeft")
                {
                    anchor.x = ie_rect.x;
                    anchor.y = mid_y;
                    look_right = true;
                } else if effective_name.contains("IERightWall")
                    || effective_name.contains("ThrowIEFromRight")
                {
                    anchor.x = ie_rect.right();
                    anchor.y = mid_y;
                    look_right = false;
                } else if effective_name.contains("IEWall") {
                    anchor.x = ie_rect.x;
                    anchor.y = mid_y;
                    look_right = true;
                } else {
                    // Ceiling / AlongIE / EdgeOfIE
                    anchor.x = if effective_name.contains("LeftEdge") {
                        ie_rect.x + 32
                    } else if effective_name.contains("RightEdge") {
                        ie_rect.right() - 32
                    } else {
                        mid_x
                    };
                    anchor.y = ie_rect.y;
                }
            } else {
                anchor.y = work_area.bottom();
            }
        } else {
            if !self.env.is_on_any_floor(anchor) {
                anchor.y = work_area.bottom();
            }
            if effective_name == "PlayGame" {
                let min_x = work_area.x + 180;
                let max_x = (work_area.right() - 180).max(min_x);
                anchor.x = anchor.x.clamp(min_x, max_x);
            }
        }

        if matches!(effective_name, "Mysterious Shadow" | "PullUpShimeji") {
            self.allow_next_breed_once = true;
        }

        self.mascots[idx].anchor = anchor;
        self.mascots[idx].look_right = look_right;
        self.set_behavior(id, effective_name)?;
        Ok(effective_name.to_string())
    }

    /// Keeps only the first non-transient mascot (plus nothing else).
    pub fn reduce_to_one(&mut self) -> usize {
        let keep = self.primary_mascot().map(|m| m.id);
        let before = self.mascots.len();
        if let Some(keep_id) = keep {
            self.mascots.retain(|m| m.id == keep_id);
        }
        before.saturating_sub(self.mascots.len())
    }

    /// Removes all mascots except `keep_id`.
    pub fn dismiss_others(&mut self, keep_id: MascotId) -> usize {
        let before = self.mascots.len();
        self.mascots.retain(|m| m.id == keep_id);
        before.saturating_sub(self.mascots.len())
    }

    /// Removes every active mascot instance.
    pub fn dismiss_all(&mut self) -> usize {
        let count = self.mascots.len();
        self.mascots.clear();
        count
    }

    /// Clears cached rendered frames on live mascots so they immediately redraw at a new scale.
    pub fn invalidate_cached_frames(&mut self) {
        for m in &mut self.mascots {
            m.current_frame = None;
        }
    }

    /// Returns a lightweight snapshot of live mascot statistics.
    pub fn snapshot_stats(&self) -> EngineStats {
        let mascots: Vec<MascotStatSnapshot> = self
            .mascots
            .iter()
            .filter(|m| !m.removed)
            .map(|m| MascotStatSnapshot {
                id: m.id.0,
                behavior: m.current_behavior.clone(),
                anchor: m.anchor,
                transient: m.transient,
                dragging: m.dragging,
                caged: matches!(m.custom_behavior, Some(CustomBehavior::Caged(_))),
            })
            .collect();
        let transient_count = mascots.iter().filter(|m| m.transient).count();
        let primary_count = mascots.len().saturating_sub(transient_count);
        EngineStats {
            total_mascots: mascots.len(),
            primary_count,
            transient_count,
            paused: self.paused,
            following_cursor: self.follow_cursor_mode,
            mascots,
        }
    }

    pub fn config(&self) -> &MascotConfig {
        &self.config
    }

    pub fn env(&self) -> &EnvironmentState {
        &self.env
    }

    pub fn env_mut(&mut self) -> &mut EnvironmentState {
        &mut self.env
    }

    pub fn sprites_mut(&mut self) -> &mut SpriteCache {
        &mut self.sprites
    }

    pub fn mascots(&self) -> &[Mascot] {
        &self.mascots
    }

    pub fn mascot(&self, id: MascotId) -> Option<&Mascot> {
        self.mascots.iter().find(|m| m.id == id)
    }

    pub fn primary_mascot(&self) -> Option<&Mascot> {
        self.mascots.iter().find(|m| !m.transient && !m.removed)
    }

    /// Removes a mascot instance immediately (e.g. "Dismiss" menu command).
    pub fn remove_mascot(&mut self, id: MascotId) -> bool {
        let before = self.mascots.len();
        self.mascots.retain(|m| m.id != id);
        self.mascots.len() != before
    }

    pub fn visible_menu_behaviors(&self) -> Vec<&str> {
        self.config.visible_menu_behaviors()
    }

    /// Spawns a mascot running `behavior_name` at `anchor`.
    pub fn spawn_mascot(
        &mut self,
        anchor: Point,
        behavior_name: &str,
        transient: bool,
    ) -> Result<MascotId, EngineError> {
        self.spawn_mascot_internal(anchor, behavior_name, transient, false, true)
    }

    fn spawn_mascot_internal(
        &mut self,
        anchor: Point,
        behavior_name: &str,
        transient: bool,
        look_right: bool,
        has_manager: bool,
    ) -> Result<MascotId, EngineError> {
        let beh = self
            .config
            .get_behavior(behavior_name)
            .ok_or_else(|| EngineError::BehaviorNotFound(behavior_name.to_string()))?
            .clone();
        let action = self
            .config
            .get_action(&beh.action_name)
            .ok_or_else(|| EngineError::ActionNotFound(beh.action_name.clone()))?
            .clone();

        let id = MascotId(self.next_id);
        self.next_id += 1;

        let affordances = self.collect_affordances();
        let total_count = self.mascots.len() + 1;
        let mut runner = XmlActionRunner {
            stack: Vec::new(),
            finished: false,
            remove_self: false,
            lost_ground: false,
            active_affordance: None,
        };
        let mut rng_val = || self.rng.gen::<f64>();
        let eval_view = MascotEvalView {
            anchor,
            look_right,
            total_count,
            has_manager,
        };
        push_action(
            &mut runner,
            &self.config,
            action,
            HashMap::new(),
            None,
            &self.env,
            eval_view,
            &affordances,
            &mut rng_val,
        );
        let aff = runner.active_affordance.clone();

        let mascot = Mascot {
            id,
            anchor,
            look_right,
            transient,
            current_behavior: beh.name,
            affordance: aff,
            dragging: false,
            removed: false,
            current_frame: None,
            custom_behavior: None,
            xml_runner: Some(runner),
        };
        self.mascots.push(mascot);
        Ok(id)
    }

    /// Forces a mascot into an XML-defined behavior by name.
    pub fn set_behavior(&mut self, id: MascotId, behavior_name: &str) -> Result<(), EngineError> {
        let beh = self
            .config
            .get_behavior(behavior_name)
            .ok_or_else(|| EngineError::BehaviorNotFound(behavior_name.to_string()))?
            .clone();
        let action = self
            .config
            .get_action(&beh.action_name)
            .ok_or_else(|| EngineError::ActionNotFound(beh.action_name.clone()))?
            .clone();

        let affordances = self.collect_affordances();
        let total_count = self.mascots.len();
        let Some(idx) = self.mascots.iter().position(|m| m.id == id) else {
            return Ok(());
        };
        let anchor = self.mascots[idx].anchor;
        let look_right = self.mascots[idx].look_right;

        let mut runner = XmlActionRunner {
            stack: Vec::new(),
            finished: false,
            remove_self: false,
            lost_ground: false,
            active_affordance: None,
        };
        let mut rng_val = || self.rng.gen::<f64>();
        push_action(
            &mut runner,
            &self.config,
            action,
            HashMap::new(),
            None,
            &self.env,
            MascotEvalView {
                anchor,
                look_right,
                total_count,
                has_manager: true,
            },
            &affordances,
            &mut rng_val,
        );

        let m = &mut self.mascots[idx];
        m.current_behavior = beh.name;
        m.affordance = runner.active_affordance.clone();
        m.custom_behavior = None;
        m.dragging = behavior_name == "Dragged";
        m.xml_runner = Some(runner);
        Ok(())
    }

    /// Switches a mascot to one of the 8 custom behaviors.
    pub fn set_custom_behavior(&mut self, id: MascotId, custom: CustomBehavior) {
        self.follow_cursor_mode = false;
        if let Some(m) = self.mascots.iter_mut().find(|m| m.id == id) {
            m.dragging = false;
            m.affordance = None;
            m.xml_runner = None;
            m.custom_behavior = Some(custom);
        }
    }

    /// Begins dragging `id` (pulls out of cage cleanly if caged).
    /// Returns `true` if the mascot was caged and pulled free by dragging.
    pub fn start_drag(&mut self, id: MascotId, cursor: Point) -> bool {
        self.follow_cursor_mode = false;
        self.env.update_cursor(cursor);
        let was_caged = self
            .mascots
            .iter()
            .find(|m| m.id == id)
            .is_some_and(|m| matches!(m.custom_behavior, Some(CustomBehavior::Caged(_))));
        if let Some(m) = self.mascots.iter_mut().find(|m| m.id == id) {
            m.dragging = true;
            m.custom_behavior = None;
            m.affordance = None;
            if was_caged {
                tracing::debug!("Mascot {:?} dragged out of cage", id);
            }
        }
        let _ = self.set_behavior(id, "Dragged");
        was_caged
    }

    /// Keeps an active `EatAnticipate` mouth open and optionally turns toward `cursor_x`.
    /// Returns `true` if the mascot was in `EatAnticipate`.
    pub fn update_eat_anticipate_near(&mut self, id: MascotId, cursor_x: Option<i32>) -> bool {
        if let Some(m) = self.mascots.iter_mut().find(|m| m.id == id) {
            if let Some(CustomBehavior::EatAnticipate(ref mut eat)) = m.custom_behavior {
                eat.keep_open();
                if let Some(cx) = cursor_x {
                    m.look_right = cx >= m.anchor.x;
                }
                return true;
            }
        }
        false
    }

    /// Smoothly closes an active `EatAnticipate` mouth (`3→2→1→0→StandUp`).
    /// Returns `true` if the mascot was in `EatAnticipate`.
    pub fn request_close_eat_anticipate(&mut self, id: MascotId) -> bool {
        if let Some(m) = self.mascots.iter_mut().find(|m| m.id == id) {
            if let Some(CustomBehavior::EatAnticipate(ref mut eat)) = m.custom_behavior {
                eat.request_close();
                return true;
            }
        }
        false
    }

    /// Releases a dragged mascot into `Thrown`.
    pub fn release_drag(&mut self, id: MascotId) {
        if let Some(m) = self.mascots.iter_mut().find(|m| m.id == id) {
            m.dragging = false;
        }
        let _ = self.set_behavior(id, "Thrown");
    }

    /// Triggers graceful release on a caged mascot, returning `true` if it was caged.
    pub fn release_cage(&mut self, id: MascotId) -> bool {
        if let Some(m) = self.mascots.iter_mut().find(|m| m.id == id) {
            if let Some(CustomBehavior::Caged(ref mut caged)) = m.custom_behavior {
                caged.release();
                return true;
            }
        }
        false
    }

    /// Dismisses a sticky note with celebration animation, returning `true` if active.
    pub fn dismiss_sticky_note(&mut self, id: MascotId) -> bool {
        if let Some(m) = self.mascots.iter_mut().find(|m| m.id == id) {
            if let Some(CustomBehavior::HoldStickyNote(ref mut sticky)) = m.custom_behavior {
                sticky.dismiss_and_celebrate();
                return true;
            }
        }
        false
    }

    /// Advances all mascots by one simulation tick (~40ms) and returns host events.
    pub fn tick(&mut self, now_ms: u64) -> Vec<EngineEvent> {
        if self.paused {
            return Vec::new();
        }
        let mut events = Vec::new();
        let mut spawns: Vec<SpawnRequest> = Vec::new();
        let total_count = self.mascots.len();
        let work_area = self.env.work_area;

        let ids: Vec<MascotId> = self.mascots.iter().map(|m| m.id).collect();
        for id in ids {
            let affordances = self.collect_affordances();
            let Some(idx) = self.mascots.iter().position(|m| m.id == id) else {
                continue;
            };
            if self.mascots[idx].removed {
                continue;
            }

            // 1. Custom behavior takes precedence if attached
            if self.mascots[idx].custom_behavior.is_some() {
                let anchor = self.mascots[idx].anchor;
                let look_right = self.mascots[idx].look_right;
                let step_opt = self.mascots[idx]
                    .custom_behavior
                    .as_mut()
                    .map(|c| c.tick(anchor, look_right, work_area, now_ms));
                if let Some(step) = step_opt {
                    if let Some(a) = step.new_anchor {
                        self.mascots[idx].anchor = a;
                    }
                    if let Some(lr) = step.new_look_right {
                        self.mascots[idx].look_right = lr;
                    }
                    if let Some(fidx) = step.frame_index {
                        let lr = self.mascots[idx].look_right;
                        let frame = self.mascots[idx].custom_behavior.as_ref().and_then(|c| {
                            let frames = c.frames();
                            if frames.is_empty() {
                                None
                            } else {
                                Some(frames[fidx.min(frames.len() - 1)].frame(lr))
                            }
                        });
                        if frame.is_some() {
                            self.mascots[idx].current_frame = frame;
                        }
                    }
                    for ev in step.events {
                        events.push(EngineEvent::BehaviorEvent {
                            mascot_id: id,
                            event: ev,
                        });
                    }
                    if step.finished {
                        let on_surface = self.env.is_on_any_floor(self.mascots[idx].anchor);
                        let next_name = if on_surface {
                            step.finish_behavior_hint
                                .unwrap_or_else(|| "StandUp".to_string())
                        } else {
                            "Fall".to_string()
                        };
                        self.mascots[idx].custom_behavior = None;
                        let _ = self.set_behavior(id, &next_name);
                    }
                }
                continue;
            }

            // 2. XML action runner
            let mut m_anchor = self.mascots[idx].anchor;
            let mut m_look_right = self.mascots[idx].look_right;
            let m_dragging = self.mascots[idx].dragging;
            let mut pose_to_render: Option<PoseDef> = None;
            let mut runner_finished = false;
            let mut remove_self = false;
            let mut lost_ground = false;
            let mut runner_affordance = None;

            if let Some(mut runner) = self.mascots[idx].xml_runner.take() {
                let mut rng_fn = || self.rng.gen::<f64>();
                tick_runner(
                    &mut runner,
                    &self.config,
                    &self.env,
                    &affordances,
                    total_count,
                    m_dragging,
                    &mut m_anchor,
                    &mut m_look_right,
                    &mut pose_to_render,
                    &mut spawns,
                    &mut events,
                    &mut rng_fn,
                );
                runner_finished = runner.finished;
                remove_self = runner.remove_self;
                lost_ground = runner.lost_ground;
                runner_affordance = runner.active_affordance.clone();
                self.mascots[idx].xml_runner = Some(runner);
            }

            self.mascots[idx].anchor = m_anchor;
            self.mascots[idx].look_right = m_look_right;
            self.mascots[idx].affordance = runner_affordance;

            if let Some(pose) = pose_to_render {
                if let Some(pair) = self.sprites.get_pose_sprite(&pose.image, pose.image_anchor) {
                    self.mascots[idx].current_frame = Some(pair.frame(m_look_right));
                }
            }

            if remove_self {
                self.mascots[idx].removed = true;
                events.push(EngineEvent::MascotRemoved { mascot_id: id });
                continue;
            }

            if lost_ground && !self.mascots[idx].transient {
                let _ = self.set_behavior(id, "Fall");
                continue;
            }

            if self.follow_cursor_mode
                && !self.mascots[idx].transient
                && !self.mascots[idx].dragging
            {
                let clamped_cursor_x = self
                    .env
                    .cursor
                    .pos
                    .x
                    .clamp(work_area.x + 32, work_area.right() - 32);
                let dist_x = (clamped_cursor_x - self.mascots[idx].anchor.x).abs();
                let cur_beh = self.mascots[idx].current_behavior.clone();
                let on_floor = self.env.is_on_any_floor(self.mascots[idx].anchor);
                let on_wall_or_ceil = self.env.is_on_any_wall(self.mascots[idx].anchor)
                    || self.env.is_on_any_ceiling(self.mascots[idx].anchor);

                if on_wall_or_ceil && cur_beh != "ChaseMouse" && cur_beh != "Fall" {
                    let _ = self.set_behavior(id, "ChaseMouse");
                    continue;
                }
                if on_floor {
                    if dist_x > 84 && cur_beh != "ChaseMouse" {
                        let _ = self.set_behavior(id, "ChaseMouse");
                        continue;
                    }
                    if cur_beh == "SitAndFaceMouse" {
                        self.mascots[idx].look_right =
                            self.env.cursor.pos.x >= self.mascots[idx].anchor.x;
                    }
                }
                if runner_finished {
                    let next_name = if cur_beh == "ChaseMouse" {
                        if dist_x > 84 {
                            "ChaseMouse"
                        } else {
                            "SitAndFaceMouse"
                        }
                    } else if dist_x > 84 {
                        "ChaseMouse"
                    } else {
                        "SitAndFaceMouse"
                    };
                    let _ = self.set_behavior(id, next_name);
                    continue;
                }
            }

            if runner_finished {
                let next_name = self.choose_next_behavior(idx, &affordances);
                let _ = self.set_behavior(id, &next_name);
            }
        }

        // Remove self-destructed mascots
        self.mascots.retain(|m| !m.removed);

        // Enforce throwing policy on emitted MoveActiveWindow events
        if !self.policy.throwing {
            events.retain(|ev| !matches!(ev, EngineEvent::MoveActiveWindow { .. }));
        }

        // Process Breed spawn requests (respecting breeding & transients policy)
        for req in spawns {
            if req.transient && !self.policy.transients {
                continue;
            }
            if !req.transient && !self.policy.breeding {
                if self.allow_next_breed_once {
                    self.allow_next_breed_once = false;
                } else {
                    continue;
                }
            }
            if let Ok(new_id) = self.spawn_mascot_internal(
                req.anchor,
                &req.behavior,
                req.transient,
                req.look_right,
                false,
            ) {
                events.push(EngineEvent::MascotSpawned {
                    mascot_id: new_id,
                    transient: req.transient,
                    behavior: req.behavior,
                });
            }
        }

        events
    }

    fn collect_affordances(&self) -> HashSet<String> {
        self.mascots
            .iter()
            .filter(|m| !m.removed)
            .filter_map(|m| m.affordance.clone())
            .collect()
    }

    fn choose_next_behavior(&mut self, idx: usize, affordances: &HashSet<String>) -> String {
        let m = &self.mascots[idx];
        let current_name = m.current_behavior.clone();
        let eval_view = MascotEvalView {
            anchor: m.anchor,
            look_right: m.look_right,
            total_count: self.mascots.len(),
            has_manager: true,
        };

        let mut candidates: Vec<(String, i32)> = Vec::new();
        let mut add_defaults = true;

        if let Some(beh) = self.config.get_behavior(&current_name) {
            if let Some(ref next_list) = beh.next_behaviors {
                add_defaults = next_list.add;
                for r in &next_list.refs {
                    if r.frequency <= 0 || !self.policy.is_behavior_allowed(&r.name) {
                        continue;
                    }
                    let locals = HashMap::new();
                    let mut rng_fn = || self.rng.gen::<f64>();
                    let ok = eval_condition(
                        r.condition.as_deref(),
                        &mut EvalContext {
                            env: &self.env,
                            mascot: eval_view,
                            locals: &locals,
                            active_affordances: affordances,
                            random_fn: &mut rng_fn,
                        },
                    )
                    .unwrap_or(false);
                    if ok {
                        candidates.push((r.name.clone(), r.frequency));
                    }
                }
            }
        }

        if add_defaults {
            for beh in &self.config.behaviors {
                if beh.frequency <= 0 || !self.policy.is_behavior_allowed(&beh.name) {
                    continue;
                }
                let locals = HashMap::new();
                let mut rng_fn = || self.rng.gen::<f64>();
                let ok = eval_condition(
                    beh.condition.as_deref(),
                    &mut EvalContext {
                        env: &self.env,
                        mascot: eval_view,
                        locals: &locals,
                        active_affordances: affordances,
                        random_fn: &mut rng_fn,
                    },
                )
                .unwrap_or(false);
                if ok {
                    candidates.push((beh.name.clone(), beh.frequency));
                }
            }
        }

        let total_weight: i32 = candidates.iter().map(|(_, w)| *w).sum();
        if total_weight <= 0 {
            return if self.env.is_on_any_floor(eval_view.anchor)
                || self.env.is_on_any_wall(eval_view.anchor)
                || self.env.is_on_any_ceiling(eval_view.anchor)
            {
                "StandUp".to_string()
            } else {
                "Fall".to_string()
            };
        }

        // Never pick a floor-only action when floating in pure mid-air
        if !m.transient
            && !self.env.is_on_any_floor(eval_view.anchor)
            && !self.env.is_on_any_wall(eval_view.anchor)
            && !self.env.is_on_any_ceiling(eval_view.anchor)
        {
            return "Fall".to_string();
        }

        let mut pick = self.rng.gen_range(0..total_weight);
        for (name, w) in candidates {
            if pick < w {
                return name;
            }
            pick -= w;
        }
        "StandUp".to_string()
    }
}

#[allow(clippy::too_many_arguments)]
fn push_action(
    runner: &mut XmlActionRunner,
    config: &MascotConfig,
    action: ActionDef,
    mut locals: HashMap<String, ExprValue>,
    parent_affordance: Option<String>,
    env: &EnvironmentState,
    eval_view: MascotEvalView,
    affordances: &HashSet<String>,
    rng_fn: &mut dyn FnMut() -> f64,
) {
    // Check action's own condition before entering
    let cond_ok = eval_condition(
        action.condition.as_deref(),
        &mut EvalContext {
            env,
            mascot: eval_view,
            locals: &locals,
            active_affordances: affordances,
            random_fn: rng_fn,
        },
    )
    .unwrap_or(false);
    if !cond_ok {
        return;
    }

    let eff_affordance = action.affordance.clone().or(parent_affordance);
    runner.active_affordance = eff_affordance.clone();

    match action.action_type {
        ActionType::Sequence => {
            runner.stack.push(RunnerFrame::Sequence {
                action,
                child_idx: 0,
                parent_affordance: eff_affordance,
                locals,
            });
        }
        ActionType::Select => {
            for node in &action.children {
                if let Some((child_def, child_locals)) =
                    resolve_child_node(node, config, &locals, env, eval_view, affordances, rng_fn)
                {
                    let ok = eval_condition(
                        child_def.condition.as_deref(),
                        &mut EvalContext {
                            env,
                            mascot: eval_view,
                            locals: &child_locals,
                            active_affordances: affordances,
                            random_fn: rng_fn,
                        },
                    )
                    .unwrap_or(false);
                    if ok {
                        push_action(
                            runner,
                            config,
                            child_def,
                            child_locals,
                            eff_affordance,
                            env,
                            eval_view,
                            affordances,
                            rng_fn,
                        );
                        break;
                    }
                }
            }
        }
        ActionType::Stay | ActionType::Move | ActionType::Animate | ActionType::Embedded => {
            let mut ctx = EvalContext {
                env,
                mascot: eval_view,
                locals: &locals,
                active_affordances: affordances,
                random_fn: rng_fn,
            };
            let duration_limit = action
                .attrs
                .get("Duration")
                .map(|s| eval_number(Some(s), &mut ctx, 1.0).round() as i32);
            let target_x_expr = action
                .attrs
                .get("TargetX")
                .filter(|s| s.trim().starts_with("#{"))
                .cloned();
            let target_y_expr = action
                .attrs
                .get("TargetY")
                .filter(|s| s.trim().starts_with("#{"))
                .cloned();
            let target_x = action
                .attrs
                .get("TargetX")
                .map(|s| eval_number(Some(s), &mut ctx, eval_view.anchor.x as f64).round() as i32);
            let target_y = action
                .attrs
                .get("TargetY")
                .map(|s| eval_number(Some(s), &mut ctx, eval_view.anchor.y as f64).round() as i32);
            let vx = eval_number(
                action.attrs.get("InitialVX").map(String::as_str),
                &mut ctx,
                0.0,
            );
            let vy = eval_number(
                action.attrs.get("InitialVY").map(String::as_str),
                &mut ctx,
                0.0,
            );
            let gravity = eval_number(
                action.attrs.get("Gravity").map(String::as_str),
                &mut ctx,
                2.0,
            );
            let resistance_x = eval_number(
                action.attrs.get("RegistanceX").map(String::as_str),
                &mut ctx,
                0.05,
            );
            let resistance_y = eval_number(
                action.attrs.get("RegistanceY").map(String::as_str),
                &mut ctx,
                0.1,
            );

            if let Some(tx) = target_x {
                locals.insert("TargetX".into(), ExprValue::Number(tx as f64));
            }
            if let Some(ty) = target_y {
                locals.insert("TargetY".into(), ExprValue::Number(ty as f64));
            }
            locals.insert("FootX".into(), ExprValue::Number(eval_view.anchor.x as f64));

            let poses =
                select_animation_poses(&action, env, eval_view, &locals, affordances, rng_fn);

            runner.stack.push(RunnerFrame::Leaf {
                action,
                poses,
                pose_idx: 0,
                pose_tick: 0,
                total_ticks: 0,
                duration_limit,
                vx,
                vy,
                fx: eval_view.anchor.x as f64,
                fy: eval_view.anchor.y as f64,
                target_x,
                target_y,
                target_x_expr,
                target_y_expr,
                foot_x: eval_view.anchor.x as f64,
                gravity,
                resistance_x,
                resistance_y,
                spawn_emitted: false,
                parent_affordance: eff_affordance,
                locals,
            });
        }
    }
}

fn resolve_child_node(
    node: &ActionNode,
    config: &MascotConfig,
    parent_locals: &HashMap<String, ExprValue>,
    env: &EnvironmentState,
    eval_view: MascotEvalView,
    affordances: &HashSet<String>,
    rng_fn: &mut dyn FnMut() -> f64,
) -> Option<(ActionDef, HashMap<String, ExprValue>)> {
    match node {
        ActionNode::Inline(def) => Some((def.clone(), parent_locals.clone())),
        ActionNode::Reference { name, attrs } => {
            let mut def = config.get_action(name)?.clone();
            let mut locals = parent_locals.clone();
            for (k, v) in attrs {
                if k == "Name" {
                    continue;
                }
                if k == "Condition" {
                    def.condition = Some(v.clone());
                } else {
                    def.attrs.insert(k.clone(), v.clone());
                    let mut ctx = EvalContext {
                        env,
                        mascot: eval_view,
                        locals: &locals,
                        active_affordances: affordances,
                        random_fn: rng_fn,
                    };
                    if k == "Gap" {
                        let gap = eval_number(Some(v), &mut ctx, 0.0).clamp(-48.0, 48.0);
                        locals.insert(k.clone(), ExprValue::Number(gap));
                    }
                }
            }
            Some((def, locals))
        }
    }
}

fn select_animation_poses(
    action: &ActionDef,
    env: &EnvironmentState,
    eval_view: MascotEvalView,
    locals: &HashMap<String, ExprValue>,
    affordances: &HashSet<String>,
    rng_fn: &mut dyn FnMut() -> f64,
) -> Vec<PoseDef> {
    for anim in &action.animations {
        let ok = eval_condition(
            anim.condition.as_deref(),
            &mut EvalContext {
                env,
                mascot: eval_view,
                locals,
                active_affordances: affordances,
                random_fn: rng_fn,
            },
        )
        .unwrap_or(false);
        if ok {
            return anim.poses.clone();
        }
    }
    action
        .animations
        .first()
        .map(|a| a.poses.clone())
        .unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
fn tick_runner(
    runner: &mut XmlActionRunner,
    config: &MascotConfig,
    env: &EnvironmentState,
    affordances: &HashSet<String>,
    total_count: usize,
    dragging: bool,
    anchor: &mut Point,
    look_right: &mut bool,
    pose_out: &mut Option<PoseDef>,
    spawns: &mut Vec<SpawnRequest>,
    events: &mut Vec<EngineEvent>,
    rng_fn: &mut dyn FnMut() -> f64,
) {
    let mut safety = 0;
    while safety < 32 {
        safety += 1;
        let eval_view = MascotEvalView {
            anchor: *anchor,
            look_right: *look_right,
            total_count,
            has_manager: true,
        };

        let Some(frame) = runner.stack.pop() else {
            runner.finished = true;
            runner.active_affordance = None;
            return;
        };

        match frame {
            RunnerFrame::Sequence {
                action,
                mut child_idx,
                parent_affordance,
                locals,
            } => {
                if child_idx >= action.children.len() {
                    if action.loop_action && !action.children.is_empty() {
                        child_idx = 0;
                    } else {
                        continue;
                    }
                }
                let node = action.children[child_idx].clone();
                runner.stack.push(RunnerFrame::Sequence {
                    action,
                    child_idx: child_idx + 1,
                    parent_affordance: parent_affordance.clone(),
                    locals: locals.clone(),
                });
                if let Some((child_def, child_locals)) =
                    resolve_child_node(&node, config, &locals, env, eval_view, affordances, rng_fn)
                {
                    push_action(
                        runner,
                        config,
                        child_def,
                        child_locals,
                        parent_affordance,
                        env,
                        eval_view,
                        affordances,
                        rng_fn,
                    );
                }
            }
            RunnerFrame::Leaf {
                action,
                mut poses,
                mut pose_idx,
                mut pose_tick,
                mut total_ticks,
                duration_limit,
                mut vx,
                mut vy,
                mut fx,
                mut fy,
                mut target_x,
                mut target_y,
                target_x_expr,
                target_y_expr,
                mut foot_x,
                gravity,
                resistance_x,
                resistance_y,
                mut spawn_emitted,
                parent_affordance,
                mut locals,
            } => {
                runner.active_affordance = parent_affordance.clone();

                // Re-check dynamic #{...} ongoing conditions (ScriptFilter.ALWAYS);
                // ${...} conditions (ScriptFilter.ONCE) are evaluated only once in push_action.
                if let Some(cond) = action.condition.as_deref() {
                    if cond.trim().starts_with("#{") {
                        let still_ok = eval_condition(
                            Some(cond),
                            &mut EvalContext {
                                env,
                                mascot: eval_view,
                                locals: &locals,
                                active_affordances: affordances,
                                random_fn: rng_fn,
                            },
                        )
                        .unwrap_or(false);
                        if !still_ok {
                            continue;
                        }
                    }
                }

                // Embedded instant / specialized actions
                if action.action_type == ActionType::Embedded {
                    let class = action.class_name.as_deref().unwrap_or("");
                    match class {
                        "com.group_finity.mascot.action.Look" => {
                            let mut ctx = EvalContext {
                                env,
                                mascot: eval_view,
                                locals: &locals,
                                active_affordances: affordances,
                                random_fn: rng_fn,
                            };
                            *look_right = eval_bool(
                                action.attrs.get("LookRight").map(String::as_str),
                                &mut ctx,
                                !*look_right,
                            );
                            continue;
                        }
                        "com.group_finity.mascot.action.Offset" => {
                            let mut ctx = EvalContext {
                                env,
                                mascot: eval_view,
                                locals: &locals,
                                active_affordances: affordances,
                                random_fn: rng_fn,
                            };
                            let dx = eval_number(
                                action.attrs.get("X").map(String::as_str),
                                &mut ctx,
                                0.0,
                            )
                            .round() as i32;
                            let dy = eval_number(
                                action.attrs.get("Y").map(String::as_str),
                                &mut ctx,
                                0.0,
                            )
                            .round() as i32;
                            anchor.x += dx;
                            anchor.y += dy;
                            continue;
                        }
                        "com.group_finity.mascot.action.SelfDestruct" => {
                            if let Some(p) = poses.first() {
                                *pose_out = Some(p.clone());
                            }
                            runner.remove_self = true;
                            runner.finished = true;
                            return;
                        }
                        "com.group_finity.mascot.action.Dragged" => {
                            if !dragging {
                                continue;
                            }
                            anchor.x = env
                                .cursor
                                .pos
                                .x
                                .clamp(env.work_area.x, env.work_area.right());
                            anchor.y = (env.cursor.pos.y + 115)
                                .clamp(env.work_area.y, env.work_area.bottom());
                            foot_x += ((env.cursor.pos.x as f64) - foot_x) * 0.25;
                            locals.insert("FootX".into(), ExprValue::Number(foot_x));
                            poses = select_animation_poses(
                                &action,
                                env,
                                MascotEvalView {
                                    anchor: *anchor,
                                    look_right: *look_right,
                                    total_count,
                                    has_manager: true,
                                },
                                &locals,
                                affordances,
                                rng_fn,
                            );
                            if !poses.is_empty() {
                                pose_idx %= poses.len();
                                *pose_out = Some(poses[pose_idx].clone());
                            }
                            runner.stack.push(RunnerFrame::Leaf {
                                action,
                                poses,
                                pose_idx,
                                pose_tick: pose_tick + 1,
                                total_ticks: total_ticks + 1,
                                duration_limit,
                                vx,
                                vy,
                                fx: anchor.x as f64,
                                fy: anchor.y as f64,
                                target_x,
                                target_y,
                                target_x_expr,
                                target_y_expr,
                                foot_x,
                                gravity,
                                resistance_x,
                                resistance_y,
                                spawn_emitted,
                                parent_affordance,
                                locals,
                            });
                            return;
                        }
                        "com.group_finity.mascot.action.Fall" => {
                            // Air physics with drag and gravity
                            vx -= vx * resistance_x;
                            vy = vy - vy * resistance_y + gravity;
                            fx += vx;
                            fy += vy;
                            let mut next_x = fx.round() as i32;
                            let mut next_y = fy.round() as i32;
                            let mut hit_wall = false;

                            // Clamp side walls and trigger wall-grab when thrown/moving into a wall while airborne
                            let airborne = next_y < env.work_area.bottom() - 16;
                            if next_x <= env.work_area.x {
                                next_x = env.work_area.x;
                                fx = next_x as f64;
                                if airborne && vx < -1.0 {
                                    *look_right = false;
                                    hit_wall = true;
                                }
                                vx = 0.0;
                            } else if next_x >= env.work_area.right() {
                                next_x = env.work_area.right();
                                fx = next_x as f64;
                                if airborne && vx > 1.0 {
                                    *look_right = true;
                                    hit_wall = true;
                                }
                                vx = 0.0;
                            } else if airborne
                                && env.active_ie.visible
                                && next_y >= env.active_ie.rect.y
                                && next_y <= env.active_ie.rect.bottom()
                            {
                                if vx > 1.0
                                    && anchor.x <= env.active_ie.rect.x
                                    && next_x >= env.active_ie.rect.x
                                {
                                    next_x = env.active_ie.rect.x;
                                    fx = next_x as f64;
                                    *look_right = true;
                                    hit_wall = true;
                                    vx = 0.0;
                                } else if vx < -1.0
                                    && anchor.x >= env.active_ie.rect.right()
                                    && next_x <= env.active_ie.rect.right()
                                {
                                    next_x = env.active_ie.rect.right();
                                    fx = next_x as f64;
                                    *look_right = false;
                                    hit_wall = true;
                                    vx = 0.0;
                                }
                            }

                            // Land on active window top border if falling across it
                            let mut landed = false;
                            if vy >= 0.0
                                && env.active_ie.visible
                                && next_x >= env.active_ie.rect.x
                                && next_x <= env.active_ie.rect.right()
                                && anchor.y <= env.active_ie.rect.y
                                && next_y >= env.active_ie.rect.y
                            {
                                next_y = env.active_ie.rect.y;
                                landed = true;
                            }
                            if next_y >= env.work_area.bottom() {
                                next_y = env.work_area.bottom();
                                landed = true;
                            }

                            *anchor = Point::new(next_x, next_y);
                            if !poses.is_empty() {
                                let p = &poses[pose_idx % poses.len()];
                                *pose_out = Some(p.clone());
                                pose_tick += 1;
                                if pose_tick >= p.duration {
                                    pose_tick = 0;
                                    pose_idx = (pose_idx + 1) % poses.len();
                                }
                            }
                            if hit_wall || landed {
                                continue;
                            }
                            runner.stack.push(RunnerFrame::Leaf {
                                action,
                                poses,
                                pose_idx,
                                pose_tick,
                                total_ticks: total_ticks + 1,
                                duration_limit,
                                vx,
                                vy,
                                fx,
                                fy,
                                target_x,
                                target_y,
                                target_x_expr,
                                target_y_expr,
                                foot_x,
                                gravity,
                                resistance_x,
                                resistance_y,
                                spawn_emitted,
                                parent_affordance,
                                locals,
                            });
                            return;
                        }
                        "com.group_finity.mascot.action.FallWithIE" => {
                            if !env.active_ie.visible {
                                runner.lost_ground = true;
                                runner.finished = true;
                                return;
                            }
                            vy = vy - vy * resistance_y + gravity;
                            fy += vy;
                            let next_y = (fy.round() as i32).min(env.work_area.bottom());
                            let dy = next_y - anchor.y;
                            anchor.y = next_y;
                            if dy != 0 {
                                events.push(EngineEvent::MoveActiveWindow { dx: 0, dy });
                            }
                            if !poses.is_empty() {
                                *pose_out = Some(poses[pose_idx % poses.len()].clone());
                            }
                            if next_y >= env.work_area.bottom() {
                                continue;
                            }
                            runner.stack.push(RunnerFrame::Leaf {
                                action,
                                poses,
                                pose_idx,
                                pose_tick: pose_tick + 1,
                                total_ticks: total_ticks + 1,
                                duration_limit,
                                vx,
                                vy,
                                fx,
                                fy,
                                target_x,
                                target_y,
                                target_x_expr,
                                target_y_expr,
                                foot_x,
                                gravity,
                                resistance_x,
                                resistance_y,
                                spawn_emitted,
                                parent_affordance,
                                locals,
                            });
                            return;
                        }
                        "com.group_finity.mascot.action.Breed" => {
                            if !poses.is_empty() {
                                let p = &poses[pose_idx % poses.len()];
                                *pose_out = Some(p.clone());
                                pose_tick += 1;
                                if pose_tick >= p.duration {
                                    pose_tick = 0;
                                    pose_idx += 1;
                                }
                            } else {
                                pose_idx = 1;
                            }
                            let anim_done = pose_idx >= poses.len();
                            if anim_done && !spawn_emitted {
                                spawn_emitted = true;
                                if let Some(born_behavior) = action.attrs.get("BornBehavior") {
                                    let mut ctx = EvalContext {
                                        env,
                                        mascot: eval_view,
                                        locals: &locals,
                                        active_affordances: affordances,
                                        random_fn: rng_fn,
                                    };
                                    let born_x = eval_number(
                                        action.attrs.get("BornX").map(String::as_str),
                                        &mut ctx,
                                        0.0,
                                    )
                                    .round()
                                        as i32;
                                    let born_y = eval_number(
                                        action.attrs.get("BornY").map(String::as_str),
                                        &mut ctx,
                                        0.0,
                                    )
                                    .round()
                                        as i32;
                                    let transient = action
                                        .attrs
                                        .get("BornTransient")
                                        .map(|s| s.eq_ignore_ascii_case("true"))
                                        .unwrap_or(false);
                                    let spawn_x = if *look_right {
                                        anchor.x - born_x
                                    } else {
                                        anchor.x + born_x
                                    };
                                    let spawn_y = anchor.y + born_y;
                                    spawns.push(SpawnRequest {
                                        anchor: Point::new(spawn_x, spawn_y),
                                        look_right: *look_right,
                                        behavior: born_behavior.clone(),
                                        transient,
                                    });
                                }
                            }
                            if anim_done {
                                continue;
                            }
                            runner.stack.push(RunnerFrame::Leaf {
                                action,
                                poses,
                                pose_idx,
                                pose_tick,
                                total_ticks: total_ticks + 1,
                                duration_limit,
                                vx,
                                vy,
                                fx,
                                fy,
                                target_x,
                                target_y,
                                target_x_expr,
                                target_y_expr,
                                foot_x,
                                gravity,
                                resistance_x,
                                resistance_y,
                                spawn_emitted,
                                parent_affordance,
                                locals,
                            });
                            return;
                        }
                        "com.group_finity.mascot.action.Jump" => {
                            let tx = target_x.unwrap_or(anchor.x);
                            let ty = target_y.unwrap_or(anchor.y);
                            if tx != anchor.x {
                                *look_right = tx > anchor.x;
                            }
                            let dx = (tx - anchor.x) as f64;
                            let dy = (ty - anchor.y) as f64;
                            let dist = dx.hypot(dy);
                            let speed = eval_number(
                                action.attrs.get("VelocityParam").map(String::as_str),
                                &mut EvalContext {
                                    env,
                                    mascot: eval_view,
                                    locals: &locals,
                                    active_affordances: affordances,
                                    random_fn: rng_fn,
                                },
                                20.0,
                            )
                            .max(1.0);
                            if !poses.is_empty() {
                                *pose_out = Some(poses[0].clone());
                            }
                            if dist <= speed {
                                *anchor = Point::new(tx, ty);
                                continue;
                            }
                            anchor.x += (dx / dist * speed).round() as i32;
                            anchor.y += (dy / dist * speed).round() as i32;
                            runner.stack.push(RunnerFrame::Leaf {
                                action,
                                poses,
                                pose_idx,
                                pose_tick,
                                total_ticks: total_ticks + 1,
                                duration_limit,
                                vx,
                                vy,
                                fx: anchor.x as f64,
                                fy: anchor.y as f64,
                                target_x,
                                target_y,
                                target_x_expr,
                                target_y_expr,
                                foot_x,
                                gravity,
                                resistance_x,
                                resistance_y,
                                spawn_emitted,
                                parent_affordance,
                                locals,
                            });
                            return;
                        }
                        "com.group_finity.mascot.action.WalkWithIE"
                        | "com.group_finity.mascot.action.ThrowIE" => {
                            if env.active_ie.visible {
                                let step_dx = if *look_right { 2 } else { -2 };
                                events.push(EngineEvent::MoveActiveWindow { dx: step_dx, dy: 0 });
                            }
                            if !poses.is_empty() {
                                let p = &poses[pose_idx % poses.len()];
                                *pose_out = Some(p.clone());
                                pose_tick += 1;
                                if pose_tick >= p.duration {
                                    pose_tick = 0;
                                    pose_idx += 1;
                                }
                            } else {
                                pose_idx = 1;
                            }
                            if pose_idx >= poses.len() {
                                continue;
                            }
                            runner.stack.push(RunnerFrame::Leaf {
                                action,
                                poses,
                                pose_idx,
                                pose_tick,
                                total_ticks: total_ticks + 1,
                                duration_limit,
                                vx,
                                vy,
                                fx,
                                fy,
                                target_x,
                                target_y,
                                target_x_expr,
                                target_y_expr,
                                foot_x,
                                gravity,
                                resistance_x,
                                resistance_y,
                                spawn_emitted,
                                parent_affordance,
                                locals,
                            });
                            return;
                        }
                        _ => {}
                    }
                }

                // Track moving activeIE borders like Java's BorderedAction.tick() (`border.move(anchor)`).
                if action.border_type != BorderType::None
                    && env.active_ie.visible
                    && (env.active_ie.dleft != 0 || env.active_ie.dtop != 0)
                {
                    let prev_ie = Rect::new(
                        env.active_ie.rect.x - env.active_ie.dleft,
                        env.active_ie.rect.y - env.active_ie.dtop,
                        env.active_ie.rect.width,
                        env.active_ie.rect.height,
                    );
                    let on_prev_ie_border = match action.border_type {
                        BorderType::Floor => {
                            !env.is_on_floor(*anchor)
                                && anchor.y == prev_ie.y
                                && anchor.x >= prev_ie.x
                                && anchor.x <= prev_ie.right()
                        }
                        BorderType::Ceiling => {
                            !env.is_on_ceiling(*anchor)
                                && anchor.y == prev_ie.bottom()
                                && anchor.x >= prev_ie.x
                                && anchor.x <= prev_ie.right()
                        }
                        BorderType::Wall => {
                            !env.is_on_work_left(*anchor)
                                && !env.is_on_work_right(*anchor)
                                && anchor.y >= prev_ie.y
                                && anchor.y <= prev_ie.bottom()
                                && (anchor.x == prev_ie.x || anchor.x == prev_ie.right())
                        }
                        BorderType::None => false,
                    };
                    if on_prev_ie_border {
                        anchor.x = (anchor.x + env.active_ie.dleft)
                            .clamp(env.work_area.x, env.work_area.right());
                        anchor.y = (anchor.y + env.active_ie.dtop)
                            .clamp(env.work_area.y, env.work_area.bottom());
                    }
                }

                // Border integrity check BEFORE executing Stay/Move/Animate (prevents mid-air floating).
                let border_ok = match action.border_type {
                    BorderType::Floor => env.is_on_any_floor(*anchor),
                    BorderType::Ceiling => env.is_on_any_ceiling(*anchor),
                    BorderType::Wall => env.is_on_any_wall(*anchor),
                    BorderType::None => true,
                };
                if !border_ok && action.border_type != BorderType::None {
                    runner.lost_ground = true;
                    runner.finished = true;
                    return;
                }

                // Re-evaluate dynamic #{...} targets each tick (e.g. ChaseMouse, dynamic wall bounds)
                if let Some(ref expr) = target_x_expr {
                    let mut ctx = EvalContext {
                        env,
                        mascot: eval_view,
                        locals: &locals,
                        active_affordances: affordances,
                        random_fn: rng_fn,
                    };
                    let val = eval_number(Some(expr), &mut ctx, anchor.x as f64).round() as i32;
                    target_x = Some(val);
                    locals.insert("TargetX".into(), ExprValue::Number(val as f64));
                }
                if let Some(ref expr) = target_y_expr {
                    let mut ctx = EvalContext {
                        env,
                        mascot: eval_view,
                        locals: &locals,
                        active_affordances: affordances,
                        random_fn: rng_fn,
                    };
                    let val = eval_number(Some(expr), &mut ctx, anchor.y as f64).round() as i32;
                    target_y = Some(val);
                    locals.insert("TargetY".into(), ExprValue::Number(val as f64));
                }

                // Auto-orient facing direction for horizontal Move actions and re-select ClimbWall poses.
                if action.action_type == ActionType::Move {
                    if action.border_type == BorderType::Wall {
                        if let Some(ty) = target_y {
                            locals.insert("TargetY".into(), ExprValue::Number(ty as f64));
                            let new_poses = select_animation_poses(
                                &action,
                                env,
                                eval_view,
                                &locals,
                                affordances,
                                rng_fn,
                            );
                            if !new_poses.is_empty() {
                                poses = new_poses;
                            }
                        }
                    } else if let Some(tx) = target_x {
                        if tx > anchor.x {
                            *look_right = true;
                        } else if tx < anchor.x {
                            *look_right = false;
                        }
                    }
                }

                // Standard Stay / Move / Animate execution
                if poses.is_empty() {
                    continue;
                }
                if let Some(limit) = duration_limit {
                    if total_ticks >= limit {
                        continue;
                    }
                } else if action.action_type == ActionType::Animate && pose_idx >= poses.len() {
                    continue;
                }

                if pose_idx >= poses.len() {
                    pose_idx = 0;
                }
                let pose = &poses[pose_idx];
                *pose_out = Some(pose.clone());

                if action.action_type == ActionType::Move
                    || (action.action_type == ActionType::Animate
                        && (pose.velocity.x != 0 || pose.velocity.y != 0))
                {
                    let prev_x = anchor.x;
                    let prev_y = anchor.y;
                    let move_x = if *look_right {
                        -pose.velocity.x
                    } else {
                        pose.velocity.x
                    };
                    anchor.x = (anchor.x + move_x).clamp(env.work_area.x, env.work_area.right());
                    anchor.y =
                        (anchor.y + pose.velocity.y).clamp(env.work_area.y, env.work_area.bottom());

                    if let Some(tx) = target_x {
                        let clamped_tx = tx.clamp(env.work_area.x, env.work_area.right());
                        if prev_x == clamped_tx
                            || (move_x > 0 && anchor.x >= clamped_tx)
                            || (move_x < 0 && anchor.x <= clamped_tx)
                        {
                            anchor.x = clamped_tx;
                            continue;
                        }
                    }
                    if let Some(ty) = target_y {
                        let clamped_ty = ty.clamp(env.work_area.y, env.work_area.bottom());
                        if prev_y == clamped_ty
                            || (pose.velocity.y > 0 && anchor.y >= clamped_ty)
                            || (pose.velocity.y < 0 && anchor.y <= clamped_ty)
                        {
                            anchor.y = clamped_ty;
                            continue;
                        }
                    }

                    if move_x == 0
                        && pose.velocity.y == 0
                        && duration_limit.is_none()
                        && pose_idx + 1 >= poses.len()
                        && pose_tick + 1 >= pose.duration
                    {
                        continue;
                    }
                }

                pose_tick += 1;
                total_ticks += 1;
                if pose_tick >= pose.duration {
                    pose_tick = 0;
                    pose_idx += 1;
                }

                if action.action_type == ActionType::Animate
                    && duration_limit.is_none()
                    && pose_idx >= poses.len()
                {
                    continue;
                }

                runner.stack.push(RunnerFrame::Leaf {
                    action,
                    poses,
                    pose_idx,
                    pose_tick,
                    total_ticks,
                    duration_limit,
                    vx,
                    vy,
                    fx: anchor.x as f64,
                    fy: anchor.y as f64,
                    target_x,
                    target_y,
                    target_x_expr,
                    target_y_expr,
                    foot_x,
                    gravity,
                    resistance_x,
                    resistance_y,
                    spawn_emitted,
                    parent_affordance,
                    locals,
                });
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn asuna_img_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("img")
            .join("Asuna")
    }

    fn load_manager(seed: u64) -> MascotManager {
        let img = asuna_img_dir();
        let cfg = Arc::new(MascotConfig::load_from_dir(&img.join("conf")).unwrap());
        let env = EnvironmentState::with_work_area(Rect::new(0, 0, 1920, 1040));
        MascotManager::with_seed(cfg, img, env, seed)
    }

    #[test]
    fn fall_physics_lands_cleanly_on_floor_with_umbrella_frames() {
        let mut mgr = load_manager(42);
        let id = mgr
            .spawn_mascot(Point::new(500, 200), "Fall", false)
            .unwrap();

        let mut saw_frame = false;
        for i in 0..300u64 {
            mgr.tick(i * 40);
            if mgr.mascot(id).unwrap().current_frame.is_some() {
                saw_frame = true;
            }
            if mgr.mascot(id).unwrap().anchor.y >= 1040 {
                break;
            }
        }
        assert!(saw_frame, "expected umbrella fall sprite to load");
        assert_eq!(mgr.mascot(id).unwrap().anchor.y, 1040);
    }

    #[test]
    fn play_game_spawns_tv_syncs_affordance_and_cleans_up() {
        let mut mgr = load_manager(7);
        let asuna_id = mgr
            .spawn_mascot(Point::new(500, 1040), "PlayGame", false)
            .unwrap();

        let mut tv_id = None;
        let mut saw_active = false;
        let mut saw_fadeout = false;
        let mut tv_removed = false;

        for i in 0..500u64 {
            let events = mgr.tick(i * 40);
            for ev in events {
                match ev {
                    EngineEvent::MascotSpawned {
                        mascot_id,
                        transient: true,
                        behavior,
                    } if behavior == "PlayGameTV" => {
                        tv_id = Some(mascot_id);
                    }
                    EngineEvent::MascotRemoved { mascot_id } if Some(mascot_id) == tv_id => {
                        tv_removed = true;
                    }
                    _ => {}
                }
            }
            if let Some(m) = mgr.mascot(asuna_id) {
                match m.affordance.as_deref() {
                    Some("PlayGameActive") => saw_active = true,
                    Some("PlayGameFadeOut") => saw_fadeout = true,
                    _ => {}
                }
            }
            if tv_removed {
                break;
            }
        }

        assert!(tv_id.is_some(), "PlayGame must spawn transient PlayGameTV");
        assert!(saw_active, "must emit PlayGameActive affordance");
        assert!(saw_fadeout, "must emit PlayGameFadeOut affordance");
        assert!(
            tv_removed,
            "PlayGameTV must self-destruct cleanly after fade-out"
        );
    }

    #[test]
    fn autonomous_ticks_stay_in_bounds_without_panicking() {
        let mut mgr = load_manager(99);
        let id = mgr
            .spawn_mascot(Point::new(800, 1040), "StandUp", false)
            .unwrap();

        for i in 0..300u64 {
            mgr.tick(i * 40);
            let m = mgr.mascot(id).unwrap();
            assert!(
                m.anchor.x >= 0 && m.anchor.x <= 1920,
                "x out of bounds: {}",
                m.anchor.x
            );
            assert!(
                m.anchor.y >= 0 && m.anchor.y <= 1040,
                "y out of bounds: {}",
                m.anchor.y
            );
        }
    }

    #[test]
    fn walks_right_and_left_smoothly_toward_target_x() {
        let mut mgr = load_manager(11);
        let id = mgr
            .spawn_mascot(Point::new(800, 1040), "WalkRightAlongFloorAndSit", false)
            .unwrap();
        let mut saw_right_facing = false;
        let mut max_x = 800;
        let mut steps_moved = 0;
        let mut prev_x = 800;

        for i in 0..500u64 {
            mgr.tick(i * 40);
            let m = mgr.mascot(id).unwrap();
            if m.look_right {
                saw_right_facing = true;
            }
            if m.anchor.x > prev_x {
                steps_moved += 1;
            }
            prev_x = m.anchor.x;
            max_x = max_x.max(m.anchor.x);
            if max_x >= 1500 {
                break;
            }
        }
        assert!(saw_right_facing, "must orient right when walking right");
        assert!(
            steps_moved > 20,
            "must walk smoothly over many ticks, got {steps_moved}"
        );
        assert!(max_x >= 1500, "expected to reach right side, max_x={max_x}");
    }

    #[test]
    fn grabs_and_climbs_left_and_right_walls_to_ceiling() {
        let mut mgr = load_manager(23);
        let id = mgr
            .spawn_mascot(Point::new(150, 1040), "GrabWorkAreaBottomLeftWall", false)
            .unwrap();

        let mut reached_left_wall = false;
        let mut climbed_up_wall = false;
        for i in 0..200u64 {
            mgr.tick(i * 40);
            let m = mgr.mascot(id).unwrap();
            if mgr.env().is_on_work_left(m.anchor) {
                reached_left_wall = true;
                if m.anchor.y <= 980 {
                    climbed_up_wall = true;
                    break;
                }
            }
        }
        assert!(reached_left_wall, "must walk to left wall");
        assert!(climbed_up_wall, "must climb up left wall");

        // Now climb all the way to the ceiling
        mgr.set_behavior(id, "ClimbAlongWall").unwrap();
        let mut reached_ceiling = false;
        for i in 0..600u64 {
            mgr.tick(10_000 + i * 40);
            let m = mgr.mascot(id).unwrap();
            if mgr.env().is_on_ceiling(m.anchor) {
                reached_ceiling = true;
                break;
            }
        }
        assert!(reached_ceiling, "must climb from wall onto ceiling");
    }

    #[test]
    fn thrown_into_wall_grabs_wall_instead_of_sliding_to_floor() {
        let mut mgr = load_manager(5);
        mgr.env_mut().cursor.pos = Point::new(1820, 400);
        mgr.env_mut().cursor.dx = 30;
        mgr.env_mut().cursor.dy = -5;
        let id = mgr
            .spawn_mascot(Point::new(1820, 400), "Thrown", false)
            .unwrap();

        let mut clung_to_wall = false;
        for i in 0..40u64 {
            mgr.tick(i * 40);
            let m = mgr.mascot(id).unwrap();
            if mgr.env().is_on_work_right(m.anchor) && m.anchor.y < 1000 && m.look_right {
                clung_to_wall = true;
                break;
            }
        }
        assert!(
            clung_to_wall,
            "thrown mascot must grab the right wall above floor"
        );
    }

    #[test]
    fn lost_ground_forces_fall_instead_of_midair_behavior() {
        let mut mgr = load_manager(31);
        let id = mgr
            .spawn_mascot(Point::new(500, 300), "Eat Pudding", false)
            .unwrap();

        mgr.tick(0);
        let m = mgr.mascot(id).unwrap();
        assert_eq!(
            m.current_behavior, "Fall",
            "mid-air floor-only behavior must immediately transition to Fall"
        );
    }

    #[test]
    fn behavior_policy_blocks_breeding_and_custom_disables() {
        let mut mgr = load_manager(41);
        let mut policy = BehaviorPolicy {
            breeding: false,
            ..BehaviorPolicy::default()
        };
        policy.disabled_behaviors.insert("Eat Pudding".into());
        assert!(!policy.is_behavior_allowed("Mysterious Shadow"));
        assert!(!policy.is_behavior_allowed("Eat Pudding"));
        assert!(policy.is_behavior_allowed("SitDown"));
        mgr.set_policy(policy);

        let id = mgr
            .spawn_mascot(Point::new(900, 1040), "Mysterious Shadow", false)
            .unwrap();
        for t in 0..160u64 {
            mgr.tick(t * 40);
        }
        assert_eq!(
            mgr.mascots().iter().filter(|m| !m.transient).count(),
            1,
            "breeding=false must prevent cloning"
        );
        assert!(mgr.mascot(id).is_some());
    }

    #[test]
    fn pause_reduce_dismiss_others_and_scaling_work() {
        let mut mgr = load_manager(52);
        let id1 = mgr
            .spawn_mascot(Point::new(400, 200), "Fall", false)
            .unwrap();
        let id2 = mgr
            .spawn_mascot(Point::new(800, 200), "Fall", false)
            .unwrap();

        mgr.set_paused(true);
        mgr.tick(0);
        assert_eq!(mgr.mascot(id1).unwrap().anchor.y, 200);
        mgr.set_paused(false);
        mgr.tick(40);
        assert!(mgr.mascot(id1).unwrap().anchor.y > 200);

        assert_eq!(mgr.snapshot_stats().primary_count, 2);
        assert_eq!(mgr.dismiss_others(id1), 1);
        assert!(mgr.mascot(id1).is_some() && mgr.mascot(id2).is_none());

        let changed = mgr
            .sprites_mut()
            .set_scaling(2.0, asuna_core::ScalingFilter::Nearest);
        assert!(changed);
        mgr.invalidate_cached_frames();
        let scaled_pair = mgr
            .sprites_mut()
            .get_pose_sprite("/shime1.png", Point::new(64, 128))
            .unwrap();
        assert_eq!(scaled_pair.left.width, 256);
        assert_eq!(scaled_pair.left.height, 256);
        assert_eq!(scaled_pair.left.anchor, Point::new(128, 256));
    }

    #[test]
    fn follow_cursor_mode_continuously_chases_moving_cursor() {
        let mut mgr = load_manager(77);
        let id = mgr
            .spawn_mascot(Point::new(300, 1040), "StandUp", false)
            .unwrap();
        mgr.env_mut().update_cursor(Point::new(900, 900));

        assert!(!mgr.is_following_cursor());
        assert!(mgr.toggle_follow_cursor());
        assert!(mgr.is_following_cursor());
        assert_eq!(mgr.mascot(id).unwrap().current_behavior, "ChaseMouse");

        for t in 0..160u64 {
            mgr.tick(t * 40);
        }
        let x1 = mgr.mascot(id).unwrap().anchor.x;
        assert!(
            (x1 - 900).abs() <= 100,
            "expected mascot to chase close to cursor x=900, got x={x1}"
        );

        // Moving the cursor far away should re-trigger ChaseMouse continuously
        mgr.env_mut().update_cursor(Point::new(250, 900));
        for t in 160..340u64 {
            mgr.tick(t * 40);
        }
        let x2 = mgr.mascot(id).unwrap().anchor.x;
        assert!(
            (x2 - 250).abs() <= 100,
            "expected mascot to keep following moved cursor x=250, got x={x2}"
        );

        assert!(!mgr.toggle_follow_cursor());
        assert!(!mgr.is_following_cursor());
    }

    #[test]
    fn trigger_behavior_for_test_prepares_surfaces_and_guards_internal_behaviors() {
        let mut mgr = load_manager(88);
        let mut policy = BehaviorPolicy {
            breeding: false,
            ..BehaviorPolicy::default()
        };
        mgr.set_policy(policy.clone());
        let id = mgr
            .spawn_mascot(Point::new(900, 1040), "StandUp", false)
            .unwrap();

        mgr.set_paused(true);
        let eff_destroy = mgr
            .trigger_behavior_for_test(id, "PlayGameDestroy")
            .unwrap();
        assert_eq!(eff_destroy, "PlayGame");
        assert!(!mgr.is_paused());

        let eff_drag = mgr.trigger_behavior_for_test(id, "Dragged").unwrap();
        assert_eq!(eff_drag, "Thrown");
        assert!(mgr.mascot(id).unwrap().anchor.y < 1040);

        let eff_wall = mgr.trigger_behavior_for_test(id, "ClimbAlongWall").unwrap();
        assert_eq!(eff_wall, "ClimbAlongWall");
        assert!(mgr.env().is_on_any_wall(mgr.mascot(id).unwrap().anchor));

        let eff_ceil = mgr
            .trigger_behavior_for_test(id, "ClimbAlongCeiling")
            .unwrap();
        assert_eq!(eff_ceil, "ClimbAlongCeiling");
        assert!(mgr.env().is_on_any_ceiling(mgr.mascot(id).unwrap().anchor));

        // Testing Mysterious Shadow should allow one breed spawn even with breeding=false
        policy.breeding = false;
        mgr.set_policy(policy);
        let eff_shadow = mgr
            .trigger_behavior_for_test(id, "Mysterious Shadow")
            .unwrap();
        assert_eq!(eff_shadow, "Mysterious Shadow");
        assert!(mgr.env().is_on_any_floor(mgr.mascot(id).unwrap().anchor));
        for t in 0..160u64 {
            mgr.tick(t * 40);
        }
        assert!(
            mgr.mascots().iter().filter(|m| !m.transient).count() >= 2,
            "manual test of Mysterious Shadow should spawn once even when breeding=false"
        );
    }

    #[test]
    fn fall_from_wall_and_ceiling_detach_cleanly_without_edge_trap() {
        let mut mgr = load_manager(101);
        let wall_id = mgr
            .spawn_mascot_internal(Point::new(1920, 500), "FallFromWall", false, true, true)
            .unwrap();

        for t in 0..120u64 {
            mgr.tick(t * 40);
            let m = mgr.mascot(wall_id).unwrap();
            if m.anchor.y >= 1040 {
                break;
            }
        }
        let m = mgr.mascot(wall_id).unwrap();
        assert_eq!(m.anchor, Point::new(1919, 1040));
        assert!(
            !mgr.env().is_on_work_right(m.anchor),
            "1px offset from right wall must detach cleanly with exact border check"
        );
        assert!(mgr.env().is_on_floor(m.anchor));

        let ceil_id = mgr
            .spawn_mascot_internal(Point::new(500, 0), "FallFromCeiling", false, false, true)
            .unwrap();
        for t in 0..5u64 {
            mgr.tick(10_000 + t * 40);
            if mgr.mascot(ceil_id).unwrap().anchor.y > 0 {
                break;
            }
        }
        let c = mgr.mascot(ceil_id).unwrap();
        assert!(c.anchor.y > 0);
        assert!(
            !mgr.env().is_on_ceiling(c.anchor),
            "1px offset from ceiling must detach cleanly with exact border check"
        );
    }

    #[test]
    fn once_condition_is_not_re_evaluated_every_tick() {
        let actions_xml = r##"
            <Mascot>
              <ActionList>
                <Action Name="OnceAct" Type="Stay" Duration="20" Condition="${mascot.anchor.x &lt; 600}">
                  <Animation><Pose Image="/shime1.png" ImageAnchor="64,128" Velocity="0,0" Duration="20" /></Animation>
                </Action>
                <Action Name="DynAct" Type="Stay" Duration="20" Condition="#{mascot.anchor.x &lt; 600}">
                  <Animation><Pose Image="/shime1.png" ImageAnchor="64,128" Velocity="0,0" Duration="20" /></Animation>
                </Action>
                <Action Name="FallbackAct" Type="Stay" Duration="20">
                  <Animation><Pose Image="/shime1.png" ImageAnchor="64,128" Velocity="0,0" Duration="20" /></Animation>
                </Action>
              </ActionList>
            </Mascot>"##;
        let behaviors_xml = r#"
            <Mascot>
              <BehaviorList>
                <Behavior Name="OnceBeh" Action="OnceAct" Frequency="0" />
                <Behavior Name="DynBeh" Action="DynAct" Frequency="0" />
                <Behavior Name="StandUp" Action="FallbackAct" Frequency="100" />
              </BehaviorList>
            </Mascot>"#;
        let cfg = Arc::new(MascotConfig::parse(actions_xml, behaviors_xml).unwrap());
        let env = EnvironmentState::with_work_area(Rect::new(0, 0, 1920, 1040));
        let mut mgr = MascotManager::with_seed(cfg, asuna_img_dir(), env, 7);

        let id1 = mgr
            .spawn_mascot(Point::new(500, 1040), "OnceBeh", false)
            .unwrap();
        let id2 = mgr
            .spawn_mascot(Point::new(500, 1040), "DynBeh", false)
            .unwrap();
        mgr.tick(0);
        assert_eq!(mgr.mascot(id1).unwrap().current_behavior, "OnceBeh");
        assert_eq!(mgr.mascot(id2).unwrap().current_behavior, "DynBeh");

        // Move both past x=600 so the condition becomes false mid-action
        for m in &mut mgr.mascots {
            m.anchor.x = 700;
        }
        mgr.tick(40);
        assert_eq!(
            mgr.mascot(id1).unwrap().current_behavior,
            "OnceBeh",
            "${{...}} condition must only be evaluated once at start"
        );
        assert_eq!(
            mgr.mascot(id2).unwrap().current_behavior,
            "StandUp",
            "#{{...}} condition must be re-evaluated every tick"
        );
    }

    #[test]
    fn bordered_action_tracks_moving_active_ie_window() {
        let mut mgr = load_manager(103);
        mgr.env_mut()
            .update_active_window(Some(Rect::new(400, 500, 600, 400)));
        let id = mgr
            .spawn_mascot(Point::new(600, 500), "StandUp", false)
            .unwrap();

        mgr.tick(0);
        assert_eq!(mgr.mascot(id).unwrap().anchor, Point::new(600, 500));
        assert_eq!(mgr.mascot(id).unwrap().current_behavior, "StandUp");

        mgr.env_mut()
            .update_active_window(Some(Rect::new(420, 510, 600, 400)));
        mgr.tick(40);
        let m = mgr.mascot(id).unwrap();
        assert_eq!(m.anchor, Point::new(620, 510));
        assert_eq!(m.current_behavior, "StandUp");
    }

    #[test]
    fn autonomous_floor_simulation_walks_across_screen_without_edge_trap() {
        let mut mgr = load_manager(2026);
        let policy = BehaviorPolicy {
            breeding: false,
            ..BehaviorPolicy::default()
        };
        mgr.set_policy(policy);
        let id = mgr
            .spawn_mascot(Point::new(960, 1040), "StandUp", false)
            .unwrap();

        let mut min_x = 960;
        let mut max_x = 960;
        let mut ticks_away_from_walls = 0usize;
        let mut saw_wall = false;
        let mut left_wall_after_touching = false;

        for t in 0..4000u64 {
            mgr.tick(t * 40);
            let m = mgr.mascot(id).unwrap();
            min_x = min_x.min(m.anchor.x);
            max_x = max_x.max(m.anchor.x);
            let on_wall =
                mgr.env().is_on_work_left(m.anchor) || mgr.env().is_on_work_right(m.anchor);
            if on_wall {
                saw_wall = true;
            } else {
                ticks_away_from_walls += 1;
                if saw_wall && m.anchor.x > 10 && m.anchor.x < 1910 {
                    left_wall_after_touching = true;
                }
            }
        }

        let span = max_x - min_x;
        assert!(
            span >= 400,
            "expected autonomous horizontal span >= 400px over 4000 ticks, got {span} (min={min_x}, max={max_x})"
        );
        assert!(
            ticks_away_from_walls > 500,
            "mascot spent too few ticks off the side walls: {ticks_away_from_walls}"
        );
        assert!(
            !saw_wall || left_wall_after_touching,
            "mascot touched a wall and never detached back toward the interior"
        );
    }
}
