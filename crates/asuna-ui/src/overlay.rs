//! Pure placement and lifecycle state for `SpeechBubble` and `StickyNoteOverlay`.

use asuna_core::{normalize_note_text, Point, Rect};

/// Computed screen placement and tail orientation for a speech bubble.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BubblePlacement {
    pub pos: Point,
    pub tail_above: bool,
    pub tail_offset_x: i32,
}

/// Positions a speech bubble centered above `mascot_bounds`, flipping below if near top edge.
pub fn compute_bubble_placement(
    mascot_bounds: Rect,
    bubble_w: i32,
    bubble_h: i32,
    work_area: Rect,
) -> BubblePlacement {
    let mut x = mascot_bounds.x + (mascot_bounds.width - bubble_w) / 2;
    let mut y = mascot_bounds.y - bubble_h + 22;

    let min_x = work_area.x + 6;
    let max_x = min_x.max(work_area.right() - bubble_w - 6);
    x = x.clamp(min_x, max_x);

    let mut tail_above = false;
    if y < work_area.y + 6 {
        y = mascot_bounds.bottom() - 6;
        tail_above = true;
    }
    let min_y = work_area.y + 6;
    let max_y = min_y.max(work_area.bottom() - bubble_h - 6);
    y = y.clamp(min_y, max_y);

    let mascot_cx = mascot_bounds.x + mascot_bounds.width / 2;
    let tail_offset_x = (mascot_cx - x).clamp(18, (bubble_w - 18).max(18));

    BubblePlacement {
        pos: Point::new(x, y),
        tail_above,
        tail_offset_x,
    }
}

/// Positions a sticky note near the mascot's hands while clamping inside `work_area`.
pub fn compute_sticky_note_placement(
    mascot_bounds: Rect,
    note_w: i32,
    note_h: i32,
    work_area: Rect,
) -> Point {
    let mut x = mascot_bounds.x + (mascot_bounds.width - note_w) / 2;
    let mut y = mascot_bounds.bottom() - note_h - 8;

    let min_x = work_area.x + 6;
    let max_x = min_x.max(work_area.right() - note_w - 6);
    let min_y = work_area.y + 6;
    let max_y = min_y.max(work_area.bottom() - note_h - 6);

    x = x.clamp(min_x, max_x);
    y = y.clamp(min_y, max_y);
    Point::new(x, y)
}

/// Visibility and auto-hide expiration timer state for the speech bubble.
#[derive(Debug, Clone)]
pub struct SpeechBubbleState {
    active_text: Option<String>,
    expires_at_ms: u64,
    default_duration_ms: u64,
}

impl SpeechBubbleState {
    pub fn new(default_duration_ms: u64) -> Self {
        Self {
            active_text: None,
            expires_at_ms: 0,
            default_duration_ms: default_duration_ms.max(3000),
        }
    }

    pub fn active_text(&self) -> Option<&str> {
        self.active_text.as_deref()
    }

    pub fn is_visible(&self) -> bool {
        self.active_text.is_some()
    }

    pub fn show(&mut self, text: &str, now_ms: u64, duration_ms: Option<u64>) -> bool {
        let clean = text.trim();
        if clean.is_empty() {
            return false;
        }
        let dur = duration_ms.unwrap_or(self.default_duration_ms).max(2500);
        self.active_text = Some(clean.to_string());
        self.expires_at_ms = now_ms.saturating_add(dur);
        true
    }

    pub fn hide(&mut self) {
        self.active_text = None;
        self.expires_at_ms = 0;
    }

    /// Returns `true` when the bubble just expired and should be hidden.
    pub fn tick_expire(&mut self, now_ms: u64) -> bool {
        if self.active_text.is_some() && now_ms >= self.expires_at_ms {
            self.hide();
            true
        } else {
            false
        }
    }
}

/// Visibility and close-button hit-test state for the sticky note overlay.
#[derive(Debug, Clone, Default)]
pub struct StickyNoteState {
    active_text: Option<String>,
    close_bounds: Rect,
}

impl StickyNoteState {
    pub fn active_text(&self) -> Option<&str> {
        self.active_text.as_deref()
    }

    pub fn is_visible(&self) -> bool {
        self.active_text.is_some()
    }

    pub fn set_close_bounds(&mut self, bounds: Rect) {
        self.close_bounds = bounds;
    }

    pub fn show(&mut self, raw_text: &str) -> Option<String> {
        let clean = normalize_note_text(raw_text);
        if clean.is_empty() {
            return None;
        }
        self.active_text = Some(clean.clone());
        Some(clean)
    }

    pub fn hide(&mut self) {
        self.active_text = None;
    }

    pub fn is_close_hit(&self, local_pt: Point) -> bool {
        self.close_bounds.contains(local_pt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bubble_placement_flips_below_near_top_and_clamps_edges() {
        let work = Rect::new(0, 0, 1920, 1040);

        let near_top = compute_bubble_placement(Rect::new(500, 10, 128, 128), 220, 80, work);
        assert!(near_top.tail_above);
        assert!(near_top.pos.y >= 6);

        let near_left = compute_bubble_placement(Rect::new(0, 800, 128, 128), 240, 70, work);
        assert!(!near_left.tail_above);
        assert_eq!(near_left.pos.x, 6);

        let near_right = compute_bubble_placement(Rect::new(1820, 800, 128, 128), 240, 70, work);
        assert!(near_right.pos.x + 240 <= work.right() - 6);
    }

    #[test]
    fn sticky_note_placement_and_lifecycle_work() {
        let work = Rect::new(0, 0, 1920, 1040);
        let pos = compute_sticky_note_placement(Rect::new(0, 0, 128, 128), 180, 90, work);
        assert!(pos.x >= 6 && pos.y >= 6);

        let mut bubble = SpeechBubbleState::new(5000);
        assert!(bubble.show("Oi!", 1000, None));
        assert!(!bubble.tick_expire(5999));
        assert!(bubble.tick_expire(6000));
        assert!(!bubble.is_visible());

        let mut note = StickyNoteState::default();
        assert!(note.show("   ").is_none());
        assert_eq!(note.show("Lembrar água").as_deref(), Some("Lembrar água"));
        note.set_close_bounds(Rect::new(150, 5, 16, 16));
        assert!(note.is_close_hit(Point::new(155, 10)));
        assert!(!note.is_close_hit(Point::new(20, 20)));
        note.hide();
        assert!(!note.is_visible());
    }
}
