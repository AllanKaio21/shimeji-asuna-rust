//! Custom anti-aliased themed popup menu rendered with `tiny-skia` + `ab_glyph`.
//!
//! Displays the Asuna-styled context menu (rounded corners, soft drop shadow,
//! crisp custom checkmarks, submenu chevrons, and hover highlights) in native
//! Win32 layered windows with zero flicker and full keyboard/mouse dismissal.

use asuna_core::{Point, Rect, ThemeConfig};
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform,
};

use crate::canvas::{FontRenderer, UiSurface};
use crate::menu::{MenuEntry, MenuModel, UiCommand};

const PAD_X: f32 = 8.0;
const PAD_Y: f32 = 8.0;
const ROW_H: f32 = 30.0;
const SEP_H: f32 = 9.0;
const CHECK_GUTTER: f32 = 26.0;
const SUB_ARROW_W: f32 = 24.0;
const SHADOW_PAD: f32 = 6.0;
const MIN_MENU_W: f32 = 210.0;

/// Vertical hit-test rectangle for a single rendered menu entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuRowRect {
    pub entry_index: usize,
    pub y_top: i32,
    pub y_bottom: i32,
    pub is_submenu: bool,
    pub is_separator: bool,
}

/// Computed dimensions and row hit boxes for a rendered themed menu.
#[derive(Debug, Clone)]
pub struct MenuLayout {
    pub width: u32,
    pub height: u32,
    pub rows: Vec<MenuRowRect>,
}

impl MenuLayout {
    /// Returns the `entry_index` under local coordinate `pt`, ignoring separators.
    pub fn hit_test(&self, pt: Point) -> Option<usize> {
        if pt.x < SHADOW_PAD as i32
            || pt.x > (self.width as i32) - SHADOW_PAD as i32
            || pt.y < SHADOW_PAD as i32
            || pt.y > (self.height as i32) - SHADOW_PAD as i32
        {
            return None;
        }
        self.rows
            .iter()
            .find(|r| !r.is_separator && pt.y >= r.y_top && pt.y < r.y_bottom)
            .map(|r| r.entry_index)
    }

    pub fn row_for_entry(&self, entry_index: usize) -> Option<&MenuRowRect> {
        self.rows.iter().find(|r| r.entry_index == entry_index)
    }
}

