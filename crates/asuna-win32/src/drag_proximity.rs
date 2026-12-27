//! Proximity watcher for active Windows Explorer file drags (`SysDragImage`).
//!
//! Mirrors `FileDragProximityWatcher.java` with hysteresis radii so the mascot
//! smoothly opens her mouth as a dragged file nears and closes it cleanly when moved away.

use asuna_core::{Point, Rect};

pub const POLL_INTERVAL_MS: u64 = 120;
pub const ENTER_RADIUS_PX: f64 = 150.0;
pub const EXIT_RADIUS_PX: f64 = 175.0;

/// Event emitted when a dragged file enters, updates within, or exits the anticipation zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragProximityEvent {
    Near(Point),
    Away,
}

/// Abstract OS drag signal provider enabling deterministic unit testing.
pub trait DragSignalProvider: Send + Sync {
    /// Returns `true` when Explorer is actively dragging a file with left button held.
    fn is_explorer_file_drag_active(&self) -> bool;

    /// Returns the current screen coordinates of the mouse cursor.
    fn get_pointer_location(&self) -> Option<Point>;
}

/// Native Windows implementation inspecting `SysDragImage` and `VK_LBUTTON`.
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsDragSignalProvider;

impl WindowsDragSignalProvider {
    /// Creates a new Windows drag proximity signal provider.
    pub const fn new() -> Self {
        Self
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
impl DragSignalProvider for WindowsDragSignalProvider {
    fn is_explorer_file_drag_active(&self) -> bool {
        use windows::core::PCWSTR;
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
        use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

        let class_wide: Vec<u16> = "SysDragImage\0".encode_utf16().collect();
        let drag_hwnd = unsafe { FindWindowW(PCWSTR(class_wide.as_ptr()), PCWSTR::null()) };
        if drag_hwnd.is_err() || drag_hwnd.as_ref().is_ok_and(|h| h.is_invalid()) {
            return false;
        }
        let state = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16;
        (state & 0x8000) != 0
    }

    fn get_pointer_location(&self) -> Option<Point> {
        use crate::cursor::{PointerProvider, WindowsPointerProvider};
        WindowsPointerProvider::new().get_pointer_location()
    }
}

#[cfg(not(windows))]
impl DragSignalProvider for WindowsDragSignalProvider {
    fn is_explorer_file_drag_active(&self) -> bool {
        false
    }

    fn get_pointer_location(&self) -> Option<Point> {
        None
    }
}

/// Distance from the cursor to the mascot's mouth/drop target point.
pub fn distance_to_center(cursor: Point, bounds: Rect) -> f64 {
    let cx = bounds.x as f64 + bounds.width as f64 / 2.0;
    let cy = bounds.y as f64 + bounds.height as f64 * 0.62;
    ((cursor.x as f64) - cx).hypot((cursor.y as f64) - cy)
}

/// Returns `true` when `distance_px` enters the anticipation radius.
pub fn is_within_enter_radius(distance_px: f64) -> bool {
    distance_px <= ENTER_RADIUS_PX
}

/// Returns `true` when `distance_px` leaves the hysteresis exit radius.
pub fn is_outside_exit_radius(distance_px: f64) -> bool {
    distance_px > EXIT_RADIUS_PX
}

/// Stateful hysteresis watcher for dragged files approaching the mascot.
pub struct FileDragProximityWatcher<D: DragSignalProvider = WindowsDragSignalProvider> {
    signal: D,
    near_active: bool,
}

impl Default for FileDragProximityWatcher<WindowsDragSignalProvider> {
    fn default() -> Self {
        Self::new(WindowsDragSignalProvider::new())
    }
}

impl<D: DragSignalProvider> FileDragProximityWatcher<D> {
    /// Creates a new watcher wrapping `signal`.
    pub fn new(signal: D) -> Self {
        Self {
            signal,
            near_active: false,
        }
    }

    /// Returns whether the drag cursor is currently inside the anticipation zone.
    pub fn is_near_active(&self) -> bool {
        self.near_active
    }

    /// Evaluates one proximity poll against the mascot's current screen bounds.
    pub fn poll_once(&mut self, bounds: Option<Rect>) -> Option<DragProximityEvent> {
        if !self.signal.is_explorer_file_drag_active() {
            if self.near_active {
                self.near_active = false;
                return Some(DragProximityEvent::Away);
            }
            return None;
        }

        let (Some(bounds), Some(cursor)) = (bounds, self.signal.get_pointer_location()) else {
            if self.near_active {
                self.near_active = false;
                return Some(DragProximityEvent::Away);
            }
            return None;
        };

        let dist = distance_to_center(cursor, bounds);
        if !self.near_active && is_within_enter_radius(dist) {
            self.near_active = true;
            Some(DragProximityEvent::Near(cursor))
        } else if self.near_active {
            if is_outside_exit_radius(dist) {
                self.near_active = false;
                Some(DragProximityEvent::Away)
            } else {
                Some(DragProximityEvent::Near(cursor))
            }
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    struct MockDragState {
        dragging: bool,
        cursor: Point,
    }

    struct MockDragSignal(Arc<Mutex<MockDragState>>);

    impl DragSignalProvider for MockDragSignal {
        fn is_explorer_file_drag_active(&self) -> bool {
            self.0.lock().unwrap().dragging
        }

        fn get_pointer_location(&self) -> Option<Point> {
            Some(self.0.lock().unwrap().cursor)
        }
    }

    #[test]
    fn hysteresis_enters_stays_near_exits_and_handles_release() {
        let bounds = Rect::new(400, 400, 100, 100);
        // target center: (450, 462)
        let state = Arc::new(Mutex::new(MockDragState {
            dragging: true,
            cursor: Point::new(650, 462), // 200px away
        }));
        let mut watcher = FileDragProximityWatcher::new(MockDragSignal(Arc::clone(&state)));

        assert_eq!(watcher.poll_once(Some(bounds)), None);

        // Move inside enter radius (140px away)
        state.lock().unwrap().cursor = Point::new(590, 462);
        assert_eq!(
            watcher.poll_once(Some(bounds)),
            Some(DragProximityEvent::Near(Point::new(590, 462)))
        );
        assert!(watcher.is_near_active());

        // Move to hysteresis band (160px away) -> stays near
        state.lock().unwrap().cursor = Point::new(610, 462);
        assert_eq!(
            watcher.poll_once(Some(bounds)),
            Some(DragProximityEvent::Near(Point::new(610, 462)))
        );
        assert!(watcher.is_near_active());

        // Move beyond exit radius (180px away) -> Away
        state.lock().unwrap().cursor = Point::new(630, 462);
        assert_eq!(
            watcher.poll_once(Some(bounds)),
            Some(DragProximityEvent::Away)
        );
        assert!(!watcher.is_near_active());

        // Re-enter and then release mouse button -> Away
        state.lock().unwrap().cursor = Point::new(500, 462);
        assert!(matches!(
            watcher.poll_once(Some(bounds)),
            Some(DragProximityEvent::Near(_))
        ));
        state.lock().unwrap().dragging = false;
        assert_eq!(
            watcher.poll_once(Some(bounds)),
            Some(DragProximityEvent::Away)
        );
    }
}
