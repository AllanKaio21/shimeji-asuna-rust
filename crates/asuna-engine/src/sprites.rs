//! Sprite loader, premultiplied-BGRA converter, horizontal flipper, grid slicer, and cache.
//!
//! Mirrors `SpriteImageUtils.java` and `MoodSpriteBehavior.sliceGrid`, storing frames
//! directly in Win32 `UpdateLayeredWindow` (`AC_SRC_ALPHA`) premultiplied BGRA byte order.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use asuna_core::{Point, ScalingFilter};
use image::imageops::{resize, FilterType};
use image::{GenericImageView, RgbaImage};

/// Alpha values below this threshold are zeroed to eliminate transparent fringe noise.
pub const ALPHA_CUTOFF: u8 = 16;

/// Premultiplied BGRA frame ready for Win32 `UpdateLayeredWindow` blitting.
#[derive(Debug, Clone)]
pub struct MascotFrame {
    pub width: u32,
    pub height: u32,
    pub anchor: Point,
    pub premultiplied_bgra: Vec<u8>,
}

impl MascotFrame {
    /// Returns `[B, G, R, A]` at `(x, y)`, or `[0, 0, 0, 0]` if out of bounds.
    pub fn pixel_bgra(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.width || y >= self.height {
            return [0, 0, 0, 0];
        }
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        [
            self.premultiplied_bgra[idx],
            self.premultiplied_bgra[idx + 1],
            self.premultiplied_bgra[idx + 2],
            self.premultiplied_bgra[idx + 3],
        ]
    }

    /// Returns `true` when `(x, y)` lies inside the frame and has non-trivial opacity.
    pub fn is_opaque_at(&self, x: i32, y: i32) -> bool {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return false;
        }
        self.pixel_bgra(x as u32, y as u32)[3] >= ALPHA_CUTOFF
    }

    /// Returns the top-left screen position when this frame's anchor sits at `world_anchor`.
    pub fn top_left_for_anchor(&self, world_anchor: Point) -> Point {
        Point::new(
            world_anchor.x - self.anchor.x,
            world_anchor.y - self.anchor.y,
        )
    }
}

/// Normal (left-facing) and horizontally flipped (right-facing) mascot frames.
#[derive(Debug, Clone)]
pub struct ImagePair {
    pub left: Arc<MascotFrame>,
    pub right: Arc<MascotFrame>,
}

impl ImagePair {
    /// Selects the frame corresponding to `look_right`.
    pub fn frame(&self, look_right: bool) -> Arc<MascotFrame> {
        if look_right {
            Arc::clone(&self.right)
        } else {
            Arc::clone(&self.left)
        }
    }
}

/// Converts standard RGBA8 pixels into premultiplied BGRA8, clearing low-alpha fringe.
pub fn premultiply_rgba_to_bgra(rgba: &RgbaImage) -> Vec<u8> {
    let (w, h) = rgba.dimensions();
    let mut out = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for px in rgba.pixels() {
        let [r, g, b, a] = px.0;
        if a < ALPHA_CUTOFF {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            let a_u16 = a as u16;
            let pr = (((r as u16) * a_u16 + 127) / 255) as u8;
            let pg = (((g as u16) * a_u16 + 127) / 255) as u8;
            let pb = (((b as u16) * a_u16 + 127) / 255) as u8;
            out.extend_from_slice(&[pb, pg, pr, a]);
        }
    }
    out
}

/// Horizontally flips a BGRA8 pixel buffer.
pub fn flip_horizontal_bgra(bgra: &[u8], width: u32, height: u32) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        let row_start = y * w * 4;
        for x in 0..w {
            let src_idx = row_start + x * 4;
            let dst_idx = row_start + (w - 1 - x) * 4;
            if src_idx + 4 <= bgra.len() {
                out[dst_idx..dst_idx + 4].copy_from_slice(&bgra[src_idx..src_idx + 4]);
            }
        }
    }
    out
}

/// Creates a premultiplied [`ImagePair`] anchored at `anchor` for left-facing rendering.
pub fn create_image_pair(rgba: &RgbaImage, anchor: Point) -> ImagePair {
    let (width, height) = rgba.dimensions();
    let left_bgra = premultiply_rgba_to_bgra(rgba);
    let right_bgra = flip_horizontal_bgra(&left_bgra, width, height);
    let right_anchor = Point::new((width as i32) - anchor.x, anchor.y);
    ImagePair {
        left: Arc::new(MascotFrame {
            width,
            height,
            anchor,
            premultiplied_bgra: left_bgra,
        }),
        right: Arc::new(MascotFrame {
            width,
            height,
            anchor: right_anchor,
            premultiplied_bgra: right_bgra,
        }),
    }
}