/// Renders `entries` into a premultiplied BGRA [`UiSurface`] styled with `theme`.
pub fn render_menu_surface(
    font: &FontRenderer,
    entries: &[MenuEntry],
    hovered_idx: Option<usize>,
    theme: &ThemeConfig,
) -> (UiSurface, MenuLayout) {
    let font_px = theme.font_size.clamp(11.0, 17.0);
    let max_label_w = entries
        .iter()
        .filter_map(|e| match e {
            MenuEntry::Item { label, .. } | MenuEntry::Submenu { label, .. } => {
                Some(font.measure_width(label, font_px))
            }
            MenuEntry::Separator => None,
        })
        .fold(0.0_f32, f32::max);

    let has_any_check = entries.iter().any(|e| {
        matches!(
            e,
            MenuEntry::Item {
                checked: Some(_),
                ..
            }
        )
    });
    let left_pad = if has_any_check { CHECK_GUTTER } else { 14.0 };
    let body_w = (left_pad + max_label_w + SUB_ARROW_W + PAD_X * 2.0)
        .max(MIN_MENU_W)
        .ceil();

    let mut body_h = PAD_Y * 2.0;
    for entry in entries {
        body_h += match entry {
            MenuEntry::Separator => SEP_H,
            _ => ROW_H,
        };
    }

    let total_w = (body_w + SHADOW_PAD * 2.0).ceil() as u32;
    let total_h = (body_h + SHADOW_PAD * 2.0).ceil() as u32;
    let mut pixmap = Pixmap::new(total_w.max(1), total_h.max(1))
        .unwrap_or_else(|| Pixmap::new(1, 1).unwrap_or_else(|| unreachable!()));

    let radius = theme.corner_radius.clamp(2.0, 18.0);
    let bx = SHADOW_PAD;
    let by = SHADOW_PAD;
    let menu_alpha = theme.menu_opacity.clamp(160, 255);

    // Drop shadow
    if let Some(sh) = rounded_rect_path(bx + 2.0, by + 3.0, body_w, body_h, radius) {
        let mut p = Paint::default();
        p.set_color(Color::from_rgba8(
            theme.text_color.r,
            theme.text_color.g,
            theme.text_color.b,
            if theme.is_dark() { 95 } else { 42 },
        ));
        p.anti_alias = true;
        pixmap.fill_path(&sh, &p, FillRule::Winding, Transform::identity(), None);
    }

    // Main background
    if let Some(bg) = rounded_rect_path(bx, by, body_w, body_h, radius) {
        let mut p = Paint::default();
        p.set_color(Color::from_rgba8(
            theme.secondary3.r,
            theme.secondary3.g,
            theme.secondary3.b,
            menu_alpha,
        ));
        p.anti_alias = true;
        pixmap.fill_path(&bg, &p, FillRule::Winding, Transform::identity(), None);

        let mut border = Paint::default();
        border.set_color(Color::from_rgba8(
            theme.primary1.r,
            theme.primary1.g,
            theme.primary1.b,
            210,
        ));
        border.anti_alias = true;
        let stroke = Stroke {
            width: 1.5,
            ..Stroke::default()
        };
        pixmap.stroke_path(&bg, &border, &stroke, Transform::identity(), None);
    }

    let ascent = font.ascent(font_px);
    let mut y = by + PAD_Y;
    let mut rows = Vec::with_capacity(entries.len());

    for (idx, entry) in entries.iter().enumerate() {
        match entry {
            MenuEntry::Separator => {
                let sy = y + SEP_H * 0.5;
                if let Some(rect) = tiny_skia::Rect::from_xywh(bx + 12.0, sy, body_w - 24.0, 1.0) {
                    let mut p = Paint::default();
                    p.set_color(Color::from_rgba8(
                        theme.secondary1.r,
                        theme.secondary1.g,
                        theme.secondary1.b,
                        180,
                    ));
                    pixmap.fill_rect(rect, &p, Transform::identity(), None);
                }
                rows.push(MenuRowRect {
                    entry_index: idx,
                    y_top: y as i32,
                    y_bottom: (y + SEP_H) as i32,
                    is_submenu: false,
                    is_separator: true,
                });
                y += SEP_H;
            }
            MenuEntry::Item { label, checked, .. } => {
                let is_hover = hovered_idx == Some(idx);
                if is_hover {
                    if let Some(hl) = rounded_rect_path(
                        bx + 6.0,
                        y + 2.0,
                        body_w - 12.0,
                        ROW_H - 4.0,
                        (radius * 0.65).max(4.0),
                    ) {
                        let mut p = Paint::default();
                        p.set_color(Color::from_rgba8(
                            theme.primary3.r,
                            theme.primary3.g,
                            theme.primary3.b,
                            245,
                        ));
                        p.anti_alias = true;
                        pixmap.fill_path(&hl, &p, FillRule::Winding, Transform::identity(), None);
                    }
                }

                if let Some(is_checked) = checked {
                    draw_checkbox(
                        &mut pixmap,
                        bx + 11.0,
                        y + (ROW_H - 14.0) * 0.5,
                        *is_checked,
                        theme,
                    );
                }

                let text_rgb = if is_hover && !theme.is_dark() {
                    [theme.primary1.r, theme.primary1.g, theme.primary1.b, 255]
                } else {
                    [
                        theme.text_color.r,
                        theme.text_color.g,
                        theme.text_color.b,
                        255,
                    ]
                };
                let baseline = y + (ROW_H - font_px) * 0.5 + ascent * 0.88;
                font.draw_text(
                    &mut pixmap,
                    label,
                    bx + left_pad + 6.0,
                    baseline,
                    font_px,
                    text_rgb,
                );

                rows.push(MenuRowRect {
                    entry_index: idx,
                    y_top: y as i32,
                    y_bottom: (y + ROW_H) as i32,
                    is_submenu: false,
                    is_separator: false,
                });
                y += ROW_H;
            }
            MenuEntry::Submenu { label, .. } => {
                let is_hover = hovered_idx == Some(idx);
                if is_hover {
                    if let Some(hl) = rounded_rect_path(
                        bx + 6.0,
                        y + 2.0,
                        body_w - 12.0,
                        ROW_H - 4.0,
                        (radius * 0.65).max(4.0),
                    ) {
                        let mut p = Paint::default();
                        p.set_color(Color::from_rgba8(
                            theme.primary3.r,
                            theme.primary3.g,
                            theme.primary3.b,
                            245,
                        ));
                        p.anti_alias = true;
                        pixmap.fill_path(&hl, &p, FillRule::Winding, Transform::identity(), None);
                    }
                }

                let text_rgb = if is_hover && !theme.is_dark() {
                    [theme.primary1.r, theme.primary1.g, theme.primary1.b, 255]
                } else {
                    [
                        theme.text_color.r,
                        theme.text_color.g,
                        theme.text_color.b,
                        255,
                    ]
                };
                let baseline = y + (ROW_H - font_px) * 0.5 + ascent * 0.88;
                font.draw_text(
                    &mut pixmap,
                    label,
                    bx + left_pad + 6.0,
                    baseline,
                    font_px,
                    text_rgb,
                );

                // Chevron arrow on right
                let ax = bx + body_w - 17.0;
                let ay = y + ROW_H * 0.5;
                let mut pb = PathBuilder::new();
                pb.move_to(ax - 2.5, ay - 4.0);
                pb.line_to(ax + 2.0, ay);
                pb.line_to(ax - 2.5, ay + 4.0);
                if let Some(chev) = pb.finish() {
                    let mut p = Paint::default();
                    p.set_color(Color::from_rgba8(
                        text_rgb[0],
                        text_rgb[1],
                        text_rgb[2],
                        210,
                    ));
                    p.anti_alias = true;
                    let stroke = Stroke {
                        width: 1.8,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Stroke::default()
                    };
                    pixmap.stroke_path(&chev, &p, &stroke, Transform::identity(), None);
                }

                rows.push(MenuRowRect {
                    entry_index: idx,
                    y_top: y as i32,
                    y_bottom: (y + ROW_H) as i32,
                    is_submenu: true,
                    is_separator: false,
                });
                y += ROW_H;
            }
        }
    }

    (
        UiSurface::from_tiny_skia_pixmap(&pixmap),
        MenuLayout {
            width: total_w,
            height: total_h,
            rows,
        },
    )
}

