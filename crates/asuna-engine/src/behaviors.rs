//! Custom Asuna behavior state machines mirroring the 8 Java `*Behavior.java` classes.

use std::collections::HashSet;

use asuna_core::{Point, Rect};
use rand::Rng;

use crate::sprites::ImagePair;

/// Target window metadata passed to [`WindowNudgeState`] without coupling to Win32 types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowNudgeTarget {
    pub target_rect: Rect,
    /// `+1` push right, `-1` push left.
    pub direction: i32,
    pub step_count: usize,
    pub step_px: i32,
}

/// Side-effect events emitted by custom behaviors for the host orchestrator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BehaviorEvent {
    StruggleSpeech,
    CageReleased,
    NudgeWindowStep(usize),
    NudgeCompleted,
    CursorInteractionDone,
}

/// Output of advancing a custom behavior by one simulation tick (~40ms).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomBehaviorStep {
    pub frame_index: Option<usize>,
    pub new_anchor: Option<Point>,
    pub new_look_right: Option<bool>,
    pub events: Vec<BehaviorEvent>,
    pub finished: bool,
    pub finish_behavior_hint: Option<String>,
}

// ---------- 1. CagedBehavior ----------

const CAGE_STRUGGLE_SPEECH_COOLDOWN_MS: u64 = 18_000;
const CAGE_SIT_TIMELINE: &[(usize, u32)] = &[(0, 22), (1, 5), (0, 18), (2, 14), (0, 18), (3, 14)];
const CAGE_STAND_TIMELINE: &[(usize, u32)] = &[(4, 5), (5, 7)];
const CAGE_STRUGGLE_TIMELINE: &[(usize, u32, i32)] = &[
    (6, 4, -2),
    (7, 4, 2),
    (6, 4, -2),
    (7, 4, 2),
    (8, 7, 0),
    (6, 4, -2),
    (7, 4, 2),
    (8, 7, 0),
];
const CAGE_EXHAUSTED_TIMELINE: &[(usize, u32)] = &[(4, 4), (9, 18)];
const CAGE_RELEASE_TIMELINE: &[(usize, u32)] = &[(10, 6), (11, 14)];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CagePhase {
    Sitting,
    StandingUp,
    Struggling,
    Exhausted,
    Releasing,
    Finished,
}

#[derive(Debug, Clone)]
pub struct CagedState {
    frames: Vec<ImagePair>,
    locked_anchor: Point,
    phase: CagePhase,
    step_idx: usize,
    step_tick: u32,
    sit_cycles_done: usize,
    sit_cycles_target: usize,
    fixed_sit_cycles: Option<usize>,
    released: bool,
    release_event_fired: bool,
    last_struggle_speech_ms: u64,
}

impl CagedState {
    pub fn new(
        frames: Vec<ImagePair>,
        locked_anchor: Point,
        fixed_sit_cycles: Option<usize>,
    ) -> Self {
        let target = fixed_sit_cycles.unwrap_or_else(|| rand::thread_rng().gen_range(1..=2));
        Self {
            frames,
            locked_anchor,
            phase: CagePhase::Sitting,
            step_idx: 0,
            step_tick: 0,
            sit_cycles_done: 0,
            sit_cycles_target: target,
            fixed_sit_cycles,
            released: false,
            release_event_fired: false,
            last_struggle_speech_ms: 0,
        }
    }

    pub fn phase(&self) -> CagePhase {
        self.phase
    }

    pub fn is_released(&self) -> bool {
        self.released
    }

    pub fn locked_anchor(&self) -> Point {
        self.locked_anchor
    }

    pub fn release(&mut self) {
        if matches!(self.phase, CagePhase::Releasing | CagePhase::Finished) {
            return;
        }
        self.released = true;
        self.phase = CagePhase::Releasing;
        self.step_idx = 0;
        self.step_tick = 0;
    }

    fn pick_sit_cycles(&self) -> usize {
        self.fixed_sit_cycles
            .unwrap_or_else(|| rand::thread_rng().gen_range(1..=2))
    }

