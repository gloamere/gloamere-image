use super::*;
use light_image_tool::memory::{self, Pixels};
use std::sync::Weak;

#[derive(Default)]
pub(super) struct Layers {
    pub mode: usize,
    pub fraction: Option<f32>,
    pub opacity: Option<f32>,
    processed: Option<Weak<Pixels>>,
    work: Option<tasks::Task<(Arc<Pixels>, u64)>>,
    result: Vec<Tile>,
    pub changed: Option<u64>,
    status: String,
}

fn difference(
    a: &Pixels,
    b: &Pixels,
    cancel: &Cancellation,
) -> light_image_tool::Result<(Arc<Pixels>, u64)> {
    if a.dimensions() != b.dimensions() {
        return Err(ToolError::Invalid(
            "两张图片尺寸不同，请用并排或滑动对比".into(),
        ));
    }
    cancel.check()?;
    let (w, h) = a.dimensions();
    let mut budget = memory::reserve(memory::rgba_bytes(w, h))?;
    let mut out = image::RgbaImage::new(w, h);
    let mut changed = 0;
    // Include alpha and hidden channels. A fully transparent pixel is
    // intentionally compared by its stored RGB values as well.
    for ((left, right), to) in a.rows().zip(b.rows()).zip(out.rows_mut()) {
        cancel.check()?;
        for ((l, r), o) in left.zip(right).zip(to) {
            let d = (0..4).map(|c| l[c].abs_diff(r[c])).max().unwrap();
            *o = if d == 0 {
                image::Rgba([28, 35, 41, 255])
            } else {
                changed += 1;
                image::Rgba([255, 218 - d.saturating_mul(2).min(148), 86, 255])
            };
        }
    }
    let out = Arc::new(Pixels::from_reserved(out, &mut budget)?);
    out.prepare_display(cancel)?;
    Ok((out, changed))
}