/// Slices a row-major grid sprite sheet into `cols * rows` RGBA sub-images.
pub fn slice_grid(sheet: &RgbaImage, cols: u32, rows: u32) -> Vec<RgbaImage> {
    if cols == 0 || rows == 0 {
        return Vec::new();
    }
    let (sw, sh) = sheet.dimensions();
    let cell_w = sw / cols;
    let cell_h = sh / rows;
    if cell_w == 0 || cell_h == 0 {
        return Vec::new();
    }

    let mut cells = Vec::with_capacity((cols * rows) as usize);
    for r in 0..rows {
        for c in 0..cols {
            let sub = sheet
                .view(c * cell_w, r * cell_h, cell_w, cell_h)
                .to_image();
            cells.push(sub);
        }
    }
    cells
}

/// Loads a grid sprite sheet from disk and slices it into bottom-center-anchored [`ImagePair`]s.
///
/// Returns an empty `Vec` cleanly if the file is missing or unreadable.
pub fn load_sprite_sheet_grid(path: &Path, cols: u32, rows: u32) -> Vec<ImagePair> {
    if !path.is_file() {
        return Vec::new();
    }
    let Ok(dyn_img) = image::open(path) else {
        tracing::debug!("Failed to decode sprite sheet: {}", path.display());
        return Vec::new();
    };
    let rgba = dyn_img.to_rgba8();
    let cells = slice_grid(&rgba, cols, rows);
    if cells.len() < (cols * rows) as usize {
        return Vec::new();
    }
    cells
        .iter()
        .map(|cell| {
            let anchor = Point::new((cell.width() / 2) as i32, cell.height() as i32);
            create_image_pair(cell, anchor)
        })
        .collect()
}

/// Finds and numerically sorts `{prefix}<digits>.png` files across candidate directories.
pub fn find_numbered_sprite_files(candidate_dirs: &[PathBuf], prefix: &str) -> Vec<PathBuf> {
    let prefix_lower = prefix.to_ascii_lowercase();
    for dir in candidate_dirs {
        if !dir.is_dir() {
            continue;
        }
        let Ok(read_dir) = fs::read_dir(dir) else {
            continue;
        };
        let mut matches: Vec<(u32, PathBuf)> = Vec::new();
        for entry in read_dir.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if let Some(idx) = parse_numbered_png_index(name, &prefix_lower) {
                matches.push((idx, path));
            }
        }
        if !matches.is_empty() {
            matches.sort_by_key(|(idx, _)| *idx);
            return matches.into_iter().map(|(_, p)| p).collect();
        }
    }
    Vec::new()
}

fn parse_numbered_png_index(filename: &str, prefix_lower: &str) -> Option<u32> {
    let lower = filename.to_ascii_lowercase();
    let rest = lower.strip_prefix(prefix_lower)?;
    let digits = rest.strip_suffix(".png")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u32>().ok()
}

/// Loads numbered PNG sprites (`{prefix}1.png`, `{prefix}2.png`, ...) as [`ImagePair`]s.
pub fn load_numbered_sprites(candidate_dirs: &[PathBuf], prefix: &str) -> Vec<ImagePair> {
    let files = find_numbered_sprite_files(candidate_dirs, prefix);
    if files.is_empty() {
        return Vec::new();
    }
    let mut pairs = Vec::with_capacity(files.len());
    for file in files {
        match image::open(&file) {
            Ok(dyn_img) => {
                let rgba = dyn_img.to_rgba8();
                let anchor = Point::new((rgba.width() / 2) as i32, rgba.height() as i32);
                pairs.push(create_image_pair(&rgba, anchor));
            }
            Err(err) => {
                tracing::debug!("Ignoring invalid sprite {}: {err}", file.display());
            }
        }
    }
    pairs
}

/// Scales an RGBA frame and its anchor according to `scale` and `filter`.
pub fn scale_rgba_and_anchor(
    rgba: &RgbaImage,
    anchor: Point,
    scale: f32,
    filter: ScalingFilter,
) -> (RgbaImage, Point) {
    let s = scale.clamp(0.5, 4.0);
    if (s - 1.0).abs() < 0.01 {
        return (rgba.clone(), anchor);
    }
    let nw = ((rgba.width() as f32) * s).round().max(1.0) as u32;
    let nh = ((rgba.height() as f32) * s).round().max(1.0) as u32;
    let ftype = match filter {
        ScalingFilter::Nearest => FilterType::Nearest,
        ScalingFilter::Bicubic => FilterType::CatmullRom,
        ScalingFilter::Hqx => FilterType::Lanczos3,
    };
    let scaled = resize(rgba, nw, nh, ftype);
    let new_anchor = Point::new(
        ((anchor.x as f32) * s).round() as i32,
        ((anchor.y as f32) * s).round() as i32,
    );
    (scaled, new_anchor)
}