    pub fn tick(&mut self, now_ms: u64) -> CustomBehaviorStep {
        let mut step = CustomBehaviorStep::default();
        if self.phase == CagePhase::Finished {
            step.finished = true;
            return step;
        }
        step.new_look_right = Some(false);

        match self.phase {
            CagePhase::Sitting => {
                let (frame, dur) = CAGE_SIT_TIMELINE[self.step_idx];
                step.new_anchor = Some(self.locked_anchor);
                step.frame_index = Some(frame);
                self.step_tick += 1;
                if self.step_tick >= dur {
                    self.step_tick = 0;
                    self.step_idx += 1;
                    if self.step_idx >= CAGE_SIT_TIMELINE.len() {
                        self.step_idx = 0;
                        self.sit_cycles_done += 1;
                        if self.sit_cycles_done >= self.sit_cycles_target {
                            self.sit_cycles_done = 0;
                            self.phase = CagePhase::StandingUp;
                        }
                    }
                }
            }
            CagePhase::StandingUp => {
                let (frame, dur) = CAGE_STAND_TIMELINE[self.step_idx];
                step.new_anchor = Some(self.locked_anchor);
                step.frame_index = Some(frame);
                self.step_tick += 1;
                if self.step_tick >= dur {
                    self.step_tick = 0;
                    self.step_idx += 1;
                    if self.step_idx >= CAGE_STAND_TIMELINE.len() {
                        self.step_idx = 0;
                        self.phase = CagePhase::Struggling;
                        if self.last_struggle_speech_ms == 0
                            || now_ms.saturating_sub(self.last_struggle_speech_ms)
                                >= CAGE_STRUGGLE_SPEECH_COOLDOWN_MS
                        {
                            self.last_struggle_speech_ms = now_ms.max(1);
                            step.events.push(BehaviorEvent::StruggleSpeech);
                        }
                    }
                }
            }
            CagePhase::Struggling => {
                let (frame, dur, rattle) = CAGE_STRUGGLE_TIMELINE[self.step_idx];
                step.new_anchor = Some(Point::new(
                    self.locked_anchor.x + rattle,
                    self.locked_anchor.y,
                ));
                step.frame_index = Some(frame);
                self.step_tick += 1;
                if self.step_tick >= dur {
                    self.step_tick = 0;
                    self.step_idx += 1;
                    if self.step_idx >= CAGE_STRUGGLE_TIMELINE.len() {
                        self.step_idx = 0;
                        self.phase = CagePhase::Exhausted;
                    }
                }
            }
            CagePhase::Exhausted => {
                let (frame, dur) = CAGE_EXHAUSTED_TIMELINE[self.step_idx];
                step.new_anchor = Some(self.locked_anchor);
                step.frame_index = Some(frame);
                self.step_tick += 1;
                if self.step_tick >= dur {
                    self.step_tick = 0;
                    self.step_idx += 1;
                    if self.step_idx >= CAGE_EXHAUSTED_TIMELINE.len() {
                        self.step_idx = 0;
                        self.sit_cycles_target = self.pick_sit_cycles();
                        self.phase = CagePhase::Sitting;
                    }
                }
            }
            CagePhase::Releasing => {
                let (frame, dur) = CAGE_RELEASE_TIMELINE[self.step_idx];
                step.new_anchor = Some(self.locked_anchor);
                step.frame_index = Some(frame);
                self.step_tick += 1;
                if self.step_tick >= dur {
                    self.step_tick = 0;
                    self.step_idx += 1;
                    if self.step_idx >= CAGE_RELEASE_TIMELINE.len() {
                        self.phase = CagePhase::Finished;
                        step.finished = true;
                        step.finish_behavior_hint = Some("StandUp".into());
                        if !self.release_event_fired {
                            self.release_event_fired = true;
                            step.events.push(BehaviorEvent::CageReleased);
                        }
                    }
                }
            }
            CagePhase::Finished => {}
        }
        step
    }
}

// ---------- 2. CursorInteractionBehavior ----------

