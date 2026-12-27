//! Pure-Rust anti-aliased renderer for `SpeechBubble` and `StickyNoteOverlay`.
//!
//! Uses `tiny-skia` for smooth vector shapes and `ab_glyph` for anti-aliased TrueType text,
//! producing premultiplied BGRA8 surfaces ready for Win32 `UpdateLayeredWindow`.

use std::fs;
use std::path::Path;

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use asuna_core::{Rect, ThemeConfig};
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform,
};

/// Premultiplied BGRA8 pixel surface ready for `UpdateLayeredWindow` (`AC_SRC_ALPHA`).
#[derive(Debug, Clone)]
pub struct UiSurface {
    pub width: u32,
    pub height: u32,
    pub premultiplied_bgra: Vec<u8>,
}

impl UiSurface {
    /// Converts `tiny-skia`'s premultiplied RGBA8 pixmap directly to premultiplied BGRA8.
    pub fn from_tiny_skia_pixmap(pixmap: &Pixmap) -> Self {
        let src = pixmap.data();
        let mut premultiplied_bgra = Vec::with_capacity(src.len());
        for px in src.chunks_exact(4) {
            // Swap R and B while keeping premultiplied A intact.
            premultiplied_bgra.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
        Self {
            width: pixmap.width(),
            height: pixmap.height(),
            premultiplied_bgra,
        }
    }
}

/// Optional TrueType font renderer with safe fixed-width fallback for headless environments.
pub struct FontRenderer {
    font: Option<FontVec>,
}

impl Default for FontRenderer {
    fn default() -> Self {
        Self::load_system_bold()
    }
}

impl FontRenderer {
    /// Loads a crisp system bold font (Segoe UI Bold / Arial Bold fallback).
    pub fn load_system_bold() -> Self {
        let candidates = [
            r"C:\Windows\Fonts\segoeuib.ttf",
            r"C:\Windows\Fonts\segoeui.ttf",
            r"C:\Windows\Fonts\arialbd.ttf",
            r"C:\Windows\Fonts\arial.ttf",
        ];
        for path in candidates {
            let p = Path::new(path);
            if p.is_file() {
                if let Ok(bytes) = fs::read(p) {
                    if let Ok(font) = FontVec::try_from_vec(bytes) {
                        return Self { font: Some(font) };
                    }
                }
            }
        }
        Self { font: None }
    }

    /// Creates a fallback renderer without a font file (useful for tests).
    pub fn fallback_only() -> Self {
        Self { font: None }
    }

    /// Measures single-line text width in pixels at `px_size`.
    pub fn measure_width(&self, text: &str, px_size: f32) -> f32 {
        let Some(ref font) = self.font else {
            return text.chars().count() as f32 * (px_size * 0.56);
        };
        let scaled = font.as_scaled(PxScale::from(px_size));
        let mut width = 0.0_f32;
        let mut prev = None;
        for ch in text.chars() {
            let id = scaled.glyph_id(ch);
            if let Some(p) = prev {
                width += scaled.kern(p, id);
            }
            width += scaled.h_advance(id);
            prev = Some(id);
        }
        width
    }

    /// Returns the line height in pixels at `px_size`.
    pub fn line_height(&self, px_size: f32) -> i32 {
        let Some(ref font) = self.font else {
            return (px_size * 1.28).ceil() as i32;
        };
        let scaled = font.as_scaled(PxScale::from(px_size));
        (scaled.ascent() - scaled.descent() + scaled.line_gap())
            .ceil()
            .max(12.0) as i32
    }

    /// Returns the font ascent in pixels at `px_size`.
    pub fn ascent(&self, px_size: f32) -> f32 {
        let Some(ref font) = self.font else {
            return px_size * 0.85;
        };
        font.as_scaled(PxScale::from(px_size)).ascent()
    }

