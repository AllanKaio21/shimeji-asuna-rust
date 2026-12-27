//! Safe window-nudging planner and executor.
//!
//! Mirrors `WindowNudgeService.java`: computes small clamped horizontal pushes
//! for normal foreground windows while ignoring maximized, fullscreen, minimized,
//! shell/desktop, and Shimeji's own windows.

use asuna_core::Rect;

use crate::window::{NativeWindowApi, WindowInfo, WindowsNativeWindowApi};

/// Horizontal offset per nudge step in pixels.
pub const STEP_PX: i32 = 8;

/// Total number of synchronized push steps.
pub const PUSH_STEPS: usize = 3;

const BLOCKED_WINDOW_CLASSES: &[&str] = &[
    "shell_traywnd",
    "shell_secondarytraywnd",
    "progman",
    "workerw",
    "dv2controlhost",
    "windows.ui.core.corewindow",
    "notifyiconoverflowwindow",
    "tasklistthumbnailwnd",
    "multitaskingviewframe",
    "foregroundstaging",
];

/// Precomputed safe nudge trajectory for a single foreground window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NudgePlan {
    pub target: WindowInfo,
    pub work_area: Rect,
    /// `+1` pushes right, `-1` pushes left.
    pub direction: i32,
    pub step_target_xs: [i32; PUSH_STEPS],
    pub target_y: i32,
}

/// Safe window-nudging service parameterized by [`NativeWindowApi`].
pub struct WindowNudgeService<A: NativeWindowApi = WindowsNativeWindowApi> {
    api: A,
}

impl Default for WindowNudgeService<WindowsNativeWindowApi> {
    fn default() -> Self {
        Self::new(WindowsNativeWindowApi::new())
    }
}

impl<A: NativeWindowApi> WindowNudgeService<A> {
    /// Creates a new nudge service wrapping `api`.
    pub fn new(api: A) -> Self {
        Self { api }
    }

    /// Returns `true` only when `win` is safe and eligible to be nudged.
    pub fn is_eligible(
        win: &WindowInfo,
        monitor_full: Option<Rect>,
        work_area: Option<Rect>,
        current_pid: u32,
    ) -> bool {
        if !win.visible
            || win.handle.0 == 0
            || win.maximized
            || win.minimized
            || win.rect.is_empty()
        {
            return false;
        }
        if current_pid > 0 && win.owner_pid == current_pid {
            return false;
        }
        let title_lower = win.title.to_lowercase();
        if title_lower.contains("shimeji") || title_lower.contains("asuna") {
            return false;
        }
        let class_lower = win.class_name.to_lowercase();
        if BLOCKED_WINDOW_CLASSES.contains(&class_lower.as_str()) {
            return false;
        }
        if let Some(full) = monitor_full {
            if !full.is_empty()
                && win.rect.width >= full.width - 4
                && win.rect.height >= full.height - 4
            {
                return false;
            }
        }
        if let Some(work) = work_area {
            if !work.is_empty() && win.rect.width >= work.width && win.rect.height >= work.height {
                return false;
            }
        }
        true
    }

    /// Clamps a desired window X coordinate strictly within `work_area`.
    pub fn compute_clamped_x(desired_x: i32, window_width: i32, work_area: Rect) -> i32 {
        let min_x = work_area.x;
        let max_x = min_x.max(work_area.x + work_area.width - window_width);
        desired_x.clamp(min_x, max_x)
    }

