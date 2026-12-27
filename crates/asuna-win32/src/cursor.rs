//! Mouse pointer provider and cursor interaction state machine.
//!
//! Mirrors `PointerProvider.java` and `CursorInteractionController.java`:
//! - Rapid passes over the mascot bounding box (4+ in 2s) -> `Dizzy`
//! - Cursor stationary nearby (35..=165px) for 4.5s while idle -> `PushCursor`

use std::collections::VecDeque;

use asuna_core::{AiConfig, Point, Rect};

use crate::window::WindowInfo;

pub const POLL_INTERVAL_MS: u64 = 100;
pub const DIZZY_WINDOW_MS: u64 = 2000;
pub const DIZZY_PASS_THRESHOLD: usize = 4;
pub const DIZZY_MIN_PASS_GAP_MS: u64 = 80;
pub const DIZZY_MIN_SPEED_PX_PER_SEC: f64 = 180.0;
pub const NEAR_MIN_RADIUS_PX: f64 = 35.0;
pub const NEAR_MAX_RADIUS_PX: f64 = 165.0;
pub const STILL_TOLERANCE_PX: f64 = 8.0;
pub const DWELL_THRESHOLD_MS: u64 = 4500;
pub const FULLSCREEN_CHECK_CACHE_MS: u64 = 2000;

/// Decoupled global cursor position provider for deterministic tests.
pub trait PointerProvider: Send + Sync {
    /// Returns the current screen coordinates of the mouse cursor, if available.
    fn get_pointer_location(&self) -> Option<Point>;
}

/// Native Windows cursor provider backed by `GetCursorPos`.
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsPointerProvider;

impl WindowsPointerProvider {
    /// Creates a new Windows pointer provider.
    pub const fn new() -> Self {
        Self
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
impl PointerProvider for WindowsPointerProvider {
    fn get_pointer_location(&self) -> Option<Point> {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
            Some(Point::new(pt.x, pt.y))
        } else {
            None
        }
    }
}

#[cfg(not(windows))]
impl PointerProvider for WindowsPointerProvider {
    fn get_pointer_location(&self) -> Option<Point> {
        None
    }
}

/// Current interaction state of the cursor controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorState {
    Idle,
    Dizzy,
    PushCursor,
}

/// Trigger emitted when a cursor interaction threshold is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorEvent {
    DizzyTriggered(Point),
    PushCursorTriggered(Point),
}

/// Returns `true` when `win` covers the full monitor (excluding Shimeji/desktop shell).
pub fn is_fullscreen_window(
    win: &WindowInfo,
    monitor_full: Option<Rect>,
    current_pid: u32,
) -> bool {
    let Some(full) = monitor_full else {
        return false;
    };
    if !win.visible || win.minimized || full.is_empty() {
        return false;
    }
    if current_pid > 0 && win.owner_pid == current_pid {
        return false;
    }
    let cls = win.class_name.to_lowercase();
    if matches!(cls.as_str(), "progman" | "workerw" | "shell_traywnd") {
        return false;
    }
    win.rect.width >= full.width - 4 && win.rect.height >= full.height - 4
}

/// Stateful detector for dizzy-passes and stationary-cursor nudging.
pub struct CursorInteractionController<P: PointerProvider = WindowsPointerProvider> {
    pointer_provider: P,
    cooldown_ms: u64,
    enabled: bool,
    discreet_mode: bool,
    state: CursorState,

    prev_cursor: Option<Point>,
    prev_timestamp_ms: u64,
    prev_dx: i32,
    last_pass_timestamp_ms: u64,
    pass_timestamps: VecDeque<u64>,
    dwell_anchor: Option<Point>,
    dwell_start_ms: u64,
    last_interaction_ms: u64,
}

impl<P: PointerProvider> CursorInteractionController<P> {
    /// Creates a new cursor interaction controller with explicit settings.
    pub fn new(pointer_provider: P, cooldown_ms: u64, enabled: bool) -> Self {
        Self {
            pointer_provider,
            cooldown_ms,
            enabled,
            discreet_mode: false,
            state: CursorState::Idle,
            prev_cursor: None,
            prev_timestamp_ms: 0,
            prev_dx: 0,
            last_pass_timestamp_ms: 0,
            pass_timestamps: VecDeque::new(),
            dwell_anchor: None,
            dwell_start_ms: 0,
            last_interaction_ms: 0,
        }
    }

    /// Creates a controller configured from [`AiConfig`].
    pub fn from_config(config: &AiConfig, pointer_provider: P) -> Self {
        let cooldown_ms = (config.cursor_cooldown_seconds.max(0) as u64) * 1000;
        Self::new(
            pointer_provider,
            cooldown_ms,
            config.cursor_interaction_enabled,
        )
    }

    /// Returns the current interaction state.
    pub fn state(&self) -> CursorState {
        self.state
    }