const CURSOR_DIZZY_TICKS_PER_FRAME: u32 = 4;
const CURSOR_DIZZY_LOOPS: u32 = 3;
const CURSOR_APPROACH_SPEED_PX: i32 = 7;
const CURSOR_STAND_OFFSET_PX: i32 = 42;
const CURSOR_STARE_TICKS: u32 = 14;
const CURSOR_PUSH_PREP_TICKS: u32 = 4;
const CURSOR_PUSH_PEAK_TICKS: u32 = 5;
const CURSOR_PUSH_LUNGES: u32 = 2;
const CURSOR_PUSH_LUNGE_PX: i32 = 4;
const CURSOR_SATISFIED_TICKS: u32 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorMode {
    Dizzy,
    PushCursor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorPhase {
    DizzySpin,
    Approaching,
    Staring,
    Pushing,
    Satisfied,
    Finished,
}

#[derive(Debug, Clone)]
pub struct CursorInteractionState {
    frames: Vec<ImagePair>,
    mode: CursorMode,
    cursor_target: Option<Point>,
    phase: CursorPhase,
    phase_tick: u32,
    lunge_index: u32,
    lunge_peak: bool,
    initialized: bool,
    target_x: i32,
    facing_dir: i32,
}

impl CursorInteractionState {
    pub fn new(frames: Vec<ImagePair>, mode: CursorMode, cursor_target: Option<Point>) -> Self {
        let phase = match mode {
            CursorMode::Dizzy => CursorPhase::DizzySpin,
            CursorMode::PushCursor => CursorPhase::Approaching,
        };
        Self {
            frames,
            mode,
            cursor_target,
            phase,
            phase_tick: 0,
            lunge_index: 0,
            lunge_peak: false,
            initialized: false,
            target_x: 0,
            facing_dir: 1,
        }
    }

    pub fn phase(&self) -> CursorPhase {
        self.phase
    }

    pub fn mode(&self) -> CursorMode {
        self.mode
    }

    /// Resolves a fallback behavior name when `cursor_sheet.png` is missing.
    pub fn resolve_fallback_behavior_name(
        mode: CursorMode,
        available: &HashSet<String>,
    ) -> &'static str {
        if mode == CursorMode::Dizzy && (available.is_empty() || available.contains("SitDown")) {
            "SitDown"
        } else {
            "StandUp"
        }
    }

    pub fn tick(&mut self, anchor: Point, work_area: Rect) -> CustomBehaviorStep {
        let mut step = CustomBehaviorStep::default();
        if !self.initialized {
            self.initialized = true;
            if self.mode == CursorMode::PushCursor {
                if let Some(target) = self.cursor_target {
                    self.facing_dir = if target.x >= anchor.x { 1 } else { -1 };
                    let desired = if self.facing_dir > 0 {
                        target.x - CURSOR_STAND_OFFSET_PX
                    } else {
                        target.x + CURSOR_STAND_OFFSET_PX
                    };
                    self.target_x = clamp_work_x(desired, work_area);
                    step.new_look_right = Some(self.facing_dir > 0);
                }
            }
        }

        match self.phase {
            CursorPhase::DizzySpin => {
                let total = 4 * CURSOR_DIZZY_TICKS_PER_FRAME * CURSOR_DIZZY_LOOPS;
                if self.phase_tick >= total {
                    self.phase = CursorPhase::Finished;
                    step.finished = true;
                    step.finish_behavior_hint = Some("StandUp".into());
                    step.events.push(BehaviorEvent::CursorInteractionDone);
                    return step;
                }
                let idx = ((self.phase_tick / CURSOR_DIZZY_TICKS_PER_FRAME) % 4) as usize;
                step.frame_index = Some(idx);
                self.phase_tick += 1;
            }
            CursorPhase::Approaching => {
                if self.cursor_target.is_none() {
                    self.phase = CursorPhase::Staring;
                    self.phase_tick = 0;
                    step.frame_index = Some(4);
                    return step;
                }
                let dx = self.target_x - anchor.x;
                if dx.abs() <= CURSOR_APPROACH_SPEED_PX {
                    step.new_anchor = Some(Point::new(self.target_x, anchor.y));
                    step.new_look_right = Some(self.facing_dir > 0);
                    self.phase = CursorPhase::Staring;
                    self.phase_tick = 0;
                } else {
                    let delta = if dx > 0 {
                        CURSOR_APPROACH_SPEED_PX
                    } else {
                        -CURSOR_APPROACH_SPEED_PX
                    };
                    step.new_anchor = Some(Point::new(anchor.x + delta, anchor.y));
                    step.new_look_right = Some(delta > 0);
                }
                step.frame_index = Some(4);
            }
            CursorPhase::Staring => {
                step.new_look_right = Some(self.facing_dir > 0);
                step.frame_index = Some(4);
                self.phase_tick += 1;
                if self.phase_tick >= CURSOR_STARE_TICKS {
                    self.phase = CursorPhase::Pushing;
                    self.phase_tick = 0;
                    self.lunge_index = 0;
                    self.lunge_peak = false;
                }
            }
            CursorPhase::Pushing => {
                if !self.lunge_peak {
                    step.frame_index = Some(5);
                    self.phase_tick += 1;
                    if self.phase_tick >= CURSOR_PUSH_PREP_TICKS {
                        self.phase_tick = 0;
                        self.lunge_peak = true;
                        step.new_anchor = Some(Point::new(
                            clamp_work_x(
                                anchor.x + self.facing_dir * CURSOR_PUSH_LUNGE_PX,
                                work_area,
                            ),
                            anchor.y,
                        ));
                    }
                } else {
                    step.frame_index = Some(6);
                    self.phase_tick += 1;
                    if self.phase_tick >= CURSOR_PUSH_PEAK_TICKS {
                        self.phase_tick = 0;
                        self.lunge_peak = false;
                        step.new_anchor = Some(Point::new(
                            clamp_work_x(
                                anchor.x - self.facing_dir * CURSOR_PUSH_LUNGE_PX,
                                work_area,
                            ),
                            anchor.y,
                        ));
                        self.lunge_index += 1;
                        if self.lunge_index >= CURSOR_PUSH_LUNGES {
                            self.phase = CursorPhase::Satisfied;
                        }
                    }
                }
            }
            CursorPhase::Satisfied => {
                step.frame_index = Some(7);
                self.phase_tick += 1;
                if self.phase_tick >= CURSOR_SATISFIED_TICKS {
                    self.phase = CursorPhase::Finished;
                    step.finished = true;
                    step.finish_behavior_hint = Some("StandUp".into());
                    step.events.push(BehaviorEvent::CursorInteractionDone);
                }
            }
            CursorPhase::Finished => {
                step.finished = true;
            }
        }
        step
    }
}

