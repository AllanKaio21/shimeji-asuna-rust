//! Desktop environment geometry (work area, active interactive window, cursor) and borders.

use asuna_core::{Point, Rect};

const BORDER_TOLERANCE_PX: i32 = 1;

/// Screen-space cursor coordinate and per-tick delta velocity.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CursorEnv {
    pub pos: Point,
    pub dx: i32,
    pub dy: i32,
}

/// Active interactive window rectangle ("activeIE" in Shimeji-ee terminology).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ActiveWindowEnv {
    pub visible: bool,
    pub rect: Rect,
    pub dleft: i32,
    pub dtop: i32,
}

/// Mutable desktop environment queried by physics and expression evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvironmentState {
    pub work_area: Rect,
    pub active_ie: ActiveWindowEnv,
    pub cursor: CursorEnv,
}

impl Default for EnvironmentState {
    fn default() -> Self {
        Self {
            work_area: Rect::new(0, 0, 1920, 1040),
            active_ie: ActiveWindowEnv::default(),
            cursor: CursorEnv::default(),
        }
    }
}

impl EnvironmentState {
    /// Creates an environment with the given monitor work area.
    pub fn with_work_area(work_area: Rect) -> Self {
        Self {
            work_area,
            active_ie: ActiveWindowEnv::default(),
            cursor: CursorEnv::default(),
        }
    }

    /// Updates cursor position and computes frame-to-frame delta.
    pub fn update_cursor(&mut self, pos: Point) {
        self.cursor.dx = pos.x - self.cursor.pos.x;
        self.cursor.dy = pos.y - self.cursor.pos.y;
        self.cursor.pos = pos;
    }

    /// Updates the active interactive window rectangle and tracks top-left movement deltas.
    pub fn update_active_window(&mut self, rect: Option<Rect>) {
        match rect {
            Some(next) if !next.is_empty() => {
                if self.active_ie.visible {
                    self.active_ie.dleft = next.x - self.active_ie.rect.x;
                    self.active_ie.dtop = next.y - self.active_ie.rect.y;
                } else {
                    self.active_ie.dleft = 0;
                    self.active_ie.dtop = 0;
                }
                self.active_ie.visible = true;
                self.active_ie.rect = next;
            }
            _ => {
                self.active_ie.visible = false;
                self.active_ie.rect = Rect::default();
                self.active_ie.dleft = 0;
                self.active_ie.dtop = 0;
            }
        }
    }

    pub fn is_on_floor(&self, p: Point) -> bool {
        on_horizontal_border(
            p,
            self.work_area.x,
            self.work_area.right(),
            self.work_area.bottom(),
        )
    }

    pub fn is_on_ceiling(&self, p: Point) -> bool {
        on_horizontal_border(
            p,
            self.work_area.x,
            self.work_area.right(),
            self.work_area.y,
        )
    }

    pub fn is_on_work_left(&self, p: Point) -> bool {
        on_vertical_border(
            p,
            self.work_area.y,
            self.work_area.bottom(),
            self.work_area.x,
        )
    }

    pub fn is_on_work_right(&self, p: Point) -> bool {
        on_vertical_border(
            p,
            self.work_area.y,
            self.work_area.bottom(),
            self.work_area.right(),
        )
    }

    pub fn is_on_ie_top(&self, p: Point) -> bool {
        if !self.active_ie.visible {
            return false;
        }
        on_horizontal_border(
            p,
            self.active_ie.rect.x,
            self.active_ie.rect.right(),
            self.active_ie.rect.y,
        )
    }

    pub fn is_on_ie_bottom(&self, p: Point) -> bool {
        if !self.active_ie.visible {
            return false;
        }
        on_horizontal_border(
            p,
            self.active_ie.rect.x,
            self.active_ie.rect.right(),
            self.active_ie.rect.bottom(),
        )
    }

    pub fn is_on_ie_left(&self, p: Point) -> bool {
        if !self.active_ie.visible {
            return false;
        }
        on_vertical_border(
            p,
            self.active_ie.rect.y,
            self.active_ie.rect.bottom(),
            self.active_ie.rect.x,
        )
    }

    pub fn is_on_ie_right(&self, p: Point) -> bool {
        if !self.active_ie.visible {
            return false;
        }
        on_vertical_border(
            p,
            self.active_ie.rect.y,
            self.active_ie.rect.bottom(),
            self.active_ie.rect.right(),
        )
    }

    /// Returns `true` when `p` stands on either the desktop floor or active window top border.
    pub fn is_on_any_floor(&self, p: Point) -> bool {
        self.is_on_floor(p) || self.is_on_ie_top(p)
    }

    /// Returns `true` when `p` clings to any desktop wall or active window side border.
    pub fn is_on_any_wall(&self, p: Point) -> bool {
        self.is_on_work_left(p)
            || self.is_on_work_right(p)
            || self.is_on_ie_left(p)
            || self.is_on_ie_right(p)
    }

    /// Returns `true` when `p` clings to the desktop ceiling or active window bottom border.
    pub fn is_on_any_ceiling(&self, p: Point) -> bool {
        self.is_on_ceiling(p) || self.is_on_ie_bottom(p)
    }
}

fn on_horizontal_border(p: Point, x_min: i32, x_max: i32, y_line: i32) -> bool {
    p.x >= x_min && p.x <= x_max && (p.y - y_line).abs() <= BORDER_TOLERANCE_PX
}

fn on_vertical_border(p: Point, y_min: i32, y_max: i32, x_line: i32) -> bool {
    p.y >= y_min && p.y <= y_max && (p.x - x_line).abs() <= BORDER_TOLERANCE_PX
}