    /// Computes a safe 3-step nudge plan for the foreground window, or `None` if blocked.
    pub fn plan_foreground_nudge(&self) -> Option<NudgePlan> {
        let win = self.api.get_foreground_window_info()?;
        let full = self.api.get_monitor_full_bounds(&win);
        let work = self.api.get_monitor_work_area(&win)?;
        if work.is_empty() {
            return None;
        }
        let my_pid = self.api.get_current_process_id();
        if !Self::is_eligible(&win, full, Some(work), my_pid) {
            return None;
        }

        let min_x = work.x;
        let max_x = work.x + work.width - win.rect.width;
        if max_x <= min_x {
            return None;
        }

        let space_right = max_x - win.rect.x;
        let space_left = win.rect.x - min_x;
        let direction = if space_right >= STEP_PX {
            1
        } else if space_left >= STEP_PX {
            -1
        } else if space_right > 0 {
            1
        } else if space_left > 0 {
            -1
        } else {
            return None;
        };

        let mut step_target_xs = [0i32; PUSH_STEPS];
        for (idx, slot) in step_target_xs.iter_mut().enumerate() {
            let raw_x = win.rect.x + direction * STEP_PX * (idx as i32 + 1);
            *slot = Self::compute_clamped_x(raw_x, win.rect.width, work);
        }

        let min_y = work.y;
        let max_y = min_y.max(work.y + work.height - win.rect.height);
        let target_y = win.rect.y.clamp(min_y, max_y);

        Some(NudgePlan {
            target: win,
            work_area: work,
            direction,
            step_target_xs,
            target_y,
        })
    }

    /// Executes a single synchronized nudge step without stealing focus.
    pub fn execute_step(&self, plan: &NudgePlan, step_index: usize) -> bool {
        let Some(&target_x) = plan.step_target_xs.get(step_index) else {
            return false;
        };
        self.api
            .move_window_no_focus(plan.target.handle, target_x, plan.target_y)
    }