fn clamp_work_x(x: i32, work_area: Rect) -> i32 {
    let min_x = work_area.x + 64;
    let max_x = min_x.max(work_area.right() - 64);
    x.clamp(min_x, max_x)
}

// ---------- 3. EatAnticipateBehavior ----------

const EAT_OPEN_TICKS_PER_FRAME: u32 = 3;
const EAT_HOLD_TICKS_PER_FRAME: u32 = 7;
const EAT_CLOSE_TICKS_PER_FRAME: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EatAnticipatePhase {
    Opening,
    Holding,
    Closing,
    Finished,
}

#[derive(Debug, Clone)]
pub struct EatAnticipateState {
    frames: Vec<ImagePair>,
    phase: EatAnticipatePhase,
    current_frame_idx: usize,
    phase_tick: u32,
    hold_toggle: u32,
}

impl EatAnticipateState {
    pub fn new(frames: Vec<ImagePair>) -> Self {
        Self {
            frames,
            phase: EatAnticipatePhase::Opening,
            current_frame_idx: 0,
            phase_tick: 0,
            hold_toggle: 0,
        }
    }

    pub fn phase(&self) -> EatAnticipatePhase {
        self.phase
    }

    pub fn keep_open(&mut self) {
        if self.phase == EatAnticipatePhase::Closing {
            self.phase = EatAnticipatePhase::Opening;
            self.phase_tick = 0;
        }
    }

    pub fn request_close(&mut self) {
        if matches!(
            self.phase,
            EatAnticipatePhase::Opening | EatAnticipatePhase::Holding
        ) {
            let max_open = self.frames.len().saturating_sub(1).min(3);
            self.current_frame_idx = self.current_frame_idx.min(max_open);
            self.phase = EatAnticipatePhase::Closing;
            self.phase_tick = 0;
        }
    }

    pub fn tick(&mut self) -> CustomBehaviorStep {
        let mut step = CustomBehaviorStep::default();
        if self.phase == EatAnticipatePhase::Finished || self.frames.is_empty() {
            self.phase = EatAnticipatePhase::Finished;
            step.finished = true;
            step.finish_behavior_hint = Some("StandUp".into());
            return step;
        }
        let n = self.frames.len();
        let hold_a = if n >= 2 { n - 2 } else { n - 1 };
        let hold_b = n - 1;

        match self.phase {
            EatAnticipatePhase::Opening => {
                step.frame_index = Some(self.current_frame_idx);
                self.phase_tick += 1;
                if self.phase_tick >= EAT_OPEN_TICKS_PER_FRAME {
                    self.phase_tick = 0;
                    if self.current_frame_idx < hold_a {
                        self.current_frame_idx += 1;
                    } else {
                        self.current_frame_idx = hold_a;
                        self.hold_toggle = 0;
                        self.phase = EatAnticipatePhase::Holding;
                    }
                }
            }
            EatAnticipatePhase::Holding => {
                self.current_frame_idx = if self.hold_toggle % 2 == 0 {
                    hold_a
                } else {
                    hold_b
                };
                step.frame_index = Some(self.current_frame_idx);
                self.phase_tick += 1;
                if self.phase_tick >= EAT_HOLD_TICKS_PER_FRAME {
                    self.phase_tick = 0;
                    self.hold_toggle += 1;
                }
            }
            EatAnticipatePhase::Closing => {
                step.frame_index = Some(self.current_frame_idx);
                self.phase_tick += 1;
                if self.phase_tick >= EAT_CLOSE_TICKS_PER_FRAME {
                    self.phase_tick = 0;
                    if self.current_frame_idx > 0 {
                        self.current_frame_idx -= 1;
                    } else {
                        self.phase = EatAnticipatePhase::Finished;
                        step.finished = true;
                        step.finish_behavior_hint = Some("StandUp".into());
                    }
                }
            }
            EatAnticipatePhase::Finished => {
                step.finished = true;
            }
        }
        step
    }
}

// ---------- 4. EatFileBehavior ----------

const EAT_CHOREO_FRAMES: &[usize] = &[0, 1, 2, 3, 4, 5, 6, 7, 4, 5, 6, 7, 8, 9, 10, 11];
const EAT_CHOREO_DURATIONS: &[u32] = &[4, 4, 5, 4, 4, 4, 4, 4, 4, 4, 4, 4, 5, 6, 8, 6];
const EAT_DEFAULT_TICKS_PER_FRAME: u32 = 6;
const EAT_DEFAULT_CYCLES: u32 = 3;

#[derive(Debug, Clone)]
pub struct EatFileState {
    frames: Vec<ImagePair>,
    use_choreography: bool,
    tick_count: u32,
    step_idx: usize,
    step_tick: u32,
    finished: bool,
}

impl EatFileState {
    pub fn new(frames: Vec<ImagePair>) -> Self {
        let use_choreography = frames.len() >= 12;
        Self {
            frames,
            use_choreography,
            tick_count: 0,
            step_idx: 0,
            step_tick: 0,
            finished: false,
        }
    }