fn draw_checkbox(pixmap: &mut Pixmap, x: f32, y: f32, checked: bool, theme: &ThemeConfig) {
    let size = 14.0;
    if let Some(box_path) = rounded_rect_path(x, y, size, size, 4.0) {
        if checked {
            let mut fill = Paint::default();
            fill.set_color(Color::from_rgba8(
                theme.primary1.r,
                theme.primary1.g,
                theme.primary1.b,
                255,
            ));
            fill.anti_alias = true;
            pixmap.fill_path(
                &box_path,
                &fill,
                FillRule::Winding,
                Transform::identity(),
                None,
            );

            let mut ck = PathBuilder::new();
            ck.move_to(x + 3.2, y + 7.2);
            ck.line_to(x + 5.8, y + 10.0);
            ck.line_to(x + 10.8, y + 4.3);
            if let Some(cp) = ck.finish() {
                let mut stroke_p = Paint::default();
                stroke_p.set_color(Color::from_rgba8(255, 255, 255, 255));
                stroke_p.anti_alias = true;
                let stroke = Stroke {
                    width: 2.0,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&cp, &stroke_p, &stroke, Transform::identity(), None);
            }
        } else {
            let mut fill = Paint::default();
            fill.set_color(Color::from_rgba8(
                theme.list_bg.r,
                theme.list_bg.g,
                theme.list_bg.b,
                240,
            ));
            fill.anti_alias = true;
            pixmap.fill_path(
                &box_path,
                &fill,
                FillRule::Winding,
                Transform::identity(),
                None,
            );

            let mut border = Paint::default();
            border.set_color(Color::from_rgba8(
                theme.secondary1.r,
                theme.secondary1.g,
                theme.secondary1.b,
                255,
            ));
            border.anti_alias = true;
            let stroke = Stroke {
                width: 1.4,
                ..Stroke::default()
            };
            pixmap.stroke_path(&box_path, &border, &stroke, Transform::identity(), None);
        }
    }
}

fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let k = 0.552_284_8 * r;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