    /// Draws anti-aliased text onto a premultiplied RGBA8 `tiny-skia` pixmap.
    pub fn draw_text(
        &self,
        pixmap: &mut Pixmap,
        text: &str,
        start_x: f32,
        baseline_y: f32,
        px_size: f32,
        color: [u8; 4],
    ) {
        let Some(ref font) = self.font else {
            return;
        };
        let scaled = font.as_scaled(PxScale::from(px_size));
        let pw = pixmap.width() as i32;
        let ph = pixmap.height() as i32;
        let data = pixmap.data_mut();

        let mut caret_x = start_x;
        let mut prev = None;
        for ch in text.chars() {
            let id = scaled.glyph_id(ch);
            if let Some(p) = prev {
                caret_x += scaled.kern(p, id);
            }
            let glyph = id.with_scale_and_position(
                PxScale::from(px_size),
                ab_glyph::point(caret_x, baseline_y),
            );
            if let Some(outlined) = font.outline_glyph(glyph) {
                let bounds = outlined.px_bounds();
                outlined.draw(|gx, gy, coverage| {
                    let x = bounds.min.x as i32 + gx as i32;
                    let y = bounds.min.y as i32 + gy as i32;
                    if x < 0 || y < 0 || x >= pw || y >= ph {
                        return;
                    }
                    let src_a = ((color[3] as f32 / 255.0) * coverage).clamp(0.0, 1.0);
                    if src_a <= 0.001 {
                        return;
                    }
                    let idx = ((y as usize) * (pw as usize) + (x as usize)) * 4;
                    let inv = 1.0 - src_a;
                    let dst_r = data[idx] as f32 / 255.0;
                    let dst_g = data[idx + 1] as f32 / 255.0;
                    let dst_b = data[idx + 2] as f32 / 255.0;
                    let dst_a = data[idx + 3] as f32 / 255.0;

                    let sr = (color[0] as f32 / 255.0) * src_a;
                    let sg = (color[1] as f32 / 255.0) * src_a;
                    let sb = (color[2] as f32 / 255.0) * src_a;

                    let out_a = (src_a + dst_a * inv).clamp(0.0, 1.0);
                    let out_r = (sr + dst_r * inv).min(out_a);
                    let out_g = (sg + dst_g * inv).min(out_a);
                    let out_b = (sb + dst_b * inv).min(out_a);

                    data[idx] = (out_r * 255.0).round() as u8;
                    data[idx + 1] = (out_g * 255.0).round() as u8;
                    data[idx + 2] = (out_b * 255.0).round() as u8;
                    data[idx + 3] = (out_a * 255.0).round() as u8;
                });
            }
            caret_x += scaled.h_advance(id);
            prev = Some(id);
        }
    }
}

/// Wraps text to fit `max_width`, splitting long unbroken tokens character-by-character.
pub fn wrap_text<F: Fn(&str) -> f32>(text: &str, max_width: f32, measure: F) -> Vec<String> {
    let clean = text.replace('\r', "").replace('\n', " ");
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let mut lines = Vec::new();
    let mut cur = String::new();

    for word in trimmed.split_whitespace() {
        if measure(word) > max_width {
            if !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
            }
            let mut chunk = String::new();
            for ch in word.chars() {
                let mut test = chunk.clone();
                test.push(ch);
                if !chunk.is_empty() && measure(&test) > max_width {
                    lines.push(std::mem::take(&mut chunk));
                }
                chunk.push(ch);
            }
            if !chunk.is_empty() {
                cur = chunk;
            }
            continue;
        }

        let test = if cur.is_empty() {
            word.to_string()
        } else {
            format!("{cur} {word}")
        };
        if cur.is_empty() || measure(&test) <= max_width {
            cur = test;
        } else {
            lines.push(std::mem::take(&mut cur));
            cur = word.to_string();
        }
    }

    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

/// Dimensions of a rendered speech bubble.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BubbleMetrics {
    pub width: u32,
    pub height: u32,
}

/// Renders an anti-aliased speech bubble matching the default Asuna palette.
pub fn render_speech_bubble(
    font: &FontRenderer,
    text: &str,
    tail_above: bool,
    tail_offset_x: i32,
) -> (UiSurface, BubbleMetrics) {
    render_speech_bubble_themed(
        font,
        text,
        tail_above,
        tail_offset_x,
        &ThemeConfig::default(),
    )
}

