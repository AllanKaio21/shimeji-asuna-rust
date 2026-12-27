//! High-level Windows desktop UI host coordinating mascot windows, overlays, tray, and menus.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

use asuna_core::{AiMessages, Point, Rect, ShimejiSettings, ThemeConfig};
use asuna_engine::{Mascot, MascotFrame, MascotId};

use crate::canvas::{render_speech_bubble_themed, render_sticky_note, FontRenderer};
use crate::error::UiError;
use crate::layered_window::{LayeredWindow, WindowRole};
use crate::menu::{build_context_menu, track_popup_menu, UiCommand};
use crate::overlay::{
    compute_bubble_placement, compute_sticky_note_placement, SpeechBubbleState, StickyNoteState,
};
use crate::themed_menu::track_themed_popup_menu;
use crate::tray::TrayIcon;

struct RenderedMascot {
    window: LayeredWindow,
    last_frame_ptr: usize,
    last_pos: Point,
    last_alpha: u8,
}

/// Manages all native Win32 layered windows, overlays, tray icon, and input events.
pub struct DesktopUiHost {
    font: FontRenderer,
    theme: ThemeConfig,
    opacity_alpha: u8,
    following_cursor: bool,
    tx: Sender<UiCommand>,
    rx: Receiver<UiCommand>,
    mascot_windows: HashMap<MascotId, RenderedMascot>,
    bubble_window: LayeredWindow,
    bubble_state: SpeechBubbleState,
    bubble_size: (i32, i32),
    bubble_tail_above: bool,
    sticky_window: LayeredWindow,
    sticky_state: StickyNoteState,
    sticky_size: (i32, i32),
    tray: Option<TrayIcon>,
}

impl DesktopUiHost {
    /// Initializes OLE, system tray icon, and hidden speech bubble / sticky note windows.
    pub fn new(icon_path: &Path, bubble_duration_ms: u64) -> Result<Self, UiError> {
        Self::new_with_title(icon_path, "Shimeji", bubble_duration_ms)
    }

    /// Initializes the UI host with a custom tray tooltip / persona name.
    pub fn new_with_title(
        icon_path: &Path,
        tray_tooltip: &str,
        bubble_duration_ms: u64,
    ) -> Result<Self, UiError> {
        crate::drop_target::init_ole();
        let (tx, rx) = mpsc::channel();
        let bubble_window = LayeredWindow::create(WindowRole::SpeechBubble, tx.clone(), false)?;
        let sticky_window = LayeredWindow::create(WindowRole::StickyNote, tx.clone(), false)?;
        let tray = TrayIcon::create(icon_path, tray_tooltip, tx.clone()).ok();

        Ok(Self {
            font: FontRenderer::load_system_bold(),
            theme: ThemeConfig::default(),
            opacity_alpha: 255,
            following_cursor: false,
            tx,
            rx,
            mascot_windows: HashMap::new(),
            bubble_window,
            bubble_state: SpeechBubbleState::new(bubble_duration_ms),
            bubble_size: (0, 0),
            bubble_tail_above: false,
            sticky_window,
            sticky_state: StickyNoteState::default(),
            sticky_size: (0, 0),
            tray,
        })
    }

    pub fn set_theme(&mut self, theme: ThemeConfig) {
        self.theme = theme;
    }

    pub fn theme(&self) -> &ThemeConfig {
        &self.theme
    }

    pub fn set_opacity_percent(&mut self, percent: u8) {
        let clamped = percent.clamp(10, 100);
        self.opacity_alpha = ((clamped as f32 / 100.0) * 255.0).round() as u8;
    }

    pub fn set_following_cursor(&mut self, following: bool) {
        self.following_cursor = following;
    }

    /// Updates the system tray icon and tooltip text live.
    pub fn update_tray(&mut self, icon_path: &Path, tooltip: &str) {
        if let Some(ref mut tray) = self.tray {
            tray.update(icon_path, tooltip);
        }
    }