/// Displays the custom Asuna-styled layered popup menu with floating submenus and returns the
/// selected [`UiCommand`], or `None` if dismissed via Escape or clicking outside.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn track_themed_popup_menu(
    screen_pos: Point,
    work_area: Rect,
    model: &MenuModel,
    font: &FontRenderer,
    theme: &ThemeConfig,
) -> Option<UiCommand> {
    use std::sync::mpsc;
    use std::time::Duration;
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON, VK_RBUTTON,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetCursorPos, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
    };

    use crate::layered_window::{LayeredWindow, WindowRole};

    if model.entries.is_empty() {
        return None;
    }

    let (dummy_tx, _dummy_rx) = mpsc::channel();
    let mut main_win =
        LayeredWindow::create(WindowRole::SpeechBubble, dummy_tx.clone(), false).ok()?;
    let mut sub_win: Option<LayeredWindow> = None;

    let mut main_hover: Option<usize> = None;
    let mut sub_owner_idx: Option<usize> = None;
    let mut sub_hover: Option<usize> = None;

    let (mut main_surf, mut main_layout) =
        render_menu_surface(font, &model.entries, main_hover, theme);

    let main_x = screen_pos.x.clamp(
        work_area.x,
        (work_area.right() - main_layout.width as i32).max(work_area.x),
    );
    let main_y = if screen_pos.y + main_layout.height as i32 > work_area.bottom() {
        (screen_pos.y - main_layout.height as i32).max(work_area.y)
    } else {
        screen_pos.y.max(work_area.y)
    };
    let main_pos = Point::new(main_x, main_y);
    main_win
        .update_bgra(
            main_pos,
            main_surf.width,
            main_surf.height,
            &main_surf.premultiplied_bgra,
        )
        .ok()?;

    let mut sub_pos = Point::default();
    let mut sub_layout: Option<MenuLayout> = None;
    let mut prev_lbutton = (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000) != 0;
    let mut prev_rbutton = (unsafe { GetAsyncKeyState(VK_RBUTTON.0 as i32) } as u16 & 0x8000) != 0;

    // Wait briefly so the right-click release that opened the menu does not instantly close it.
    let mut armed = !prev_lbutton && !prev_rbutton;
    let mut msg = MSG::default();

    loop {
        while unsafe {
            PeekMessageW(
                &mut msg,
                windows::Win32::Foundation::HWND::default(),
                0,
                0,
                PM_REMOVE,
            )
        }
        .as_bool()
        {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        if (unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } as u16 & 0x8000) != 0 {
            return None;
        }

        let mut pt = POINT::default();
        let cursor = if unsafe { GetCursorPos(&mut pt) }.is_ok() {
            Point::new(pt.x, pt.y)
        } else {
            Point::new(-1, -1)
        };

        let main_rect = Rect::new(
            main_pos.x,
            main_pos.y,
            main_layout.width as i32,
            main_layout.height as i32,
        );
        let in_main = main_rect.contains(cursor);
        let in_sub = sub_layout.as_ref().is_some_and(|sl| {
            Rect::new(sub_pos.x, sub_pos.y, sl.width as i32, sl.height as i32).contains(cursor)
        });

        if in_sub {
            if let Some(ref sl) = sub_layout {
                let local = Point::new(cursor.x - sub_pos.x, cursor.y - sub_pos.y);
                let new_sh = sl.hit_test(local);
                if new_sh != sub_hover {
                    sub_hover = new_sh;
                    if let Some(owner_idx) = sub_owner_idx {
                        if let Some(MenuEntry::Submenu { items, .. }) = model.entries.get(owner_idx)
                        {
                            let (ss, sl_new) = render_menu_surface(font, items, sub_hover, theme);
                            sub_layout = Some(sl_new);
                            if let Some(ref mut sw) = sub_win {
                                let _ = sw.update_bgra(
                                    sub_pos,
                                    ss.width,
                                    ss.height,
                                    &ss.premultiplied_bgra,
                                );
                            }
                        }
                    }
                }
            }
        } else if in_main {
            let local = Point::new(cursor.x - main_pos.x, cursor.y - main_pos.y);
            let new_mh = main_layout.hit_test(local);
            if new_mh != main_hover {
                main_hover = new_mh;
                let (ms, ml) = render_menu_surface(font, &model.entries, main_hover, theme);
                main_surf = ms;
                main_layout = ml;
                let _ = main_win.update_bgra(
                    main_pos,
                    main_surf.width,
                    main_surf.height,
                    &main_surf.premultiplied_bgra,
                );

                // Open or close submenu depending on hovered row
                match main_hover.and_then(|i| model.entries.get(i)) {
                    Some(MenuEntry::Submenu { items, .. }) => {
                        let owner_idx = main_hover.unwrap_or(0);
                        if sub_owner_idx != Some(owner_idx) {
                            sub_owner_idx = Some(owner_idx);
                            sub_hover = None;
                            let (ss, sl) = render_menu_surface(font, items, None, theme);
                            let row_y = main_layout
                                .row_for_entry(owner_idx)
                                .map(|r| r.y_top)
                                .unwrap_or(0);
                            let mut sx = main_pos.x + main_layout.width as i32 - SHADOW_PAD as i32;
                            if sx + sl.width as i32 > work_area.right() {
                                sx = (main_pos.x - sl.width as i32 + SHADOW_PAD as i32)
                                    .max(work_area.x);
                            }
                            let mut sy = main_pos.y + row_y - PAD_Y as i32;
                            if sy + sl.height as i32 > work_area.bottom() {
                                sy = (work_area.bottom() - sl.height as i32).max(work_area.y);
                            }
                            sub_pos = Point::new(sx, sy);
                            if sub_win.is_none() {
                                sub_win = LayeredWindow::create(
                                    WindowRole::SpeechBubble,
                                    dummy_tx.clone(),
                                    false,
                                )
                                .ok();
                            }
                            if let Some(ref mut sw) = sub_win {
                                let _ = sw.update_bgra(
                                    sub_pos,
                                    ss.width,
                                    ss.height,
                                    &ss.premultiplied_bgra,
                                );
                            }
                            sub_layout = Some(sl);
                        }
                    }
                    _ => {
                        sub_owner_idx = None;
                        sub_hover = None;
                        sub_layout = None;
                        if let Some(ref mut sw) = sub_win {
                            sw.hide();
                        }
                    }
                }
            }
        }

        let lbutton = (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000) != 0;
        let rbutton = (unsafe { GetAsyncKeyState(VK_RBUTTON.0 as i32) } as u16 & 0x8000) != 0;
        if !armed && !lbutton && !rbutton {
            armed = true;
        }

        let l_clicked = armed && lbutton && !prev_lbutton;
        let r_clicked = armed && rbutton && !prev_rbutton;
        prev_lbutton = lbutton;
        prev_rbutton = rbutton;

        if l_clicked {
            if in_sub {
                if let (Some(owner_idx), Some(sidx)) = (sub_owner_idx, sub_hover) {
                    if let Some(MenuEntry::Submenu { items, .. }) = model.entries.get(owner_idx) {
                        if let Some(MenuEntry::Item { command, .. }) = items.get(sidx) {
                            return Some(command.clone());
                        }
                    }
                }
            } else if in_main {
                if let Some(midx) = main_hover {
                    if let Some(MenuEntry::Item { command, .. }) = model.entries.get(midx) {
                        return Some(command.clone());
                    }
                }
            } else {
                return None;
            }
        } else if r_clicked && !in_main && !in_sub {
            return None;
        }

        std::thread::sleep(Duration::from_millis(12));
    }
}

