//! Level and tile geometry for viewport-bounded rendering.
//!
//! The viewer never needs more texture than the screen can show. This module owns
//! the arithmetic that decides *which* level and *which* tiles a viewport touches,
//! so the decode path, the display path and the UI agree on one model:
//!
//! * a [`Pyramid`] describes power-of-two levels over a base image,
//! * [`Pyramid::pick_level`] maps a zoom factor to the smallest level that is still
//!   at least as large as the screen (we never magnify a texture),
//! * [`Pyramid::pick_level_stable`] adds hysteresis so a level does not flap on
//!   every scroll tick,
//! * a [`TileGrid`] enumerates [`TileRect`]s, and [`TileGrid::covering`] culls to
//!   the tiles a viewport actually shows.
//!
//! Geometry only: no pixels, no I/O, no crate dependencies. Pixel work lives in
//! [`crate::resample`], which consumes the level indices defined here.

/// Display tiles are 2048 px so a tile fits the smallest common GPU texture limit
/// while keeping the tile count of a 16 MP image small.
pub const DEFAULT_TILE_EDGE: u32 = 2048;
/// Stop subdividing once a level is smaller than this on its long edge: a level
/// below a thumbnail has no viewer use.
pub const MIN_LEVEL_EDGE: u32 = 256;
/// Guard against degenerate input; 32 halvings covers any u32 dimension.
pub const MAX_LEVELS: u32 = 32;
/// Zoom band around a level's natural scale before a switch is worth a re-upload.
pub const LEVEL_HYSTERESIS: f32 = 1.25;

/// One level of the pyramid. `index` 0 is the full-resolution image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LevelMeta {
    pub index: u32,
    pub width: u32,
    pub height: u32,
}

impl LevelMeta {
    /// Ratio of this level's width to the base width, in `(0, 1]`.
    pub fn scale(&self, base: [u32; 2]) -> f32 {
        if base[0] == 0 {
            return 1.0;
        }
        self.width as f32 / base[0] as f32
    }

    /// Long edge, used for level-count decisions.
    pub fn edge(&self) -> u32 {
        self.width.max(self.height)
    }

    /// Bytes an RGBA copy of this level needs.
    pub fn rgba_bytes(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height) * 4
    }
}

/// Power-of-two level chain over a base image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pyramid {
    base: [u32; 2],
    tile_edge: u32,
    levels: Vec<LevelMeta>,
}

impl Pyramid {
    /// Build with [`DEFAULT_TILE_EDGE`].
    pub fn new(width: u32, height: u32) -> Self {
        Self::with_tile_edge(width, height, DEFAULT_TILE_EDGE)
    }

    /// Build with an explicit tile edge. A zero edge falls back to the default so a
    /// caller cannot produce a zero-sized grid.
    pub fn with_tile_edge(width: u32, height: u32, tile_edge: u32) -> Self {
        let tile_edge = if tile_edge == 0 {
            DEFAULT_TILE_EDGE
        } else {
            tile_edge
        };
        let mut levels = Vec::new();
        if width > 0 && height > 0 {
            let mut w = width;
            let mut h = height;
            let mut index = 0;
            loop {
                levels.push(LevelMeta {
                    index,
                    width: w.max(1),
                    height: h.max(1),
                });
                let next_w = w.div_ceil(2);
                let next_h = h.div_ceil(2);
                if next_w.max(next_h) < MIN_LEVEL_EDGE || index + 1 >= MAX_LEVELS {
                    break;
                }
                if next_w == w && next_h == h {
                    break;
                }
                w = next_w;
                h = next_h;
                index += 1;
            }
        }
        Self {
            base: [width, height],
            tile_edge,
            levels,
        }
    }

    pub fn base(&self) -> [u32; 2] {
        self.base
    }

    pub fn tile_edge(&self) -> u32 {
        self.tile_edge
    }

    pub fn levels(&self) -> &[LevelMeta] {
        &self.levels
    }

    pub fn len(&self) -> usize {
        self.levels.len()
    }

    pub fn is_empty(&self) -> bool {
        self.levels.is_empty()
    }

