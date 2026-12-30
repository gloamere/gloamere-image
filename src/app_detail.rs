//! High magnification refines only the visible original region. Source pixels,
//! edit history and OCR always retain their explicitly labelled preview size.
use super::*;
use light_image_tool::{
    memory::Pixels,
    pipeline::detail::{self, Region},
};
use std::time::Duration;
#[derive(Default)]
pub(super) struct Detail {
    generation: u64,
    request: Option<(Region, Instant)>,
    decoding: Option<(Region, tasks::Task<Arc<Pixels>>)>,
    ready: Option<(Region, Vec<Tile>)>,
    failed: Option<(Region, String)>,
}
impl Detail {
    pub fn visible(&self) -> bool {
        self.ready.is_some()
    }
    pub fn error(&self) -> Option<&str> {
        self.failed.as_ref().map(|(_, s)| s.as_str())
    }
    fn clear(&mut self) -> Vec<Tile> {
        let old = self
            .ready
            .take()
            .map(|(_, tiles)| tiles)
            .unwrap_or_default();
        *self = Self::default();
        old
    }
}

fn visible_region(area: Rect, image: Rect, dim: [u32; 2]) -> Option<Region> {
    let visible = area.intersect(image);
    if !visible.is_positive() || !image.is_positive() || dim.contains(&0) {
        return None;
    }
    let size = Vec2::new(dim[0] as f32, dim[1] as f32);
    let pixel = size / image.size();
    let center = (visible.center() - image.min) * pixel;
    let want = (visible.size() * pixel + Vec2::splat(210.)).min(size);
    // Aim a little below the hard cap so rounding cannot push it over.
    let factor = ((detail::MAX_REGION - 160_000) as f32 / (want.x * want.y))
        .sqrt()
        .min(1.);
    let length = (want * factor).ceil().max(Vec2::splat(1.)).min(size);
    let start = (center - length * 0.5)
        .round()
        .max(Vec2::ZERO)
        .min(size - length);
    Some(Region {
        x: start.x as u32,
        y: start.y as u32,
        w: length.x as u32,
        h: length.y as u32,
    })
}
fn destination(image: Rect, dim: [u32; 2], region: Region) -> Rect {
    let scale = image.size() / Vec2::new(dim[0] as f32, dim[1] as f32);
    Rect::from_min_size(
        image.min + scale * Vec2::new(region.x as f32, region.y as f32),
        scale * Vec2::new(region.w as f32, region.h as f32),
    )
}
fn equivalent(a: Region, b: Region) -> bool {
    a.w == b.w && a.h == b.h && a.x.abs_diff(b.x) < 54 && a.y.abs_diff(b.y) < 54
}
impl ImageApp {
    pub(super) fn clear_detail(&mut self) {
        for tile in self.detail.clear() {
            self.retired_displays.push((self.frames + 2, tile._display));
            self.retired_texture_reservations
                .push((self.frames + 2, tile._reservation));
        }
    }
    pub(super) fn detail_scale(&self) -> Option<f32> {
        let image = self.loaded.as_ref()?;
        if self.edited
            || self.comparison.active()
            || self.editing
            || self.reader.active()
            || self.inspector.is_enabled()
            || !image.color_managed
        {
            return None;
        }
        let size = detail::oriented(image.preview_source?, image.orientation);
        Some(size[0] as f32 / image.pixels.width() as f32)
    }
    fn load_detail(&mut self, ctx: &egui::Context, selection: Region, encoded: [u32; 2]) {
        if self.generation != self.detail.generation {
            self.clear_detail();
            self.detail.generation = self.generation;
        }
        if self
            .detail
            .request
            .is_none_or(|(r, _)| !equivalent(r, selection))
        {
            self.detail.request = Some((selection, Instant::now()));
            if let Some((r, job)) = &self.detail.decoding
                && !equivalent(*r, selection)
            {
                job.cancel();
            }
        }
        let (want, started) = self.detail.request.unwrap();
        if let Some((r, job)) = &self.detail.decoding
            && let Some(res) = job.poll(ctx)
        {
            let r = *r;
            self.detail.decoding = None;
            if equivalent(r, want) {
                match res.and_then(|pix| tasks::tiles(ctx, &pix)) {
                    Ok(tiles) => {
                        if let Some((_, old)) = self.detail.ready.replace((r, tiles)) {
                            for tile in old {
                                self.retired_displays.push((self.frames + 2, tile._display));
                                self.retired_texture_reservations
                                    .push((self.frames + 2, tile._reservation));
                            }
                        }
                        self.detail.failed = None;
                    }
                    Err(ToolError::Cancelled) => (),
                    Err(e) => self.detail.failed = Some((r, e.to_string())),
                }
            }
        }
        if self
            .detail
            .ready
            .as_ref()
            .is_some_and(|(r, _)| equivalent(*r, want))
            || self
                .detail
                .failed
                .as_ref()
                .is_some_and(|(r, _)| equivalent(*r, want))
            || self.detail.decoding.is_some()
        {
            return;
        }
        if let Some(wait) = Duration::from_millis(125).checked_sub(started.elapsed()) {
            ctx.request_repaint_after(wait);
            return;
        }
        let Some(image) = self.loaded.as_ref() else {
            return;
        };
        let path = image.path.clone();
        let sha = image.source_sha256.clone();
        let orientation = image.orientation;
        self.detail.decoding = Some((
            want,
            tasks::Task::spawn(ctx, move |cancel| {
                detail::load(&path, &sha, encoded, orientation, want, cancel)
            }),
        ));
    }
    pub(super) fn refine_canvas(
        &mut self,
        ui: &egui::Ui,
        area: Rect,
        image_rect: Rect,
        other_layer: bool,
    ) {
        let Some((encoded, orientation)) = self
            .loaded
            .as_ref()
            .and_then(|image| Some((image.preview_source?, image.orientation)))
        else {
            if self.detail.request.is_some() {
                self.clear_detail();
            }
            return;
        };
        let dims = detail::oriented(encoded, orientation);
        let visible = visible_region(area, image_rect, dims);
        let scale = self.detail_scale();
        let can_draw = scale.is_some() && self.zoom > 1.015 && !other_layer && !self.loading;
        let mut text = String::new();
        let p = ui.painter_at(area);
        if let Some(region) = visible.filter(|_| can_draw) {
            if !self.dialog_open() {
                self.load_detail(ui.ctx(), region, encoded);
            }
            if self.detail.generation == self.generation
                && let Some((r, tiles)) = &self.detail.ready
            {
                let target = destination(image_rect, dims, *r);
                let clip = target.intersect(area);
                if clip.is_positive() {
                    // Clear the preview under translucent pixels. Drawing both
                    // images directly would change the visible opacity.
                    let (background, checker) = self.canvas_colors(ui.ctx());
                    let layer = p.with_clip_rect(clip);
                    layer.rect_filled(
                        clip,
                        0.,
                        Color32::from_rgb(background[0], background[1], background[2]),
                    );
                    if let Some(colors) = checker {
                        viewer_ui::paint_checker(&layer, area, colors);
                    }
                    tasks::paint(ui, tiles, target);
                    if equivalent(*r, region) {
                        let ratio = self.zoom / scale.unwrap_or(1.);
                        let partial = clip.width() + 1. < area.intersect(image_rect).width()
                            || clip.height() + 1. < area.intersect(image_rect).height();
                        text = format!(
                            "{} · {:.0}%",
                            if partial {
                                "原图中心区域"
                            } else {
                                "原图细节"
                            },
                            ratio * 100.
                        );
                    }
                }
            }
            if let Some((r, error)) = &self.detail.failed
                && equivalent(*r, region)
            {
                text = format!("保留预览 · {error}");
            }
            if text.is_empty() {
                text = "正在载入原图细节…".into();
            }
        } else {
            if self.detail.request.is_some() {
                self.clear_detail();
            }
            if scale.is_some() && !self.loading {
                text = "缩小预览 · 按 1 查看原图细节".into();
            }
        }
        if text.is_empty() {
            return;
        }
        let colors = app_theme::palette(ui.ctx());
        let galley = p.layout(
            text,
            egui::FontId::proportional(12.5),
            colors.text,
            (area.width() - 40.).max(40.),
        );
        let left = area.left_top() + Vec2::new(18., 14.);
        p.rect_filled(
            Rect::from_min_size(left, galley.size()).expand2(Vec2::new(9., 5.)),
            6.,
            colors.popover,
        );
        p.galley(left, galley, colors.text);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn viewport_coverage_is_bounded_and_mapped_back_at_high_zoom() {
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(1180., 760.));
        let image = Rect::from_center_size(view.center(), Vec2::new(10240., 3000.));
        let r = visible_region(view, image, [10240, 3000]).unwrap();
        assert!(destination(image, [10240, 3000], r).contains_rect(view));
        for size in [
            [32000, 1120],
            [6000, 4200],
            [1, 30000],
            [1024, 32000],
            [10000, 10000],
        ] {
            let r = visible_region(view, image, size).unwrap();
            assert!(r.w > 0 && r.h > 0 && u64::from(r.w) * u64::from(r.h) <= detail::MAX_REGION);
            assert!(r.x + r.w <= size[0] && r.y + r.h <= size[1]);
        }
    }
}