    pub fn choreographed_total_ticks() -> u32 {
        EAT_CHOREO_DURATIONS.iter().sum()
    }

    pub fn resolve_fallback_behavior_name(available: &HashSet<String>) -> &'static str {
        if available.is_empty() || available.contains("Eat Pudding") {
            "Eat Pudding"
        } else if available.contains("Jump") {
            "Jump"
        } else {
            "StandUp"
        }
    }

    pub fn tick(&mut self) -> CustomBehaviorStep {
        let mut step = CustomBehaviorStep::default();
        if self.finished || self.frames.is_empty() {
            self.finished = true;
            step.finished = true;
            step.finish_behavior_hint = Some("StandUp".into());
            return step;
        }

        if self.use_choreography {
            if self.step_idx >= EAT_CHOREO_FRAMES.len() {
                self.finished = true;
                step.finished = true;
                step.finish_behavior_hint = Some("StandUp".into());
                return step;
            }
            step.frame_index = Some(EAT_CHOREO_FRAMES[self.step_idx]);
            self.step_tick += 1;
            if self.step_tick >= EAT_CHOREO_DURATIONS[self.step_idx] {
                self.step_tick = 0;
                self.step_idx += 1;
                if self.step_idx >= EAT_CHOREO_FRAMES.len() {
                    self.finished = true;
                    step.finished = true;
                    step.finish_behavior_hint = Some("StandUp".into());
                }
            }
            return step;
        }

        let total = (self.frames.len() as u32) * EAT_DEFAULT_TICKS_PER_FRAME * EAT_DEFAULT_CYCLES;
        if self.tick_count >= total {
            self.finished = true;
            step.finished = true;
            step.finish_behavior_hint = Some("StandUp".into());
            return step;
        }
        step.frame_index =
            Some(((self.tick_count / EAT_DEFAULT_TICKS_PER_FRAME) as usize) % self.frames.len());
        self.tick_count += 1;
        step
    }
}

// ---------- 5. HoldStickyNoteBehavior ----------

const STICKY_IDLE_FRAME_TICKS: u32 = 14;
const STICKY_WIGGLE_EVERY_CYCLES: u32 = 6;
const STICKY_CELEBRATE_TICKS: u32 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StickyNotePhase {
    Holding,
    Celebrating,
    Finished,
}

#[derive(Debug, Clone)]
pub struct HoldStickyNoteState {
    frames: Vec<ImagePair>,
    phase: StickyNotePhase,
    tick: u32,
    hold_cycle: u32,
}

impl HoldStickyNoteState {
    pub fn new(frames: Vec<ImagePair>) -> Self {
        Self {
            frames,
            phase: StickyNotePhase::Holding,
            tick: 0,
            hold_cycle: 0,
        }
    }

    pub fn phase(&self) -> StickyNotePhase {
        self.phase
    }

    pub fn dismiss_and_celebrate(&mut self) {
        if self.phase == StickyNotePhase::Holding {
            self.phase = StickyNotePhase::Celebrating;
            self.tick = 0;
        }
    }

    pub fn tick(&mut self) -> CustomBehaviorStep {
        let mut step = CustomBehaviorStep::default();
        match self.phase {
            StickyNotePhase::Holding => {
                let frame_idx =
                    if self.hold_cycle > 0 && self.hold_cycle % STICKY_WIGGLE_EVERY_CYCLES == 0 {
                        2
                    } else if self.hold_cycle % 2 == 0 {
                        0
                    } else {
                        1
                    };
                step.frame_index = Some(frame_idx);
                self.tick += 1;
                if self.tick >= STICKY_IDLE_FRAME_TICKS {
                    self.tick = 0;
                    self.hold_cycle += 1;
                }
            }
            StickyNotePhase::Celebrating => {
                step.frame_index = Some(3);
                self.tick += 1;
                if self.tick >= STICKY_CELEBRATE_TICKS {
                    self.phase = StickyNotePhase::Finished;
                    step.finished = true;
                    step.finish_behavior_hint = Some("StandUp".into());
                }
            }
            StickyNotePhase::Finished => {
                step.finished = true;
            }
        }
        step
    }
}

// ---------- 6. MoodSpriteBehavior ----------

const MOOD_TICKS_PER_FRAME: u32 = 10;
const MOOD_CYCLES: u32 = 2;

#[derive(Debug, Clone)]
pub struct MoodSpriteState {
    frames: Vec<ImagePair>,
    finish_behavior: String,
    tick_count: u32,
    finished: bool,
}

impl MoodSpriteState {
    pub fn new(frames: Vec<ImagePair>, finish_behavior: String) -> Self {
        Self {
            frames,
            finish_behavior: if finish_behavior.is_empty() {
                "StandUp".into()
            } else {
                finish_behavior
            },
            tick_count: 0,
            finished: false,
        }
    }