    pub fn level(&self, index: u32) -> Option<&LevelMeta> {
        self.levels.get(index as usize)
    }

    pub fn max_level(&self) -> u32 {
        self.levels.len().saturating_sub(1) as u32
    }

    /// Smallest level whose pixels are at least as dense as the requested zoom.
    ///
    /// `zoom` is screen pixels per image pixel: `1.0` is 1:1, `0.25` fits a 4×
    /// larger image. Values at or below zero and non-finite input clamp to level 0
    /// so a broken zoom cannot select a garbage level.
    pub fn pick_level(&self, zoom: f32) -> u32 {
        if self.levels.is_empty() {
            return 0;
        }
        if !zoom.is_finite() || zoom <= 0.0 {
            return 0;
        }
        if zoom >= 1.0 {
            return 0;
        }
        // level = floor(log2(1 / zoom)) keeps 2^-level >= zoom.
        let raw = (1.0 / zoom).log2().floor();
        if !raw.is_finite() || raw <= 0.0 {
            return 0;
        }
        (raw as u32).min(self.max_level())
    }

    /// Keep `current` unless the zoom left its hysteresis band.
    ///
    /// Switching levels costs a texture upload, so a viewport that hovers around a
    /// power-of-two boundary must not thrash: the band is `LEVEL_HYSTERESIS` wide
    /// in both directions.
    pub fn pick_level_stable(&self, current: u32, zoom: f32) -> u32 {
        let target = self.pick_level(zoom);
        let current = current.min(self.max_level());
        if current == target || self.levels.is_empty() {
            return target;
        }
        let current_scale = 2f32.powi(-(current as i32));
        if target < current {
            // Need sharper pixels only once the texture is stretched past the band.
            if zoom > current_scale * LEVEL_HYSTERESIS {
                target
            } else {
                current
            }
        } else {
            // Drop to coarser pixels only once the texture is wasteful past the band.
            if zoom < current_scale / LEVEL_HYSTERESIS {
                target
            } else {
                current
            }
        }
    }

    pub fn grid(&self, level: u32) -> Option<TileGrid> {
        let meta = self.level(level)?;
        Some(TileGrid {
            level: meta.index,
            edge: self.tile_edge,
            cols: meta.width.div_ceil(self.tile_edge),
            rows: meta.height.div_ceil(self.tile_edge),
            width: meta.width,
            height: meta.height,
        })
    }
}

/// One tile of one level, in that level's pixel coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TileRect {
    pub tx: u32,
    pub ty: u32,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl TileRect {
    pub fn rgba_bytes(&self) -> u64 {
        u64::from(self.w) * u64::from(self.h) * 4
    }
}

/// Axis-aligned viewport in a level's pixel space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl ViewRect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self {
            x: if x.is_finite() { x } else { 0.0 },
            y: if y.is_finite() { y } else { 0.0 },
            w: if w.is_finite() { w.max(0.0) } else { 0.0 },
            h: if h.is_finite() { h.max(0.0) } else { 0.0 },
        }
    }
}

/// Tile enumeration for one level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TileGrid {
    level: u32,
    edge: u32,
    cols: u32,
    rows: u32,
    width: u32,
    height: u32,
}

impl TileGrid {
    pub fn level(&self) -> u32 {
        self.level
    }

    pub fn edge(&self) -> u32 {
        self.edge
    }

    pub fn cols(&self) -> u32 {
        self.cols
    }