    /// Resets the active animation state back to [`CursorState::Idle`].
    pub fn reset_state_to_idle(&mut self) {
        self.state = CursorState::Idle;
    }

    /// Enables or disables discreet mode (suppresses triggers and clears history).
    pub fn set_discreet_mode(&mut self, discreet_mode: bool) {
        self.discreet_mode = discreet_mode;
        if discreet_mode {
            self.reset_tracking();
        }
    }

    /// Returns whether discreet mode is enabled.
    pub fn is_discreet_mode(&self) -> bool {
        self.discreet_mode
    }

    /// Evaluates one cursor sample at `now_ms`.
    pub fn tick(
        &mut self,
        now_ms: u64,
        bounds: Rect,
        mascot_idle: bool,
        suppressed: bool,
    ) -> Option<CursorEvent> {
        if !self.enabled || self.discreet_mode || suppressed {
            self.reset_tracking();
            self.state = CursorState::Idle;
            return None;
        }
        let curr = self.pointer_provider.get_pointer_location()?;
        if bounds.is_empty() {
            return None;
        }

        if self.state != CursorState::Idle {
            self.prev_cursor = Some(curr);
            self.prev_timestamp_ms = now_ms;
            return None;
        }

        let curr_inside = bounds.contains(curr);

        // 1. Dizzy detection: rapid crossings or inside horizontal reversals
        if let Some(prev) = self.prev_cursor {
            if self.prev_timestamp_ms > 0 && now_ms >= self.prev_timestamp_ms {
                let dt_ms = (now_ms - self.prev_timestamp_ms).max(1);
                let dx = curr.x - prev.x;
                let dist_moved = curr.distance_to(prev);
                let speed_px_per_sec = (dist_moved * 1000.0) / (dt_ms as f64);
                let prev_inside = bounds.contains(prev);
                let segment_crossed = bounds.intersects_segment(prev, curr);

                let entry_or_cross = !prev_inside
                    && (curr_inside || segment_crossed)
                    && speed_px_per_sec >= DIZZY_MIN_SPEED_PX_PER_SEC;
                let inside_reversal = prev_inside
                    && curr_inside
                    && self.prev_dx != 0
                    && ((self.prev_dx as i64) * (dx as i64) < 0)
                    && dx.abs() >= 18
                    && speed_px_per_sec >= DIZZY_MIN_SPEED_PX_PER_SEC;

                if (entry_or_cross || inside_reversal)
                    && (self.last_pass_timestamp_ms == 0
                        || now_ms.saturating_sub(self.last_pass_timestamp_ms)
                            >= DIZZY_MIN_PASS_GAP_MS)
                {
                    self.pass_timestamps.push_back(now_ms);
                    self.last_pass_timestamp_ms = now_ms;
                }
                if dx.abs() >= 4 {
                    self.prev_dx = dx;
                }
            }
        }

        self.prune_old_passes(now_ms);
        self.prev_cursor = Some(curr);
        self.prev_timestamp_ms = now_ms;

        let cooldown_ready = self.last_interaction_ms == 0
            || now_ms.saturating_sub(self.last_interaction_ms) >= self.cooldown_ms;

        if mascot_idle && cooldown_ready && self.pass_timestamps.len() >= DIZZY_PASS_THRESHOLD {
            self.pass_timestamps.clear();
            self.dwell_anchor = None;
            self.dwell_start_ms = 0;
            self.last_interaction_ms = now_ms;
            self.state = CursorState::Dizzy;
            return Some(CursorEvent::DizzyTriggered(curr));
        }

        // 2. Curious / Push detection: stationary cursor near idle mascot
        if !mascot_idle {
            self.dwell_anchor = None;
            self.dwell_start_ms = 0;
            return None;
        }

        let (cx, cy) = bounds.center();
        let dist_to_center = ((curr.x as f64) - cx).hypot((curr.y as f64) - cy);
        if (NEAR_MIN_RADIUS_PX..=NEAR_MAX_RADIUS_PX).contains(&dist_to_center) {
            let moved_far = self
                .dwell_anchor
                .map_or(true, |anchor| curr.distance_to(anchor) > STILL_TOLERANCE_PX);
            if moved_far {
                self.dwell_anchor = Some(curr);
                self.dwell_start_ms = now_ms;
            } else if now_ms.saturating_sub(self.dwell_start_ms) >= DWELL_THRESHOLD_MS
                && cooldown_ready
            {
                self.dwell_anchor = None;
                self.dwell_start_ms = 0;
                self.pass_timestamps.clear();
                self.last_interaction_ms = now_ms;
                self.state = CursorState::PushCursor;
                return Some(CursorEvent::PushCursorTriggered(curr));
            }
        } else {
            self.dwell_anchor = None;
            self.dwell_start_ms = 0;
        }

        None
    }