    pub fn resolve_fallback_behavior_name(
        mood_animation: &str,
        available: &HashSet<String>,
    ) -> &'static str {
        match mood_animation.trim().to_ascii_uppercase().as_str() {
            "MOOD_YAWN" => {
                if available.is_empty() || available.contains("Sleep") {
                    "Sleep"
                } else if available.contains("SitDown") {
                    "SitDown"
                } else {
                    "Sleep"
                }
            }
            "MOOD_STRETCH" => {
                if available.contains("Jump") {
                    "Jump"
                } else {
                    "StandUp"
                }
            }
            _ => "StandUp",
        }
    }

    pub fn tick(&mut self) -> CustomBehaviorStep {
        let mut step = CustomBehaviorStep::default();
        if self.finished || self.frames.is_empty() {
            self.finished = true;
            step.finished = true;
            step.finish_behavior_hint = Some(self.finish_behavior.clone());
            return step;
        }
        let total = (self.frames.len() as u32) * MOOD_TICKS_PER_FRAME * MOOD_CYCLES;
        if self.tick_count >= total {
            self.finished = true;
            step.finished = true;
            step.finish_behavior_hint = Some(self.finish_behavior.clone());
            return step;
        }
        step.frame_index =
            Some(((self.tick_count / MOOD_TICKS_PER_FRAME) as usize) % self.frames.len());
        self.tick_count += 1;
        step
    }
}

// ---------- 7. WeatherSpriteBehavior ----------

const WEATHER_DISPLAY_TICKS: u32 = 60;

#[derive(Debug, Clone)]
pub struct WeatherSpriteState {
    frames: Vec<ImagePair>,
    ticks: u32,
    finished: bool,
}

impl WeatherSpriteState {
    pub fn new(frame: Option<ImagePair>) -> Self {
        Self {
            frames: frame.into_iter().collect(),
            ticks: 0,
            finished: false,
        }
    }

    pub fn tick(&mut self) -> CustomBehaviorStep {
        let mut step = CustomBehaviorStep::default();
        if self.finished || self.frames.is_empty() || self.ticks >= WEATHER_DISPLAY_TICKS {
            self.finished = true;
            step.finished = true;
            step.finish_behavior_hint = Some("StandUp".into());
            return step;
        }
        step.frame_index = Some(0);
        self.ticks += 1;
        step
    }
}

// ---------- 8. WindowNudgeBehavior ----------

const NUDGE_APPROACH_SPEED_PX: i32 = 8;
const NUDGE_BRACE_TICKS: u32 = 6;
const NUDGE_PUSH_PREP_TICKS: u32 = 4;
const NUDGE_PUSH_PEAK_TICKS: u32 = 5;
const NUDGE_SATISFIED_TICKS: u32 = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowNudgePhase {
    Approaching,
    Bracing,
    Pushing,
    Satisfied,
    Finished,
}

#[derive(Debug, Clone)]
pub struct WindowNudgeState {
    frames: Vec<ImagePair>,
    target: WindowNudgeTarget,
    phase: WindowNudgePhase,
    phase_tick: u32,
    push_index: usize,
    push_sub_peak: bool,
    target_edge_x: i32,
    initialized: bool,
}

impl WindowNudgeState {
    pub fn new(frames: Vec<ImagePair>, target: WindowNudgeTarget) -> Self {
        let target_edge_x = if target.direction > 0 {
            target.target_rect.x - 24
        } else {
            target.target_rect.right() + 24
        };
        Self {
            frames,
            target,
            phase: WindowNudgePhase::Approaching,
            phase_tick: 0,
            push_index: 0,
            push_sub_peak: false,
            target_edge_x,
            initialized: false,
        }
    }

    pub fn phase(&self) -> WindowNudgePhase {
        self.phase
    }