    pub fn rows(&self) -> u32 {
        self.rows
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn len(&self) -> u32 {
        self.cols.saturating_mul(self.rows)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn tile(&self, tx: u32, ty: u32) -> Option<TileRect> {
        if tx >= self.cols || ty >= self.rows {
            return None;
        }
        let x = tx.saturating_mul(self.edge);
        let y = ty.saturating_mul(self.edge);
        Some(TileRect {
            tx,
            ty,
            x,
            y,
            w: self.edge.min(self.width.saturating_sub(x)),
            h: self.edge.min(self.height.saturating_sub(y)),
        })
    }

    pub fn index(&self, tx: u32, ty: u32) -> Option<u32> {
        if tx >= self.cols || ty >= self.rows {
            return None;
        }
        Some(ty.saturating_mul(self.cols).saturating_add(tx))
    }

    pub fn coords(&self, index: u32) -> Option<(u32, u32)> {
        if self.cols == 0 || index >= self.len() {
            return None;
        }
        Some((index % self.cols, index / self.cols))
    }

    /// Tiles intersecting `view`, padded by `margin_tiles` on every side.
    ///
    /// The margin is what makes a pan reuse already uploaded neighbours instead of
    /// stalling on a fresh upload at every tile boundary. A viewport that does not
    /// intersect the level at all yields an empty list rather than the whole grid.
    pub fn covering(&self, view: ViewRect, margin_tiles: u32) -> Vec<TileRect> {
        if self.is_empty() || self.edge == 0 {
            return Vec::new();
        }
        let x0 = view.x.max(0.0);
        let y0 = view.y.max(0.0);
        // A zero-sized view still names the pixel under the cursor, so treat it as a
        // one-pixel selection instead of an empty one.
        let x1 = view.x + view.w.max(1.0);
        let y1 = view.y + view.h.max(1.0);
        if x1 <= 0.0 || y1 <= 0.0 || x0 >= self.width as f32 || y0 >= self.height as f32 {
            return Vec::new();
        }
        let x1 = x1.min(self.width as f32);
        let y1 = y1.min(self.height as f32);
        let edge = self.edge as f32;
        let first_col = ((x0 / edge).floor().max(0.0) as u32).saturating_sub(margin_tiles);
        let first_row = ((y0 / edge).floor().max(0.0) as u32).saturating_sub(margin_tiles);
        // A viewport that ends exactly on a tile boundary must not pull in the next
        // tile: use the last covered pixel, not the exclusive edge.
        let last_x = (x1.max(x0 + 1.0) - 1.0).min((self.width - 1) as f32);
        let last_y = (y1.max(y0 + 1.0) - 1.0).min((self.height - 1) as f32);
        let last_col = ((last_x / edge).floor().max(0.0) as u32)
            .saturating_add(margin_tiles)
            .min(self.cols.saturating_sub(1));
        let last_row = ((last_y / edge).floor().max(0.0) as u32)
            .saturating_add(margin_tiles)
            .min(self.rows.saturating_sub(1));
        if first_col > last_col || first_row > last_row {
            return Vec::new();
        }
        let mut tiles = Vec::new();
        for ty in first_row..=last_row {
            for tx in first_col..=last_col {
                if let Some(tile) = self.tile(tx, ty) {
                    tiles.push(tile);
                }
            }
        }
        tiles
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_stop_below_the_thumbnail_edge() {
        let pyramid = Pyramid::new(4000, 4000);
        let edges: Vec<u32> = pyramid.levels().iter().map(|l| l.edge()).collect();
        assert_eq!(edges, vec![4000, 2000, 1000, 500]);
        assert_eq!(pyramid.max_level(), 3);
    }

    #[test]
    fn empty_dimensions_produce_no_levels_and_safe_grid() {
        let pyramid = Pyramid::new(0, 100);
        assert!(pyramid.is_empty());
        assert!(pyramid.grid(0).is_none());
        assert_eq!(pyramid.pick_level(0.1), 0);
        assert_eq!(pyramid.pick_level_stable(0, 0.1), 0);
    }

    #[test]
    fn pick_level_keeps_pixels_at_least_as_dense_as_the_screen() {
        let pyramid = Pyramid::new(4000, 4000);
        assert_eq!(pyramid.pick_level(1.0), 0);
        assert_eq!(pyramid.pick_level(4.0), 0);
        assert_eq!(pyramid.pick_level(0.75), 0);
        assert_eq!(pyramid.pick_level(0.5), 1);
        assert_eq!(pyramid.pick_level(0.3), 1);
        assert_eq!(pyramid.pick_level(0.25), 2);
        assert_eq!(pyramid.pick_level(0.01), pyramid.max_level());
        assert_eq!(pyramid.pick_level(0.0), 0);
        assert_eq!(pyramid.pick_level(-1.0), 0);
        assert_eq!(pyramid.pick_level(f32::NAN), 0);
        for zoom in [0.02f32, 0.1, 0.33, 0.5, 0.9, 1.0, 8.0] {
            let level = pyramid.pick_level(zoom);
            let scale = 2f32.powi(-(level as i32));
            // Level 0 is 1:1; zooming past it magnifies the texture, which is the
            // expected behaviour, so the "never undershoot" rule starts at level 1.
            assert!(
                level == 0 || level == pyramid.max_level() || scale >= zoom,
                "level {level} scale {scale} undershoots zoom {zoom}"
            );
        }
    }

    #[test]
    fn stable_selector_needs_the_hysteresis_band_before_switching() {
        let pyramid = Pyramid::new(4000, 4000);
        // Sitting on level 1 (scale 0.5).
        assert_eq!(pyramid.pick_level_stable(1, 0.55), 1);
        assert_eq!(pyramid.pick_level_stable(1, 0.62), 1);
        assert_eq!(pyramid.pick_level_stable(1, 0.7), 0);
        assert_eq!(pyramid.pick_level_stable(1, 0.42), 1);
        // Coarser only once the level is wasteful past the band; level 2 starts at
        // zoom <= 0.25, and the band for level 1 ends at 0.5 / 1.25 = 0.4.
        assert_eq!(pyramid.pick_level_stable(1, 0.3), 1);
        assert_eq!(pyramid.pick_level_stable(1, 0.25), 2);
        // Asking for a sharper level than requested keeps the current one.
        assert_eq!(pyramid.pick_level_stable(0, 6.0), 0);
    }

    #[test]
    fn grid_splits_with_a_smaller_last_tile() {
        let pyramid = Pyramid::new(4000, 3000);
        let grid = pyramid.grid(0).expect("level 0 exists");
        assert_eq!((grid.cols(), grid.rows(), grid.len()), (2, 2, 4));
        let last = grid.tile(1, 1).expect("corner tile exists");
        assert_eq!((last.x, last.y, last.w, last.h), (2048, 2048, 1952, 952));
        assert!(grid.tile(2, 0).is_none());
        assert_eq!(grid.index(1, 1), Some(3));
        assert_eq!(grid.coords(3), Some((1, 1)));
        assert_eq!(grid.index(2, 0), None);
    }

    #[test]
    fn covering_culls_to_the_viewport_and_respects_boundaries() {
        let pyramid = Pyramid::with_tile_edge(4000, 4000, 512);
        let grid = pyramid.grid(0).expect("level 0");
        assert_eq!((grid.cols(), grid.rows()), (8, 8));

        let one = grid.covering(ViewRect::new(0.0, 0.0, 512.0, 512.0), 0);
        assert_eq!(one.len(), 1);
        assert_eq!((one[0].tx, one[0].ty), (0, 0));

        // Ending exactly on a boundary must not include the next tile.
        let boundary = grid.covering(ViewRect::new(0.0, 0.0, 1024.0, 512.0), 0);
        assert_eq!(boundary.len(), 2);
        assert_eq!(boundary[1].tx, 1);

        // Crossing the boundary by one pixel does.
        let crossing = grid.covering(ViewRect::new(511.0, 0.0, 2.0, 512.0), 0);
        assert_eq!(crossing.len(), 2);

        let margin = grid.covering(ViewRect::new(2048.0, 2048.0, 512.0, 512.0), 1);
        assert_eq!(margin.len(), 9);
        assert!(margin.iter().any(|t| t.tx == 3 && t.ty == 3));
        assert!(margin.iter().all(|t| t.tx >= 3 && t.ty >= 3));

        let off_image = grid.covering(ViewRect::new(9000.0, 9000.0, 100.0, 100.0), 2);
        assert!(off_image.is_empty());
        let empty = grid.covering(ViewRect::new(0.0, 0.0, 0.0, 0.0), 0);
        assert_eq!(empty.len(), 1);
    }
}