    /// Pumps pending Win32 messages, drains queued UI commands, and checks overlay expiration.
    pub fn pump_events(&mut self, now_ms: u64) -> Vec<UiCommand> {
        pump_win32_messages();
        let mut cmds = Vec::new();
        while let Ok(cmd) = self.rx.try_recv() {
            cmds.push(cmd);
        }
        if self.bubble_state.tick_expire(now_ms) {
            self.bubble_window.hide();
        }
        cmds
    }

    /// Synchronizes Win32 layered windows with the current engine mascot list and repositions overlays.
    pub fn sync_mascots(&mut self, mascots: &[Mascot], work_area: Rect) {
        let active_ids: HashSet<MascotId> = mascots.iter().map(|m| m.id).collect();
        self.mascot_windows.retain(|id, _| active_ids.contains(id));

        let mut primary_bounds = None;
        for mascot in mascots {
            if !mascot.transient && primary_bounds.is_none() {
                primary_bounds = Some(mascot.bounds());
            }

            let Some(ref frame) = mascot.current_frame else {
                continue;
            };
            let screen_pos = frame.top_left_for_anchor(mascot.anchor);
            let frame_ptr = Arc::as_ptr(frame) as usize;

            if !self.mascot_windows.contains_key(&mascot.id) {
                let accept_drops = !mascot.transient;
                if let Ok(win) = LayeredWindow::create(
                    WindowRole::Mascot(mascot.id),
                    self.tx.clone(),
                    accept_drops,
                ) {
                    self.mascot_windows.insert(
                        mascot.id,
                        RenderedMascot {
                            window: win,
                            last_frame_ptr: 0,
                            last_pos: Point::new(i32::MIN, i32::MIN),
                            last_alpha: 0,
                        },
                    );
                }
            }

            if let Some(entry) = self.mascot_windows.get_mut(&mascot.id) {
                if entry.last_frame_ptr != frame_ptr
                    || entry.last_pos != screen_pos
                    || entry.last_alpha != self.opacity_alpha
                {
                    let frame_ref: &MascotFrame = frame.as_ref();
                    if entry
                        .window
                        .update_bgra_with_alpha(
                            screen_pos,
                            frame_ref.width,
                            frame_ref.height,
                            &frame_ref.premultiplied_bgra,
                            self.opacity_alpha,
                        )
                        .is_ok()
                    {
                        entry.last_frame_ptr = frame_ptr;
                        entry.last_pos = screen_pos;
                        entry.last_alpha = self.opacity_alpha;
                    }
                }
            }
        }

        if let Some(bounds) = primary_bounds {
            self.reposition_overlays(bounds, work_area);
        }
    }

    fn reposition_overlays(&mut self, mascot_bounds: Rect, work_area: Rect) {
        if let Some(text) = self.bubble_state.active_text().map(str::to_string) {
            let placement = compute_bubble_placement(
                mascot_bounds,
                self.bubble_size.0.max(1),
                self.bubble_size.1.max(1),
                work_area,
            );
            if placement.tail_above != self.bubble_tail_above {
                self.bubble_tail_above = placement.tail_above;
                let (surf, metrics) = render_speech_bubble_themed(
                    &self.font,
                    &text,
                    placement.tail_above,
                    placement.tail_offset_x,
                    &self.theme,
                );
                self.bubble_size = (metrics.width as i32, metrics.height as i32);
                let _ = self.bubble_window.update_bgra(
                    placement.pos,
                    surf.width,
                    surf.height,
                    &surf.premultiplied_bgra,
                );
            } else {
                self.bubble_window.move_only(placement.pos);
            }
        }

        if self.sticky_state.is_visible() {
            let pos = compute_sticky_note_placement(
                mascot_bounds,
                self.sticky_size.0.max(1),
                self.sticky_size.1.max(1),
                work_area,
            );
            self.sticky_window.move_only(pos);
        }
    }