fn paint(painter: &egui::Painter, rect: Rect, tiles: &[Tile], opacity: f32) {
    let tint = Color32::from_white_alpha((255. * opacity).round() as u8);
    for tile in tiles {
        let to = tile.destination(rect);
        if painter.clip_rect().intersects(to) {
            painter.image(
                tile.texture.id(),
                to,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
                tint,
            );
        }
    }
}
fn divider(area: Rect, fraction: f32) -> f32 {
    egui::lerp(area.x_range(), fraction.clamp(0., 1.))
}
fn letterbox(frame: Rect, source: (u32, u32)) -> Rect {
    let size = Vec2::new(source.0 as f32, source.1 as f32);
    Rect::from_center_size(frame.center(), size * (frame.size() / size).min_elem())
}
impl ImageApp {
    pub(super) fn clear_difference(&mut self) {
        let layers = &mut self.comparison.layers;
        layers.work = None;
        layers.processed = None;
        layers.changed = None;
        layers.status.clear();
        for tile in layers.result.drain(..) {
            self.retired_texture_reservations
                .push((self.frames + 2, tile._reservation));
            self.retired_displays.push((self.frames + 2, tile._display));
        }
    }
    fn update_difference(&mut self, ctx: &egui::Context) {
        let Some(b) = self.pixels.clone() else {
            return;
        };
        let Some(a) = self.comparison.pinned.as_ref().map(|x| x.pixels.clone()) else {
            return;
        };
        let mode = self.comparison.layers.mode;
        if mode != 3 || self.loading {
            if self.comparison.layers.processed.is_some() {
                self.clear_difference();
            }
            return;
        }
        if !self
            .comparison
            .layers
            .processed
            .as_ref()
            .is_some_and(|key| key.ptr_eq(&Arc::downgrade(&b)))
        {
            self.clear_difference();
            let layers = &mut self.comparison.layers;
            layers.processed = Some(Arc::downgrade(&b));
            layers.status = "正在逐像素比较…".into();
            layers.work = Some(tasks::Task::spawn(ctx, move |t| difference(&a, &b, t)));
            return;
        }
        let layers = &mut self.comparison.layers;
        if let Some(res) = layers.work.as_ref().and_then(|task| task.poll(ctx)) {
            layers.work = None;
            match res.and_then(|(image, n)| Ok((tasks::tiles(ctx, &image)?, n))) {
                Ok((tiles, count)) => {
                    layers.result = tiles;
                    layers.changed = Some(count);
                    let total = u64::from(b.width()) * u64::from(b.height());
                    layers.status = if count == 0 {
                        "像素完全相同".into()
                    } else {
                        format!(
                            "{count} 个像素不同 · {:.3}%",
                            count as f64 * 100. / total as f64
                        )
                    };
                }
                Err(e) => layers.status = e.to_string(),
            }
        }
    }
    pub(super) fn difference_pending(&self) -> bool {
        let layers = &self.comparison.layers;
        layers.mode == 3
            && self.comparison.active()
            && (layers.processed.is_none() || layers.work.is_some())
    }
    pub(super) fn compare_toolbar(&mut self, ui: &mut egui::Ui) -> bool {
        let old = self.comparison.layers.mode;
        let width = ui.available_width();
        let compact = width < 535.;
        let mut close = false;
        let palette = app_theme::palette(ui.ctx());
        ui.painter()
            .rect_filled(ui.available_rect_before_wrap(), 0., palette.canvas);
        egui::Frame::new()
            .fill(palette.toolbar)
            .inner_margin(egui::Margin::symmetric(if compact { 8 } else { 14 }, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = if compact { 5. } else { 10. };
                    for (mode, res) in dialog_ui::segments(
                        ui,
                        if compact { 185. } else { 240. },
                        ["并排", "滑动", "叠加", "差异"],
                        old,
                        [true; 4],
                    )
                    .into_iter()
                    .enumerate()
                    {
                        if res.clicked() {
                            self.comparison.layers.mode = mode;
                        }
                    }
                    let mode = self.comparison.layers.mode;
                    if mode == 2 {
                        ui.spacing_mut().slider_width = if compact { 84. } else { 124. };
                        let pct = self.comparison.layers.opacity.get_or_insert(50.);
                        controls::slider(
                            ui,
                            egui::Slider::new(pct, 0.0..=100.).integer().suffix("%"),
                        )
                        .on_hover_text("上层图片的不透明度");
                    }
                    if mode != 3
                        && controls::button(
                            ui,
                            "swap",
                            if compact { "交换" } else { "交换 A / B" },
                            None,
                            controls::Style::Border,
                            if compact { 50. } else { 98. },
                        )
                        .clicked()
                    {
                        self.comparison.swapped = !self.comparison.swapped;
                    }
                    if !compact && mode == 0 {
                        ui.checkbox(&mut self.comparison.sync, "同步同尺寸图片");
                    }
                    if width > 680. && mode == 3 {
                        dialog_ui::note(ui, "黄色与红色表示不同的像素，颜色越红差异越大");
                    }
                    if width > 790. && mode == 1 {
                        dialog_ui::note(ui, "拖动分界线，双击居中");
                    }
                    if width > 770. && mode == 2 {
                        dialog_ui::note(ui, "调整上层图片透明度");
                    }
                    let exit_w = if compact { 52. } else { 94. };
                    if controls::button(
                        ui,
                        "exit",
                        if compact { "退出" } else { "退出对比" },
                        None,
                        controls::Style::Quiet,
                        exit_w,
                    )
                    .clicked()
                    {
                        close = true;
                    }
                });
            });
        if close {
            self.close_comparison();
            return false;
        }
        if old != self.comparison.layers.mode {
            self.fit_window();
        }
        self.update_difference(ui.ctx());
        true
    }
    // Called from the one true canvas so panning, zoom and pointer anchoring
    // match single-image viewing, even during a resize.
    pub(super) fn composite_layers(&self, painter: &egui::Painter, area: Rect, rect: Rect) -> bool {
        let Some(reference) = &self.comparison.pinned else {
            return false;
        };
        let layers = &self.comparison.layers;
        if layers.mode == 0 {
            return false;
        }
        if layers.mode == 3 {
            if !layers.result.is_empty() {
                paint(painter, rect, &layers.result, 1.);
            }
            return true;
        }
        let a = (
            letterbox(rect, reference.pixels.dimensions()),
            reference.tiles.as_slice(),
        );
        let b = (rect, self.tiles.as_slice());
        let (first, second) = if self.comparison.swapped {
            (b, a)
        } else {
            (a, b)
        };
        if layers.mode == 1 {
            let x = divider(area, layers.fraction.unwrap_or(0.5));
            let mut left = area;
            left.max.x = x;
            let mut right = area;
            right.min.x = x;
            paint(&painter.with_clip_rect(left), first.0, first.1, 1.);
            paint(&painter.with_clip_rect(right), second.0, second.1, 1.);
        } else {
            paint(painter, second.0, second.1, 1.);
            paint(
                painter,
                first.0,
                first.1,
                layers.opacity.unwrap_or(50.) / 100.,
            );
        }
        true
    }
    pub(super) fn overlay_canvas(&mut self, ui: &mut egui::Ui, area: Rect) {
        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            ui.set_clip_rect(area);
            self.canvas(ui);
        });
        let layers = &mut self.comparison.layers;
        let painter = ui.painter_at(area);
        let p = app_theme::palette(ui.ctx());
        if layers.mode == 1 {
            let fraction = layers.fraction.get_or_insert(0.5);
            let x = divider(area, *fraction);
            let bar = Rect::from_center_size(
                Pos2::new(x, area.center().y),
                Vec2::new(28., area.height()),
            )
            .intersect(area);
            let res = ui
                .interact(
                    bar,
                    ui.id().with("split-handle"),
                    egui::Sense::click_and_drag(),
                )
                .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
            res.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Slider, ui.is_enabled(), "左右分界线")
            });
            if res.double_clicked() {
                *fraction = 0.5;
            } else if res.dragged()
                && let Some(pt) = res.interact_pointer_pos()
            {
                *fraction = ((pt.x - area.left()) / area.width()).clamp(0., 1.);
            }
            let center = bar.center();
            painter.vline(
                x,
                area.y_range(),
                egui::Stroke::new(3., Color32::from_black_alpha(100)),
            );
            painter.vline(x, area.y_range(), egui::Stroke::new(1.5, Color32::WHITE));
            painter.circle_filled(center, 14., p.accent);
            for side in [-1., 1.] {
                let xy = |x: f32, y: f32| center + Vec2::new(x * side, y);
                painter.line_segment(
                    [xy(3., -4.), xy(7., 0.)],
                    egui::Stroke::new(1.6, p.on_accent),
                );
                painter.line_segment(
                    [xy(7., 0.), xy(3., 4.)],
                    egui::Stroke::new(1.6, p.on_accent),
                );
            }
        }
        let label = match layers.mode {
            1 if self.comparison.swapped => "B 在左 · A 在右",
            1 => "A 在左 · B 在右",
            2 if self.comparison.swapped => "B 在上层",
            2 => "A 在上层",
            _ => layers.status.as_str(),
        };
        let galley = painter.layout(
            label.to_owned(),
            egui::FontId::proportional(13.),
            p.text,
            (area.width() - 42.).max(54.),
        );
        let top = area.min + Vec2::new(18., 16.);
        painter.rect_filled(
            Rect::from_min_size(top, galley.size()).expand2(Vec2::new(8., 5.)),
            6.,
            p.popover,
        );
        painter.galley(top, galley, p.text);
        ui.allocate_rect(area, egui::Sense::hover());
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stored_channels_and_alpha_are_counted_once_and_never_modify_the_inputs() {
        let img = image::RgbaImage::new(4, 2);
        let mut other = img.clone();
        other.put_pixel(1, 0, image::Rgba([23, 17, 1, 0]));
        other.put_pixel(3, 1, image::Rgba([0, 0, 0, 1]));
        let a = Pixels::from_image(img).unwrap();
        let b = Pixels::from_image(other).unwrap();
        let (render, count) = difference(&a, &b, &Cancellation::default()).unwrap();
        assert_eq!(count, 2);
        assert_eq!(a.get_pixel(1, 0)[0], 0);
        assert_eq!(render.get_pixel(1, 0)[0], 255);
        assert_eq!(render.get_pixel(3, 1)[0], 255);
        let t = Cancellation::default();
        t.cancel();
        assert!(difference(&a, &b, &t).is_err());
        let c = Pixels::from_image(image::RgbaImage::new(2, 2)).unwrap();
        assert!(difference(&a, &c, &Cancellation::default()).is_err());
    }
    #[test]
    fn split_and_alignment_are_stable_with_unequal_aspects() {
        let frame = Rect::from_min_size(Pos2::new(-81., 17.), Vec2::new(201., 100.));
        assert_eq!(divider(frame, 0.5), 19.5);
        assert_eq!(divider(frame, 2.), 120.);
        let fit = letterbox(frame, (400, 400));
        assert_eq!(fit.center(), frame.center());
        assert_eq!(fit.size(), Vec2::splat(100.));
    }
}