/// Renders an anti-aliased speech bubble styled with `theme`.
pub fn render_speech_bubble_themed(
    font: &FontRenderer,
    text: &str,
    tail_above: bool,
    tail_offset_x: i32,
    theme: &ThemeConfig,
) -> (UiSurface, BubbleMetrics) {
    const MAX_TEXT_W: f32 = 240.0;
    const FONT_PX: f32 = 14.0;
    const PAD_X: i32 = 14;
    const PAD_Y: i32 = 10;
    const TAIL_H: i32 = 10;
    let radius: f32 = theme.corner_radius.clamp(4.0, 18.0);
    let bg_c = Color::from_rgba8(theme.bubble_bg.r, theme.bubble_bg.g, theme.bubble_bg.b, 248);
    let border_c = Color::from_rgba8(
        theme.bubble_border.r,
        theme.bubble_border.g,
        theme.bubble_border.b,
        240,
    );
    let text_c = [
        theme.bubble_text.r,
        theme.bubble_text.g,
        theme.bubble_text.b,
        255,
    ];

    let lines = wrap_text(text, MAX_TEXT_W, |s| font.measure_width(s, FONT_PX));
    let lines = if lines.is_empty() {
        vec![text.trim().to_string()]
    } else {
        lines
    };
    let line_h = font.line_height(FONT_PX);
    let max_line_w = lines
        .iter()
        .map(|l| font.measure_width(l, FONT_PX).ceil() as i32)
        .max()
        .unwrap_or(40)
        .max(40);

    let width = (max_line_w + PAD_X * 2 + 6) as u32;
    let height = ((lines.len() as i32) * line_h + PAD_Y * 2 + TAIL_H + 6) as u32;

    let mut pixmap = Pixmap::new(width.max(1), height.max(1)).unwrap_or_else(|| {
        // Safe 1x1 fallback is impossible to fail for constant 1x1.
        Pixmap::new(1, 1).unwrap_or_else(|| unreachable!())
    });

    let body_w = (width as f32) - 5.0;
    let body_y = if tail_above { (TAIL_H + 1) as f32 } else { 2.0 };
    let body_h = (height as f32) - (TAIL_H as f32) - 6.0;
    let tx = (tail_offset_x.clamp(18, (width as i32 - 18).max(18))) as f32;

    // Soft drop shadow
    if let Some(shadow_path) = build_rounded_rect(3.0, body_y + 3.0, body_w, body_h, radius) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(
            theme.bubble_border.r,
            theme.bubble_border.g,
            theme.bubble_border.b,
            44,
        ));
        paint.anti_alias = true;
        pixmap.fill_path(
            &shadow_path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    // Bubble fill
    let body_path = build_rounded_rect(1.0, body_y, body_w, body_h, radius);
    if let Some(ref path) = body_path {
        let mut paint = Paint::default();
        paint.set_color(bg_c);
        paint.anti_alias = true;
        pixmap.fill_path(path, &paint, FillRule::Winding, Transform::identity(), None);
    }

    // Tail fill
    let mut tb = PathBuilder::new();
    if tail_above {
        tb.move_to(tx - 7.0, body_y + 1.0);
        tb.line_to(tx, 1.0);
        tb.line_to(tx + 7.0, body_y + 1.0);
    } else {
        let base = body_y + body_h - 1.0;
        tb.move_to(tx - 7.0, base);
        tb.line_to(tx, base + TAIL_H as f32);
        tb.line_to(tx + 7.0, base);
    }
    tb.close();
    if let Some(tail_path) = tb.finish() {
        let mut paint = Paint::default();
        paint.set_color(bg_c);
        paint.anti_alias = true;
        pixmap.fill_path(
            &tail_path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    // Border outline
    let stroke = Stroke {
        width: 2.0,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    let mut border_paint = Paint::default();
    border_paint.set_color(border_c);
    border_paint.anti_alias = true;

    if let Some(ref path) = body_path {
        pixmap.stroke_path(path, &border_paint, &stroke, Transform::identity(), None);
    }

    // Cover seam where tail joins body, then stroke the outer tail edges
    let mut seam_pb = PathBuilder::new();
    if tail_above {
        seam_pb.push_rect(
            tiny_skia::Rect::from_xywh(tx - 6.0, body_y - 1.5, 12.0, 4.0)
                .unwrap_or_else(|| unreachable!()),
        );
    } else {
        let base = body_y + body_h - 2.0;
        seam_pb.push_rect(
            tiny_skia::Rect::from_xywh(tx - 6.0, base, 12.0, 4.0).unwrap_or_else(|| unreachable!()),
        );
    }
    if let Some(seam_path) = seam_pb.finish() {
        let mut bg = Paint::default();
        bg.set_color(bg_c);
        pixmap.fill_path(
            &seam_path,
            &bg,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    let mut edge_pb = PathBuilder::new();
    if tail_above {
        edge_pb.move_to(tx - 7.0, body_y);
        edge_pb.line_to(tx, 1.0);
        edge_pb.line_to(tx + 7.0, body_y);
    } else {
        let base = body_y + body_h - 1.0;
        edge_pb.move_to(tx - 7.0, base);
        edge_pb.line_to(tx, base + TAIL_H as f32);
        edge_pb.line_to(tx + 7.0, base);
    }
    if let Some(edge_path) = edge_pb.finish() {
        pixmap.stroke_path(
            &edge_path,
            &border_paint,
            &stroke,
            Transform::identity(),
            None,
        );
    }

    // Wrapped text
    let ascent = font.ascent(FONT_PX);
    let mut ty = body_y + PAD_Y as f32 + ascent;
    for line in &lines {
        font.draw_text(&mut pixmap, line, (PAD_X + 1) as f32, ty, FONT_PX, text_c);
        ty += line_h as f32;
    }

    (
        UiSurface::from_tiny_skia_pixmap(&pixmap),
        BubbleMetrics { width, height },
    )
}

/// Dimensions and close-button hit box of a rendered sticky note.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StickyNoteMetrics {
    pub width: u32,
    pub height: u32,
    pub close_bounds: Rect,
}

/// Renders an anti-aliased yellow sticky note with folded corner, tape strip, and close `'×'`.
pub fn render_sticky_note(font: &FontRenderer, text: &str) -> (UiSurface, StickyNoteMetrics) {
    const MAX_TEXT_W: f32 = 165.0;
    const FONT_PX: f32 = 12.5;
    const PAD_X: i32 = 12;
    const PAD_TOP: i32 = 18;
    const PAD_BOTTOM: i32 = 12;
    const CLOSE_SIZE: i32 = 16;
    const FOLD: f32 = 12.0;

    let lines = wrap_text(text, MAX_TEXT_W, |s| font.measure_width(s, FONT_PX));
    let line_h = font.line_height(FONT_PX);
    let max_w = lines
        .iter()
        .map(|l| font.measure_width(l, FONT_PX).ceil() as i32)
        .max()
        .unwrap_or(86)
        .max(86);

    let width = ((MAX_TEXT_W as i32 + PAD_X * 2 + 12).min(max_w + PAD_X * 2 + 12)).max(96) as u32;
    let height = (((lines.len() as i32) * line_h + PAD_TOP + PAD_BOTTOM + 8).max(58)) as u32;
    let close_bounds = Rect::new(width as i32 - CLOSE_SIZE - 8, 5, CLOSE_SIZE, CLOSE_SIZE);

    let mut pixmap = Pixmap::new(width.max(1), height.max(1)).unwrap_or_else(|| unreachable!());

    let w = (width as f32) - 5.0;
    let h = (height as f32) - 5.0;

    // Soft drop shadow
    if let Some(shadow) = build_rounded_rect(4.0, 5.0, w, h, 4.0) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(74, 46, 36, 52));
        paint.anti_alias = true;
        pixmap.fill_path(
            &shadow,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    // Yellow sticky body polygon with folded corner
    let mut pb = PathBuilder::new();
    pb.move_to(1.0, 2.0);
    pb.line_to(w, 2.0);
    pb.line_to(w, h - FOLD);
    pb.line_to(w - FOLD, h);
    pb.line_to(1.0, h);
    pb.close();
    let body_path = pb.finish();

    if let Some(ref path) = body_path {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(255, 246, 168, 252));
        paint.anti_alias = true;
        pixmap.fill_path(path, &paint, FillRule::Winding, Transform::identity(), None);
    }

    // Top tape strip
    if let Some(tape_rect) = tiny_skia::Rect::from_xywh(2.0, 3.0, (w - 3.0).max(1.0), 12.0) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(242, 220, 109, 235));
        pixmap.fill_rect(tape_rect, &paint, Transform::identity(), None);
    }

    // Folded corner flap
    let mut fb = PathBuilder::new();
    fb.move_to(w - FOLD, h);
    fb.line_to(w - FOLD, h - FOLD);
    fb.line_to(w, h - FOLD);
    fb.close();
    let flap_path = fb.finish();
    if let Some(ref path) = flap_path {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(228, 206, 118, 255));
        paint.anti_alias = true;
        pixmap.fill_path(path, &paint, FillRule::Winding, Transform::identity(), None);
    }

    // Border outline
    let border_stroke = Stroke {
        width: 1.8,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    let mut border_paint = Paint::default();
    border_paint.set_color(Color::from_rgba8(74, 46, 36, 230));
    border_paint.anti_alias = true;
    if let Some(ref path) = body_path {
        pixmap.stroke_path(
            path,
            &border_paint,
            &border_stroke,
            Transform::identity(),
            None,
        );
    }
    if let Some(ref path) = flap_path {
        pixmap.stroke_path(
            path,
            &border_paint,
            &border_stroke,
            Transform::identity(),
            None,
        );
    }

    // Close 'x' button
    let cx = (close_bounds.x + 5) as f32;
    let cy = (close_bounds.y + 4) as f32;
    let mut xb = PathBuilder::new();
    xb.move_to(cx, cy);
    xb.line_to(cx + 6.0, cy + 6.0);
    xb.move_to(cx + 6.0, cy);
    xb.line_to(cx, cy + 6.0);
    if let Some(x_path) = xb.finish() {
        let mut x_paint = Paint::default();
        x_paint.set_color(Color::from_rgba8(138, 72, 54, 220));
        x_paint.anti_alias = true;
        let x_stroke = Stroke {
            width: 1.6,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&x_path, &x_paint, &x_stroke, Transform::identity(), None);
    }

    // Wrapped reminder text
    let ascent = font.ascent(FONT_PX);
    let mut ty = PAD_TOP as f32 + ascent;
    for line in &lines {
        font.draw_text(
            &mut pixmap,
            line,
            PAD_X as f32,
            ty,
            FONT_PX,
            [62, 42, 28, 255],
        );
        ty += line_h as f32;
    }

    (
        UiSurface::from_tiny_skia_pixmap(&pixmap),
        StickyNoteMetrics {
            width,
            height,
            close_bounds,
        },
    )
}

fn build_rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_premultiplied_bgra(surface: &UiSurface) {
        assert_eq!(
            surface.premultiplied_bgra.len(),
            (surface.width * surface.height * 4) as usize
        );
        for px in surface.premultiplied_bgra.chunks_exact(4) {
            let [b, g, r, a] = [px[0], px[1], px[2], px[3]];
            assert!(
                b <= a && g <= a && r <= a,
                "premultiplied BGRA violated: {px:?}"
            );
        }
    }

    #[test]
    fn wrap_text_splits_giant_unbroken_token() {
        let giant = "A".repeat(60);
        let lines = wrap_text(&giant, 100.0, |s| s.chars().count() as f32 * 7.0);
        assert!(lines.len() >= 4, "expected giant token wrapped: {lines:?}");
        for l in &lines {
            assert!(l.chars().count() as f32 * 7.0 <= 100.0);
        }
    }

    #[test]
    fn speech_bubble_renders_both_tail_orientations_premultiplied() {
        let font = FontRenderer::load_system_bold();
        for tail_above in [false, true] {
            let (surf, metrics) = render_speech_bubble(
                &font,
                "Olá! Teste de balão anti-aliased em Rust!",
                tail_above,
                80,
            );
            assert!(metrics.width >= 60 && metrics.height >= 40);
            assert_premultiplied_bgra(&surf);
        }
    }

    #[test]
    fn sticky_note_renders_valid_close_bounds_and_premultiplied() {
        let font = FontRenderer::load_system_bold();
        let (surf, metrics) = render_sticky_note(&font, "Revisar PR #42 antes do deploy às 18:00!");
        assert!(metrics.width >= 96 && metrics.height >= 58);
        assert!(metrics.close_bounds.width > 0 && metrics.close_bounds.height > 0);
        assert!(metrics.close_bounds.right() <= metrics.width as i32);
        assert!(metrics.close_bounds.bottom() <= metrics.height as i32);
        assert_premultiplied_bgra(&surf);
    }
}
