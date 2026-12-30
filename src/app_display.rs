//! The canvas is always in document coordinates, regardless of the texture resolution.
use super::*;
use light_image_tool::memory::{Pixels, PreparedDisplay};
type Display = Arc<PreparedDisplay>;

impl Tile {
    pub(super) fn destination(&self, image: Rect) -> Rect {
        tile_rect(
            image,
            self._display.dimensions,
            [self.x, self.y, self.w, self.h],
        )
    }
}

// Map both edges, not just the width. Adjacent tiles share the same edge and
// odd dimensions still end exactly on the document boundary after halving.
fn tile_rect(image: Rect, [width, height]: [u32; 2], [x, y, w, h]: [u32; 4]) -> Rect {
    let point = |x: u32, y: u32| {
        image.min + image.size() * Vec2::new(x as f32 / width as f32, y as f32 / height as f32)
    };
    Rect::from_min_max(point(x, y), point(x + w, y + h))
}

pub(super) struct LevelRequests {
    pub(super) worker: BrowserWorker<Display>,
    pub(super) pending: Option<u32>,
    failed: Option<u32>,
}
impl LevelRequests {
    pub(super) fn new(ctx: egui::Context) -> Self {
        Self {
            worker: BrowserWorker::new("viewer-pyramid", ctx, |_, _| Err(ToolError::Cancelled)),
            pending: None,
            failed: None,
        }
    }

    pub(super) fn reset(&mut self) {
        if self.pending.take().is_some() {
            self.worker.cancel();
        }
        self.failed = None;
    }
}

impl ImageApp {
    pub(super) fn ensure_full_resolution(&mut self, ctx: &egui::Context) -> bool {
        self.levels.reset();
        if self.display_level == 0 {
            return true;
        }
        let Some(pixels) = self.pixels.clone() else {
            return false;
        };
        let cancel = Cancellation::default();
        if let Err(error) = pixels
            .prepare_display(&cancel)
            .and_then(|display| self.upload_display(display.clone(), ctx, &cancel))
        {
            self.error = Some(format!("无法恢复原图分辨率，当前画面已保留：{error}"));
            return false;
        }
        true
    }

    pub(super) fn sync_display_level(&mut self, ctx: &egui::Context) {
        if self.loading || self.work.is_some() || self.playback.is_some() || self.tiles.is_empty() {
            return;
        }
        let Some(pixels) = self.pixels.clone() else {
            return;
        };
        let [width, height] = self.dimensions();
        let wanted = if u64::from(width) * u64::from(height) < 8_000_000 {
            0
        } else {
            light_image_tool::pyramid::Pyramid::new(width, height)
                .pick_level_stable(self.display_level, self.zoom)
        };
        if self.levels.pending.is_some_and(|pending| pending != wanted)
            || self.levels.failed.is_some_and(|failed| failed != wanted)
        {
            self.levels.reset();
        }
        if self.display_level == wanted || self.levels.failed == Some(wanted) {
            return;
        }
        if wanted == 0 {
            if !self.ensure_full_resolution(ctx) {
                self.levels.failed = Some(wanted);
            }
            return;
        }
        if let Some(response) = self.levels.worker.take_result() {
            self.levels.pending = None;
            if response.generation == self.generation {
                let result = response.result.and_then(|display| {
                    if display.level != wanted {
                        return Err(ToolError::Cancelled);
                    }
                    self.upload_display(display, ctx, &Cancellation::default())
                });
                if let Err(error) = result {
                    self.levels.failed = Some(wanted);
                    log::warn!("切换显示级别到 {wanted} 失败，保留当前画面：{error}");
                }
                return;
            }
        }
        if self.levels.pending.is_none() {
            self.levels.pending = Some(wanted);
            self.levels.worker.request_with_operation(
                BrowserRequest {
                    generation: self.generation,
                    path: PathBuf::new(),
                    cancel: Cancellation::default(),
                },
                move |_, token| pixels.prepare_display_level(wanted, token),
            );
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(12));
    }