    /// Executes all nudge steps immediately.
    pub fn execute_all_steps(&self, plan: &NudgePlan) -> bool {
        let mut any = false;
        for idx in 0..PUSH_STEPS {
            if self.execute_step(plan, idx) {
                any = true;
            }
        }
        any
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::window::WindowHandle;

    struct MockWindowApi {
        foreground: Option<WindowInfo>,
        work_area: Rect,
        full_bounds: Rect,
        my_pid: u32,
        moves: Mutex<Vec<(WindowHandle, i32, i32)>>,
    }

    impl NativeWindowApi for MockWindowApi {
        fn get_foreground_window_info(&self) -> Option<WindowInfo> {
            self.foreground.clone()
        }

        fn get_monitor_work_area(&self, _window: &WindowInfo) -> Option<Rect> {
            Some(self.work_area)
        }

        fn get_monitor_full_bounds(&self, _window: &WindowInfo) -> Option<Rect> {
            Some(self.full_bounds)
        }

        fn move_window_no_focus(&self, handle: WindowHandle, x: i32, y: i32) -> bool {
            self.moves.lock().unwrap().push((handle, x, y));
            true
        }

        fn get_current_process_id(&self) -> u32 {
            self.my_pid
        }
    }

    fn mk_win(
        id: isize,
        class_name: &str,
        title: &str,
        rect: Rect,
        maximized: bool,
        minimized: bool,
        owner_pid: u32,
    ) -> WindowInfo {
        WindowInfo {
            handle: WindowHandle(id),
            class_name: class_name.to_string(),
            title: title.to_string(),
            rect,
            maximized,
            minimized,
            visible: true,
            owner_pid,
        }
    }

    #[test]
    fn safety_filters_block_unsafe_windows_and_never_move_them() {
        let full = Rect::new(0, 0, 1920, 1080);
        let work = Rect::new(0, 0, 1920, 1040);
        let my_pid = 9999;

        let blocked = [
            mk_win(1, "Chrome_WidgetWin_1", "Browser", work, true, false, 1234),
            mk_win(
                2,
                "Notepad",
                "Notes",
                Rect::new(100, 100, 600, 400),
                false,
                true,
                1234,
            ),
            mk_win(3, "GameWnd", "Valorant", full, false, false, 1234),
            mk_win(
                4,
                "Shell_TrayWnd",
                "",
                Rect::new(0, 1040, 1920, 40),
                false,
                false,
                500,
            ),
            mk_win(
                5,
                "Progman",
                "Program Manager",
                Rect::new(0, 0, 800, 600),
                false,
                false,
                500,
            ),
            mk_win(
                6,
                "SunAwtWindow",
                "Helper",
                Rect::new(200, 200, 400, 300),
                false,
                false,
                my_pid,
            ),
            mk_win(
                7,
                "SunAwtWindow",
                "Shimeji Asuna",
                Rect::new(200, 200, 400, 300),
                false,
                false,
                1234,
            ),
        ];

        for win in &blocked {
            assert!(
                !WindowNudgeService::<MockWindowApi>::is_eligible(
                    win,
                    Some(full),
                    Some(work),
                    my_pid
                ),
                "window should be blocked: {:?}",
                win
            );
        }

        let normal = mk_win(
            8,
            "Notepad",
            "notes.txt - Notepad",
            Rect::new(300, 200, 700, 500),
            false,
            false,
            1234,
        );
        assert!(WindowNudgeService::<MockWindowApi>::is_eligible(
            &normal,
            Some(full),
            Some(work),
            my_pid
        ));

        let api = MockWindowApi {
            foreground: Some(blocked[3].clone()),
            work_area: work,
            full_bounds: full,
            my_pid,
            moves: Mutex::new(Vec::new()),
        };
        let svc = WindowNudgeService::new(api);
        assert!(svc.plan_foreground_nudge().is_none());
        assert!(svc.api.moves.lock().unwrap().is_empty());
    }

    #[test]
    fn bounds_clamping_direction_flip_and_tight_gap() {
        let full = Rect::new(0, 0, 1920, 1080);
        let work = Rect::new(0, 0, 1920, 1040);

        assert_eq!(
            WindowNudgeService::<MockWindowApi>::compute_clamped_x(-50, 800, work),
            0
        );
        assert_eq!(
            WindowNudgeService::<MockWindowApi>::compute_clamped_x(1500, 800, work),
            1120
        );

        let right_edge = mk_win(
            1,
            "Notepad",
            "doc.txt",
            Rect::new(1120, 100, 800, 600),
            false,
            false,
            1000,
        );
        let svc_right = WindowNudgeService::new(MockWindowApi {
            foreground: Some(right_edge.clone()),
            work_area: work,
            full_bounds: full,
            my_pid: 9999,
            moves: Mutex::new(Vec::new()),
        });
        let plan_left = svc_right.plan_foreground_nudge().unwrap();
        assert_eq!(plan_left.direction, -1);
        assert!(plan_left
            .step_target_xs
            .iter()
            .all(|&x| x >= work.x && x + right_edge.rect.width <= work.right()));

        let tight = mk_win(
            2,
            "Notepad",
            "doc.txt",
            Rect::new(0, 100, 1908, 600),
            false,
            false,
            1000,
        );
        let svc_tight = WindowNudgeService::new(MockWindowApi {
            foreground: Some(tight),
            work_area: work,
            full_bounds: full,
            my_pid: 9999,
            moves: Mutex::new(Vec::new()),
        });
        let plan_tight = svc_tight.plan_foreground_nudge().unwrap();
        assert_eq!(plan_tight.direction, 1);
        assert_eq!(plan_tight.step_target_xs, [8, 12, 12]);
    }

    #[test]
    fn executes_three_step_sequence() {
        let full = Rect::new(0, 0, 1920, 1080);
        let work = Rect::new(0, 0, 1920, 1040);
        let win = mk_win(
            9,
            "Notepad",
            "todo.txt",
            Rect::new(400, 200, 700, 500),
            false,
            false,
            2000,
        );
        let svc = WindowNudgeService::new(MockWindowApi {
            foreground: Some(win),
            work_area: work,
            full_bounds: full,
            my_pid: 9999,
            moves: Mutex::new(Vec::new()),
        });

        let plan = svc.plan_foreground_nudge().unwrap();
        assert_eq!(plan.direction, 1);
        assert_eq!(plan.step_target_xs, [408, 416, 424]);
        assert!(svc.execute_all_steps(&plan));

        let xs: Vec<i32> = svc
            .api
            .moves
            .lock()
            .unwrap()
            .iter()
            .map(|(_, x, _)| *x)
            .collect();
        assert_eq!(xs, vec![408, 416, 424]);
    }
}