    pub fn tick(&mut self, anchor: Point) -> CustomBehaviorStep {
        let mut step = CustomBehaviorStep::default();
        if !self.initialized {
            self.initialized = true;
            step.new_look_right = Some(self.target.direction > 0);
        }

        match self.phase {
            WindowNudgePhase::Approaching => {
                let dx = self.target_edge_x - anchor.x;
                if dx.abs() <= NUDGE_APPROACH_SPEED_PX {
                    step.new_anchor = Some(Point::new(self.target_edge_x, anchor.y));
                    step.new_look_right = Some(self.target.direction > 0);
                    self.phase = WindowNudgePhase::Bracing;
                    self.phase_tick = 0;
                } else {
                    let delta = if dx > 0 {
                        NUDGE_APPROACH_SPEED_PX
                    } else {
                        -NUDGE_APPROACH_SPEED_PX
                    };
                    step.new_anchor = Some(Point::new(anchor.x + delta, anchor.y));
                    step.new_look_right = Some(delta > 0);
                }
                step.frame_index = Some(0);
            }
            WindowNudgePhase::Bracing => {
                step.frame_index = Some(0);
                self.phase_tick += 1;
                if self.phase_tick >= NUDGE_BRACE_TICKS {
                    self.phase = WindowNudgePhase::Pushing;
                    self.phase_tick = 0;
                    self.push_index = 0;
                    self.push_sub_peak = false;
                }
            }
            WindowNudgePhase::Pushing => {
                if !self.push_sub_peak {
                    step.frame_index = Some(1);
                    self.phase_tick += 1;
                    if self.phase_tick >= NUDGE_PUSH_PREP_TICKS {
                        self.phase_tick = 0;
                        self.push_sub_peak = true;
                        step.events
                            .push(BehaviorEvent::NudgeWindowStep(self.push_index));
                        step.new_anchor = Some(Point::new(
                            anchor.x + self.target.direction * self.target.step_px,
                            anchor.y,
                        ));
                    }
                } else {
                    step.frame_index = Some(2);
                    self.phase_tick += 1;
                    if self.phase_tick >= NUDGE_PUSH_PEAK_TICKS {
                        self.phase_tick = 0;
                        self.push_sub_peak = false;
                        self.push_index += 1;
                        if self.push_index >= self.target.step_count {
                            self.phase = WindowNudgePhase::Satisfied;
                            step.events.push(BehaviorEvent::NudgeCompleted);
                        }
                    }
                }
            }
            WindowNudgePhase::Satisfied => {
                step.frame_index = Some(3);
                self.phase_tick += 1;
                if self.phase_tick >= NUDGE_SATISFIED_TICKS {
                    self.phase = WindowNudgePhase::Finished;
                    step.finished = true;
                    step.finish_behavior_hint = Some("StandUp".into());
                }
            }
            WindowNudgePhase::Finished => {
                step.finished = true;
            }
        }
        step
    }
}

// ---------- Unified Enum ----------

/// Any of the 8 custom sheet/sequence-backed Asuna behaviors.
#[derive(Debug, Clone)]
pub enum CustomBehavior {
    Caged(CagedState),
    CursorInteraction(CursorInteractionState),
    EatAnticipate(EatAnticipateState),
    EatFile(EatFileState),
    HoldStickyNote(HoldStickyNoteState),
    MoodSprite(MoodSpriteState),
    WeatherSprite(WeatherSpriteState),
    WindowNudge(WindowNudgeState),
}

impl CustomBehavior {
    pub fn tick(
        &mut self,
        anchor: Point,
        _look_right: bool,
        work_area: Rect,
        now_ms: u64,
    ) -> CustomBehaviorStep {
        match self {
            Self::Caged(s) => s.tick(now_ms),
            Self::CursorInteraction(s) => s.tick(anchor, work_area),
            Self::EatAnticipate(s) => s.tick(),
            Self::EatFile(s) => s.tick(),
            Self::HoldStickyNote(s) => s.tick(),
            Self::MoodSprite(s) => s.tick(),
            Self::WeatherSprite(s) => s.tick(),
            Self::WindowNudge(s) => s.tick(anchor),
        }
    }

    pub fn frames(&self) -> &[ImagePair] {
        match self {
            Self::Caged(s) => &s.frames,
            Self::CursorInteraction(s) => &s.frames,
            Self::EatAnticipate(s) => &s.frames,
            Self::EatFile(s) => &s.frames,
            Self::HoldStickyNote(s) => &s.frames,
            Self::MoodSprite(s) => &s.frames,
            Self::WeatherSprite(s) => &s.frames,
            Self::WindowNudge(s) => &s.frames,
        }
    }

    pub fn is_finished(&self) -> bool {
        match self {
            Self::Caged(s) => s.phase() == CagePhase::Finished,
            Self::CursorInteraction(s) => s.phase() == CursorPhase::Finished,
            Self::EatAnticipate(s) => s.phase() == EatAnticipatePhase::Finished,
            Self::EatFile(s) => s.finished,
            Self::HoldStickyNote(s) => s.phase() == StickyNotePhase::Finished,
            Self::MoodSprite(s) => s.finished,
            Self::WeatherSprite(s) => s.finished,
            Self::WindowNudge(s) => s.phase() == WindowNudgePhase::Finished,
        }
    }