    pub(super) fn upload_pixels(
        &mut self,
        image: &Arc<Pixels>,
        ctx: &egui::Context,
        cancel: &Cancellation,
    ) -> light_image_tool::Result<()> {
        self.screen_preview.clear();
        // Only commit the new level once a complete, budgeted grid is ready.
        let display = image.prepare_display(cancel)?.clone();
        self.upload_display(display, ctx, cancel)?;
        self.levels.reset();
        self.current_has_alpha = self
            .tiles
            .first()
            .is_some_and(|tile| tile._display.has_alpha);
        self.inspector.on_pixels_changed(Some(image));
        Ok(())
    }

    fn upload_display(
        &mut self,
        display: Display,
        ctx: &egui::Context,
        cancel: &Cancellation,
    ) -> light_image_tool::Result<()> {
        let same_grid = self.tiles.len() == display.tiles.len()
            && !self.tiles.iter().any(|t| {
                self.comparison.shares_texture(t.texture.id())
                    || self.stickers.shares_texture(t.texture.id())
            })
            && self.tiles.iter().zip(&display.tiles).all(|(old, new)| {
                old.x == new.x
                    && old.y == new.y
                    && [old.w as usize, old.h as usize] == new.image.size
            });
        let mut reservation = light_image_tool::memory::reserve(
            if same_grid {
                0
            } else {
                light_image_tool::memory::rgba_bytes(display.dimensions[0], display.dimensions[1])
            } + light_image_tool::memory::OVERHEAD,
        )?;
        cancel.check()?;
        if same_grid {
            for (tile, prepared) in self.tiles.iter_mut().zip(&display.tiles) {
                tile.texture.set_partial(
                    [0, 0],
                    prepared.image.clone(),
                    self.inspector.texture_options(),
                );
                let previous = std::mem::replace(&mut tile._display, display.clone());
                self.retired_displays.push((self.frames + 2, previous));
            }
        } else {
            let mut tiles = Vec::with_capacity(display.tiles.len());
            for prepared in &display.tiles {
                let [w, h] = prepared.image.size;
                let texture = ctx.load_texture(
                    format!("image-{}-{}-{}", self.generation, prepared.x, prepared.y),
                    prepared.image.clone(),
                    self.inspector.texture_options(),
                );
                tiles.push(Tile {
                    _reservation: Arc::new(reservation.split((w * h * 4) as u64)?),
                    _display: display.clone(),
                    texture,
                    x: prepared.x,
                    y: prepared.y,
                    w: w as u32,
                    h: h as u32,
                });
            }
            self.retire_tiles();
            self.tiles = tiles;
        }
        self.retired_texture_reservations
            .push((self.frames + 1, Arc::new(reservation)));
        self.display_level = display.level;
        self.canvas_unavailable = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reduced_tiles_cover_the_entire_document_including_odd_edges() {
        let image = Rect::from_min_size(Pos2::new(16.0, 32.0), Vec2::new(974.0, 649.0));
        assert_eq!(tile_rect(image, [1800, 1200], [0, 0, 1800, 1200]), image);
        let a = tile_rect(image, [2501, 951], [0, 0, 2048, 951]);
        let b = tile_rect(image, [2501, 951], [2048, 0, 453, 951]);
        assert_eq!(a.right(), b.left());
        assert_eq!(a.union(b), image);
    }

    #[test]
    fn a_single_reduced_tile_can_return_to_actual_pixels_and_switch_to_a_small_document() {
        let ctx = egui::Context::default();
        let mut app = ImageApp::from_context(ctx.clone(), "display-test".into(), None, None);
        let pixels = Arc::new(Pixels::from_image(image::RgbaImage::new(3200, 2500)).unwrap());
        app.pixels = Some(pixels.clone());
        let token = Cancellation::default();
        let reduced = pixels.prepare_display_level(1, &token).unwrap();
        app.upload_display(reduced.clone(), &ctx, &token).unwrap();
        assert_eq!(app.tiles.len(), 1);
        app.actual_pixels();
        app.sync_display_level(&ctx);
        assert_eq!(app.display_level, 0);
        assert_eq!(app.tiles.len(), 4);
        app.upload_display(reduced, &ctx, &token).unwrap();
        let next = Arc::new(Pixels::from_image(image::RgbaImage::new(1800, 1250)).unwrap());
        app.upload_pixels(&next, &ctx, &token).unwrap();
        assert_eq!(app.display_level, 0);
        assert_eq!(app.tiles[0]._display.dimensions, [1800, 1250]);
    }
}