/// Cached loader for individual pose PNGs, grid sprite sheets, and numbered sequences.
#[derive(Debug, Clone)]
pub struct SpriteCache {
    image_root: PathBuf,
    scale: f32,
    filter: ScalingFilter,
    singles: HashMap<(String, Point), ImagePair>,
    sheets: HashMap<(PathBuf, u32, u32), Vec<ImagePair>>,
    sequences: HashMap<(PathBuf, String), Vec<ImagePair>>,
}

impl SpriteCache {
    /// Creates a new cache rooted at `image_root` (e.g. `img/Asuna`).
    pub fn new(image_root: PathBuf) -> Self {
        Self {
            image_root,
            scale: 1.0,
            filter: ScalingFilter::Nearest,
            singles: HashMap::new(),
            sheets: HashMap::new(),
            sequences: HashMap::new(),
        }
    }

    /// Updates sprite scaling factor and resampling filter. Clears caches and returns `true`
    /// when either value changed meaningfully.
    pub fn set_scaling(&mut self, scale: f32, filter: ScalingFilter) -> bool {
        let clamped = scale.clamp(0.5, 4.0);
        if (self.scale - clamped).abs() < 0.01 && self.filter == filter {
            return false;
        }
        self.scale = clamped;
        self.filter = filter;
        self.singles.clear();
        self.sheets.clear();
        self.sequences.clear();
        true
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn filter(&self) -> ScalingFilter {
        self.filter
    }

    /// Returns the configured image root directory.
    pub fn image_root(&self) -> &Path {
        &self.image_root
    }

    /// Loads and caches a pose sprite relative to `image_root` (leading `/` is stripped).
    pub fn get_pose_sprite(&mut self, rel_image: &str, anchor: Point) -> Option<ImagePair> {
        let cleaned = rel_image.trim().trim_start_matches(['/', '\\']);
        if cleaned.is_empty() {
            return None;
        }
        let key = (cleaned.to_ascii_lowercase(), anchor);
        if let Some(pair) = self.singles.get(&key) {
            return Some(pair.clone());
        }
        let path = self.image_root.join(cleaned);
        if !path.is_file() {
            tracing::debug!("Missing pose sprite: {}", path.display());
            return None;
        }
        let dyn_img = image::open(&path).ok()?;
        let (rgba, scaled_anchor) =
            scale_rgba_and_anchor(&dyn_img.to_rgba8(), anchor, self.scale, self.filter);
        let pair = create_image_pair(&rgba, scaled_anchor);
        self.singles.insert(key, pair.clone());
        Some(pair)
    }

    /// Loads and caches a grid sprite sheet from `path`.
    pub fn get_sheet(&mut self, path: &Path, cols: u32, rows: u32) -> Vec<ImagePair> {
        let key = (path.to_path_buf(), cols, rows);
        if let Some(cached) = self.sheets.get(&key) {
            return cached.clone();
        }
        let loaded = if (self.scale - 1.0).abs() < 0.01 {
            load_sprite_sheet_grid(path, cols, rows)
        } else if !path.is_file() {
            Vec::new()
        } else if let Ok(dyn_img) = image::open(path) {
            let cells = slice_grid(&dyn_img.to_rgba8(), cols, rows);
            if cells.len() < (cols * rows) as usize {
                Vec::new()
            } else {
                cells
                    .iter()
                    .map(|cell| {
                        let anchor = Point::new((cell.width() / 2) as i32, cell.height() as i32);
                        let (scaled, sa) =
                            scale_rgba_and_anchor(cell, anchor, self.scale, self.filter);
                        create_image_pair(&scaled, sa)
                    })
                    .collect()
            }
        } else {
            Vec::new()
        };
        if !loaded.is_empty() {
            self.sheets.insert(key, loaded.clone());
        }
        loaded
    }

    /// Loads and caches `eat1.png..eatN.png`.
    pub fn get_eat_sprites(&mut self, configured_dir: Option<&Path>) -> Vec<ImagePair> {
        self.get_sequence(configured_dir, "eat")
    }

    /// Loads and caches `eat_open_1.png..eat_open_N.png`.
    pub fn get_eat_open_sprites(&mut self, configured_dir: Option<&Path>) -> Vec<ImagePair> {
        self.get_sequence(configured_dir, "eat_open_")
    }

    fn get_sequence(&mut self, configured_dir: Option<&Path>, prefix: &str) -> Vec<ImagePair> {
        let mut candidates = Vec::new();
        if let Some(dir) = configured_dir {
            candidates.push(dir.to_path_buf());
        }
        candidates.push(self.image_root.join("eat"));
        candidates.push(self.image_root.clone());

        let files = find_numbered_sprite_files(&candidates, prefix);
        let Some(first_parent) = files.first().and_then(|p| p.parent()) else {
            return Vec::new();
        };
        let key = (first_parent.to_path_buf(), prefix.to_ascii_lowercase());
        if let Some(cached) = self.sequences.get(&key) {
            return cached.clone();
        }
        let loaded = if (self.scale - 1.0).abs() < 0.01 {
            load_numbered_sprites(&candidates, prefix)
        } else {
            files
                .iter()
                .filter_map(|file| {
                    let dyn_img = image::open(file).ok()?;
                    let rgba = dyn_img.to_rgba8();
                    let anchor = Point::new((rgba.width() / 2) as i32, rgba.height() as i32);
                    let (scaled, sa) =
                        scale_rgba_and_anchor(&rgba, anchor, self.scale, self.filter);
                    Some(create_image_pair(&scaled, sa))
                })
                .collect()
        };
        if !loaded.is_empty() {
            self.sequences.insert(key, loaded.clone());
        }
        loaded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asuna_img_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("img")
            .join("Asuna")
    }

    fn assert_sheet_valid(filename: &str, cols: u32, rows: u32, cell_w: u32, cell_h: u32) {
        let path = asuna_img_dir().join(filename);
        assert!(path.is_file(), "expected sheet at {}", path.display());
        let pairs = load_sprite_sheet_grid(&path, cols, rows);
        assert_eq!(
            pairs.len(),
            (cols * rows) as usize,
            "cell count for {filename}"
        );
        for (idx, pair) in pairs.iter().enumerate() {
            for frame in [&pair.left, &pair.right] {
                assert_eq!(frame.width, cell_w, "{filename} cell {idx} width");
                assert_eq!(frame.height, cell_h, "{filename} cell {idx} height");
                for chunk in frame.premultiplied_bgra.chunks_exact(4) {
                    let [b, g, r, a] = [chunk[0], chunk[1], chunk[2], chunk[3]];
                    assert!(
                        b <= a && g <= a && r <= a,
                        "premultiplied invariant violated in {filename} cell {idx}: bgra={chunk:?}"
                    );
                    assert!(
                        a == 0 || a >= ALPHA_CUTOFF,
                        "low-alpha fringe not cleared in {filename} cell {idx}: a={a}"
                    );
                }
            }
        }
    }

    #[test]
    fn all_real_sprite_sheets_slice_and_premultiply_cleanly() {
        assert_sheet_valid("mood_sheet.png", 2, 2, 128, 128);
        assert_sheet_valid("nudge_sheet.png", 2, 2, 128, 128);
        assert_sheet_valid("sticky_note_sheet.png", 2, 2, 128, 128);
        assert_sheet_valid("weather_sheet.png", 2, 2, 128, 128);
        assert_sheet_valid("cursor_sheet.png", 4, 2, 128, 128);
        assert_sheet_valid("cage_sheet.png", 4, 3, 128, 128);
    }

    #[test]
    fn eat_numbered_sequences_load_in_numeric_order_and_missing_returns_empty() {
        let eat_dir = asuna_img_dir().join("eat");
        let eat_files = find_numbered_sprite_files(std::slice::from_ref(&eat_dir), "eat");
        assert!(
            eat_files.len() >= 12,
            "expected >=12 eat frames, got {}",
            eat_files.len()
        );
        let first_name = eat_files[0].file_name().unwrap().to_str().unwrap();
        let last_name = eat_files[11].file_name().unwrap().to_str().unwrap();
        assert_eq!(first_name, "eat1.png");
        assert_eq!(last_name, "eat12.png");

        let open_files = find_numbered_sprite_files(std::slice::from_ref(&eat_dir), "eat_open_");
        assert!(!open_files.is_empty(), "expected eat_open_*.png frames");
        assert_eq!(
            open_files[0].file_name().unwrap().to_str().unwrap(),
            "eat_open_1.png"
        );

        let missing = PathBuf::from("__missing_asuna_dir__");
        assert!(load_sprite_sheet_grid(&missing.join("nope.png"), 2, 2).is_empty());
        assert!(load_numbered_sprites(&[missing], "eat").is_empty());
    }
}