#[cfg(not(windows))]
pub fn track_themed_popup_menu(
    _screen_pos: Point,
    _work_area: Rect,
    _model: &MenuModel,
    _font: &FontRenderer,
    _theme: &ThemeConfig,
) -> Option<UiCommand> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::build_context_menu;
    use asuna_core::{AiMessages, ShimejiSettings};

    #[test]
    fn themed_menu_renders_premultiplied_bgra_and_hit_tests_rows() {
        let msgs = AiMessages::default();
        let settings = ShimejiSettings::default();
        let model = build_context_menu(
            &msgs,
            &["StandUp", "PlayGame"],
            &settings,
            false,
            false,
            false,
            None,
        );
        let font = FontRenderer::fallback_only();
        let theme = ThemeConfig::default();

        let (surf, layout) = render_menu_surface(&font, &model.entries, Some(0), &theme);
        assert!(surf.width >= MIN_MENU_W as u32);
        assert!(surf.height > 120);
        assert_eq!(
            surf.premultiplied_bgra.len(),
            (surf.width as usize) * (surf.height as usize) * 4
        );
        for px in surf.premultiplied_bgra.chunks_exact(4) {
            let [b, g, r, a] = [px[0], px[1], px[2], px[3]];
            assert!(b <= a && g <= a && r <= a);
        }
        assert_eq!(layout.hit_test(Point::new(25, 20)), Some(0));
        assert_eq!(layout.hit_test(Point::new(0, 0)), None);
    }
}