    fn prune_old_passes(&mut self, now_ms: u64) {
        let cutoff = now_ms.saturating_sub(DIZZY_WINDOW_MS);
        while let Some(&front) = self.pass_timestamps.front() {
            if front < cutoff {
                self.pass_timestamps.pop_front();
            } else {
                break;
            }
        }
    }

    fn reset_tracking(&mut self) {
        self.prev_cursor = None;
        self.prev_timestamp_ms = 0;
        self.prev_dx = 0;
        self.last_pass_timestamp_ms = 0;
        self.pass_timestamps.clear();
        self.dwell_anchor = None;
        self.dwell_start_ms = 0;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::window::WindowHandle;

    struct MockPointer(Arc<Mutex<Point>>);

    impl PointerProvider for MockPointer {
        fn get_pointer_location(&self) -> Option<Point> {
            Some(*self.0.lock().unwrap())
        }
    }

    #[test]
    fn dizzy_triggers_on_rapid_passes_and_respects_cooldown() {
        let bounds = Rect::new(400, 400, 128, 128);
        let ptr = Arc::new(Mutex::new(Point::new(320, 464)));
        let mut ctrl =
            CursorInteractionController::new(MockPointer(Arc::clone(&ptr)), 15_000, true);

        let xs = [320, 464, 600, 464, 320, 464, 600, 464, 320, 464, 600];
        let mut t = 1_000u64;
        let mut dizzy_count = 0;
        let mut push_count = 0;
        for &x in &xs {
            *ptr.lock().unwrap() = Point::new(x, 464);
            match ctrl.tick(t, bounds, true, false) {
                Some(CursorEvent::DizzyTriggered(_)) => dizzy_count += 1,
                Some(CursorEvent::PushCursorTriggered(_)) => push_count += 1,
                None => {}
            }
            t += 120;
        }
        assert_eq!(ctrl.state(), CursorState::Dizzy);
        assert_eq!(dizzy_count, 1);
        assert_eq!(push_count, 0);

        ctrl.reset_state_to_idle();
        for &x in &xs {
            *ptr.lock().unwrap() = Point::new(x, 464);
            if matches!(
                ctrl.tick(t, bounds, true, false),
                Some(CursorEvent::DizzyTriggered(_))
            ) {
                dizzy_count += 1;
            }
            t += 120;
        }
        assert_eq!(dizzy_count, 1);
    }

    #[test]
    fn stationary_cursor_triggers_push_and_honors_suppression() {
        let bounds = Rect::new(400, 400, 128, 128);
        let ptr = Arc::new(Mutex::new(Point::new(564, 464)));
        let mut ctrl =
            CursorInteractionController::new(MockPointer(Arc::clone(&ptr)), 15_000, true);

        let mut t = 2_000u64;
        let mut push_count = 0;
        for _ in 0..55 {
            if matches!(
                ctrl.tick(t, bounds, true, false),
                Some(CursorEvent::PushCursorTriggered(_))
            ) {
                push_count += 1;
            }
            t += 100;
        }
        assert_eq!(ctrl.state(), CursorState::PushCursor);
        assert_eq!(push_count, 1);

        ctrl.reset_state_to_idle();
        t += 20_000;
        for _ in 0..60 {
            assert!(ctrl.tick(t, bounds, true, true).is_none());
            t += 100;
        }

        ctrl.set_discreet_mode(true);
        for _ in 0..60 {
            assert!(ctrl.tick(t, bounds, true, false).is_none());
            t += 100;
        }
        assert_eq!(ctrl.state(), CursorState::Idle);

        let mon = Rect::new(0, 0, 1920, 1080);
        let game = WindowInfo {
            handle: WindowHandle(1),
            class_name: "Game".into(),
            title: "Valorant".into(),
            rect: mon,
            maximized: false,
            minimized: false,
            visible: true,
            owner_pid: 555,
        };
        let desktop = WindowInfo {
            handle: WindowHandle(2),
            class_name: "Progman".into(),
            title: "Program Manager".into(),
            rect: mon,
            maximized: false,
            minimized: false,
            visible: true,
            owner_pid: 500,
        };
        assert!(is_fullscreen_window(&game, Some(mon), 9999));
        assert!(!is_fullscreen_window(&desktop, Some(mon), 9999));
    }

    #[test]
    fn single_sweep_does_not_trigger_dizzy() {
        let bounds = Rect::new(400, 400, 128, 128);
        let ptr = Arc::new(Mutex::new(Point::new(250, 464)));
        let mut ctrl =
            CursorInteractionController::new(MockPointer(Arc::clone(&ptr)), 15_000, true);

        let mut t = 1_000u64;
        let mut x = 250;
        while x <= 680 {
            *ptr.lock().unwrap() = Point::new(x, 464);
            assert!(ctrl.tick(t, bounds, true, false).is_none());
            x += 25;
            t += 100;
        }
        assert_eq!(ctrl.state(), CursorState::Idle);
    }
}