    /// Returns `true` when autonomous behaviors must not preempt this state.
    pub fn is_uninterruptable(&self) -> bool {
        matches!(self, Self::Caged(_) | Self::HoldStickyNote(_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caged_behavior_loops_struggles_and_releases_once() {
        let mut caged = CagedState::new(Vec::new(), Point::new(500, 1000), Some(1));
        let mut phases = HashSet::new();
        let mut saw_exhausted = false;
        let mut returned_to_sit = false;
        let mut struggle_events = 0;
        let mut release_events = 0;

        let mut seen_exhausted_frames = Vec::new();
        for i in 0..500u64 {
            let phase_before = caged.phase();
            phases.insert(phase_before);
            if phase_before == CagePhase::Exhausted {
                saw_exhausted = true;
            }
            if saw_exhausted && phase_before == CagePhase::Sitting {
                returned_to_sit = true;
            }
            let step = caged.tick(i * 40);
            assert_eq!(step.new_look_right, Some(false));
            if phase_before == CagePhase::Exhausted {
                if let Some(fidx) = step.frame_index {
                    if seen_exhausted_frames.last().copied() != Some(fidx) {
                        seen_exhausted_frames.push(fidx);
                    }
                }
            }
            assert!(!step.finished, "cage must never finish on its own");
            for ev in step.events {
                match ev {
                    BehaviorEvent::StruggleSpeech => struggle_events += 1,
                    BehaviorEvent::CageReleased => release_events += 1,
                    _ => {}
                }
            }
        }
        assert!(
            seen_exhausted_frames.starts_with(&[4, 9]),
            "Exhausted phase must transition 4 -> 9, got {seen_exhausted_frames:?}"
        );

        assert!(phases.contains(&CagePhase::Sitting));
        assert!(phases.contains(&CagePhase::StandingUp));
        assert!(phases.contains(&CagePhase::Struggling));
        assert!(phases.contains(&CagePhase::Exhausted));
        assert!(returned_to_sit);
        assert!(struggle_events >= 1);
        assert_eq!(release_events, 0);

        caged.release();
        assert_eq!(caged.phase(), CagePhase::Releasing);
        let mut finished = false;
        for i in 0..30u64 {
            let step = caged.tick(20_000 + i * 40);
            if step.events.contains(&BehaviorEvent::CageReleased) {
                release_events += 1;
            }
            if step.finished {
                finished = true;
                break;
            }
        }
        assert!(finished);
        assert_eq!(release_events, 1);
    }

    #[test]
    fn cursor_eat_sticky_mood_weather_and_nudge_state_machines_complete() {
        let work = Rect::new(0, 0, 1920, 1040);

        let mut dizzy = CursorInteractionState::new(Vec::new(), CursorMode::Dizzy, None);
        let mut done = false;
        for _ in 0..80 {
            let s = dizzy.tick(Point::new(500, 1040), work);
            if s.finished {
                assert!(s.events.contains(&BehaviorEvent::CursorInteractionDone));
                done = true;
                break;
            }
        }
        assert!(done);

        let mut push = CursorInteractionState::new(
            Vec::new(),
            CursorMode::PushCursor,
            Some(Point::new(564, 1040)),
        );
        let mut push_anchor = Point::new(500, 1040);
        done = false;
        for _ in 0..80 {
            let s = push.tick(push_anchor, work);
            if let Some(a) = s.new_anchor {
                push_anchor = a;
            }
            if s.finished {
                done = true;
                break;
            }
        }
        assert!(done);

        // Eat file choreography: 12 dummy frames -> exact 78 ticks
        let pair =
            crate::sprites::create_image_pair(&image::RgbaImage::new(2, 2), Point::new(1, 2));
        let mut eat = EatFileState::new(vec![pair.clone(); 12]);
        let mut ticks = 0;
        while ticks < 120 {
            ticks += 1;
            if eat.tick().finished {
                break;
            }
        }
        assert_eq!(ticks, EatFileState::choreographed_total_ticks());

        // Eat anticipate open -> hold -> close -> reopen -> close -> finish
        let mut ant = EatAnticipateState::new(vec![pair.clone(); 4]);
        for _ in 0..12 {
            ant.tick();
        }
        assert_eq!(ant.phase(), EatAnticipatePhase::Holding);
        ant.request_close();
        assert_eq!(ant.phase(), EatAnticipatePhase::Closing);
        ant.keep_open();
        assert_eq!(ant.phase(), EatAnticipatePhase::Opening);
        ant.request_close();
        done = false;
        for _ in 0..20 {
            if ant.tick().finished {
                done = true;
                break;
            }
        }
        assert!(done);

        // Sticky note holds until dismissed
        let mut sticky = HoldStickyNoteState::new(Vec::new());
        for _ in 0..20 {
            assert!(!sticky.tick().finished);
        }
        sticky.dismiss_and_celebrate();
        done = false;
        for _ in 0..30 {
            if sticky.tick().finished {
                done = true;
                break;
            }
        }
        assert!(done);

        // Window nudge emits exactly steps 0, 1, 2 + NudgeCompleted
        let mut nudge = WindowNudgeState::new(
            Vec::new(),
            WindowNudgeTarget {
                target_rect: Rect::new(400, 200, 700, 500),
                direction: 1,
                step_count: 3,
                step_px: 8,
            },
        );
        let mut anchor = Point::new(370, 1040);
        let mut steps = Vec::new();
        let mut completed = false;
        done = false;
        for _ in 0..80 {
            let s = nudge.tick(anchor);
            if let Some(a) = s.new_anchor {
                anchor = a;
            }
            for ev in s.events {
                match ev {
                    BehaviorEvent::NudgeWindowStep(i) => steps.push(i),
                    BehaviorEvent::NudgeCompleted => completed = true,
                    _ => {}
                }
            }
            if s.finished {
                done = true;
                break;
            }
        }
        assert_eq!(steps, vec![0, 1, 2]);
        assert!(completed);
        assert!(done);
    }
}