    /// Shows the speech bubble above (or below) the mascot.
    pub fn show_bubble(
        &mut self,
        text: &str,
        duration_ms: Option<u64>,
        mascot_bounds: Option<Rect>,
        work_area: Rect,
        now_ms: u64,
    ) {
        if !self.bubble_state.show(text, now_ms, duration_ms) {
            return;
        }
        let target = mascot_bounds.unwrap_or_else(|| {
            Rect::new(
                work_area.x + work_area.width / 2 - 64,
                work_area.bottom() - 128,
                128,
                128,
            )
        });
        let (probe, metrics) =
            render_speech_bubble_themed(&self.font, text, false, 60, &self.theme);
        let placement = compute_bubble_placement(
            target,
            metrics.width as i32,
            metrics.height as i32,
            work_area,
        );
        self.bubble_tail_above = placement.tail_above;
        let (surf, final_metrics) = if placement.tail_above {
            render_speech_bubble_themed(
                &self.font,
                text,
                true,
                placement.tail_offset_x,
                &self.theme,
            )
        } else {
            (probe, metrics)
        };
        self.bubble_size = (final_metrics.width as i32, final_metrics.height as i32);
        let _ = self.bubble_window.update_bgra(
            placement.pos,
            surf.width,
            surf.height,
            &surf.premultiplied_bgra,
        );
    }

    /// Hides the speech bubble immediately.
    pub fn hide_bubble(&mut self) {
        self.bubble_state.hide();
        self.bubble_window.hide();
    }

    /// Displays the yellow sticky note overlay following the mascot.
    pub fn show_sticky_note(
        &mut self,
        raw_text: &str,
        mascot_bounds: Option<Rect>,
        work_area: Rect,
    ) -> Option<String> {
        let normalized = self.sticky_state.show(raw_text)?;
        let (surf, metrics) = render_sticky_note(&self.font, &normalized);
        self.sticky_state.set_close_bounds(metrics.close_bounds);
        self.sticky_size = (metrics.width as i32, metrics.height as i32);

        let target = mascot_bounds.unwrap_or_else(|| {
            Rect::new(
                work_area.x + work_area.width / 2 - 64,
                work_area.bottom() - 128,
                128,
                128,
            )
        });
        let pos = compute_sticky_note_placement(
            target,
            self.sticky_size.0,
            self.sticky_size.1,
            work_area,
        );
        let _ =
            self.sticky_window
                .update_bgra(pos, surf.width, surf.height, &surf.premultiplied_bgra);
        Some(normalized)
    }

    /// Hides the sticky note overlay.
    pub fn hide_sticky_note(&mut self) {
        self.sticky_state.hide();
        self.sticky_window.hide();
    }

    pub fn has_sticky_note(&self) -> bool {
        self.sticky_state.is_visible()
    }

    pub fn active_sticky_text(&self) -> Option<&str> {
        self.sticky_state.active_text()
    }

    /// Returns `true` when a local click coordinate lies inside the sticky note `'×'` button.
    pub fn is_sticky_close_hit(&self, local_pt: Point) -> bool {
        self.sticky_state.is_close_hit(local_pt)
    }

    /// Opens the localized context menu (custom Asuna-themed or classic Win32 fallback).
    #[allow(clippy::too_many_arguments)]
    pub fn show_context_menu(
        &mut self,
        screen_pos: Point,
        work_area: Rect,
        messages: &AiMessages,
        visible_behaviors: &[&str],
        settings: &ShimejiSettings,
        is_paused: bool,
        is_caged: bool,
        mascot_id: Option<MascotId>,
    ) -> Option<UiCommand> {
        let mut model = build_context_menu(
            messages,
            visible_behaviors,
            settings,
            is_paused,
            is_caged,
            self.sticky_state.is_visible(),
            mascot_id,
        );
        if self.following_cursor {
            model.set_command_checked(&UiCommand::FollowCursor, true);
        }
        if settings.use_custom_themed_menu {
            return track_themed_popup_menu(screen_pos, work_area, &model, &self.font, &self.theme);
        }
        let owner_hwnd = self
            .tray
            .as_ref()
            .map(TrayIcon::hwnd_raw)
            .unwrap_or_else(|| self.bubble_window.hwnd_raw());
        track_popup_menu(owner_hwnd, screen_pos, &model)
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn pump_win32_messages() {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
    };

    let mut msg = MSG::default();
    while unsafe { PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(not(windows))]
fn pump_win32_messages() {}
