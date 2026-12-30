use super::*;
use egui::PointerButton::Primary;
use light_image_tool::{
    Result,
    annotation::{BrushKind, Mark, Point, Shape, arrow_wings},
    memory::Pixels,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tool {
    #[default]
    Arrow,
    Pen,
    Rectangle,
    Highlight,
    Mosaic,
    Text,
}

pub(super) struct Tools {
    pub enabled: bool,
    tool: Tool,
    color: [u8; 3],
    width: u32,
    font_size: u32,
    block: u32,
    text: String,
    path: Vec<Point>,
    kit: brush_ui::Kit,
    backdrop: Option<Arc<Pixels>>,
    annotated: Vec<std::sync::Weak<Pixels>>,
}
impl Default for Tools {
    fn default() -> Self {
        Self {
            enabled: false,
            tool: Tool::Arrow,
            color: [236, 76, 64],
            width: 5,
            font_size: 36,
            block: 16,
            text: String::new(),
            path: vec![],
            kit: Default::default(),
            backdrop: None,
            annotated: Vec::new(),
        }
    }
}

impl Tools {
    pub fn close(&mut self) {
        self.enabled = false;
        self.path.clear();
    }
    pub fn clear_backdrop(&mut self) {
        self.backdrop = None;
        self.annotated.clear();
    }
    pub fn remember(&mut self, original: &Arc<Pixels>, painted: &Arc<Pixels>) {
        if self.background(original).is_none() {
            self.clear_backdrop();
            self.backdrop = Some(original.clone());
        }
        self.annotated.retain(|p| p.strong_count() > 0);
        self.annotated.push(Arc::downgrade(painted));
    }
    pub fn background(&self, current: &Arc<Pixels>) -> Option<Arc<Pixels>> {
        let state = Arc::downgrade(current);
        self.backdrop
            .as_ref()
            .filter(|base| {
                base.dimensions() == current.dimensions()
                    && self.annotated.iter().any(|v| v.ptr_eq(&state))
            })
            .cloned()
    }
    pub fn brush_wheel(&mut self, ui: &egui::Ui) -> bool {
        if self.enabled
            && self.tool == Tool::Pen
            && !ui.input(|i| i.modifiers.command || i.modifiers.alt)
        {
            if self.path.is_empty() {
                self.kit.adjust(ui);
            }
            return true;
        }
        false
    }
    fn ink(&self) -> Color32 {
        Color32::from_rgb(self.color[0], self.color[1], self.color[2])
    }
    pub fn panel(&mut self, ui: &mut egui::Ui) {
        let before = self.tool;
        let tools = [
            (Tool::Arrow, "箭头", "arrow"),
            (Tool::Pen, "画笔", "pen"),
            (Tool::Rectangle, "方框", "rect"),
            (Tool::Text, "文字", "text"),
            (Tool::Highlight, "高亮", "highlight"),
            (Tool::Mosaic, "马赛克", "mosaic"),
        ];
        let width = ((ui.available_width() - 2. * ui.spacing().item_spacing.x) / 3.).floor();
        let height = if ui.available_width() < 220. {
            24.
        } else {
            28.
        };
        for row in tools.chunks(3) {
            ui.horizontal(|ui| {
                ui.spacing_mut().button_padding.x = 3.;
                for &(tool, label, id) in row {
                    let response = ui.add(
                        egui::Button::selectable(self.tool == tool, label)
                            .min_size(Vec2::new(width, height)),
                    );
                    if response.clicked() {
                        self.tool = tool;
                    }
                    #[cfg(windows)]
                    probe_ui::record(
                        ui.ctx(),
                        format!("mark_{id}"),
                        label,
                        &response,
                        false,
                        true,
                    );
                    #[cfg(not(windows))]
                    let _ = (id, response);
                }
            });
        }
        if before != self.tool {
            self.path.clear();
        }
        if self.tool == Tool::Pen {
            self.kit.controls(ui);
            ui.small(if self.kit.pen().kind == BrushKind::Eraser {
                "只擦除本轮标注 · Ctrl+Z 撤销"
            } else {
                "滚轮调笔宽 · Shift 直线 · Ctrl + 滚轮缩放"
            });
            return;
        }
        if self.tool == Tool::Text {
            let input = ui.add(
                egui::TextEdit::singleline(&mut self.text)
                    .hint_text("输入标注内容")
                    .char_limit(96)
                    .desired_width(ui.available_width()),
            );
            #[cfg(windows)]
            probe_ui::record(
                ui.ctx(),
                "mark_input".into(),
                "输入标注内容",
                &input,
                false,
                true,
            );
            #[cfg(not(windows))]
            let _ = input;
        }
        if self.tool != Tool::Mosaic {
            ui.horizontal(|ui| {
                let compact = ui.available_width() < 198.;
                let side = if compact { 18. } else { 22. };
                ui.spacing_mut().item_spacing.x = if compact { 3. } else { 5. };
                ui.spacing_mut().interact_size = Vec2::splat(side);
                if !compact {
                    ui.label("颜色");
                }
                export_ui::color_button(ui, &mut self.color).on_hover_text("自定义颜色");
                for (name, color) in [
                    ("红", [236, 76, 64]),
                    ("黄", [255, 202, 40]),
                    ("蓝", [45, 123, 247]),
                    ("绿", [17, 175, 127]),
                    ("白", [255; 3]),
                    ("黑", [16; 3]),
                ] {
                    let (rect, response) =
                        ui.allocate_exact_size(Vec2::splat(side), egui::Sense::click());
                    let center = rect.center();
                    let radius = side * 0.37;
                    ui.painter().circle(
                        center,
                        radius,
                        Color32::from_rgb(color[0], color[1], color[2]),
                        egui::Stroke::new(0.7, ui.visuals().weak_text_color()),
                    );
                    if self.color == color || response.hovered() || response.has_focus() {
                        ui.painter().circle_stroke(
                            center,
                            radius + 2.,
                            egui::Stroke::new(1.5, app_theme::palette(ui.ctx()).accent),
                        );
                    }
                    if response.on_hover_text(name).clicked() {
                        self.color = color;
                    }
                }
            });
        }
        if self.tool != Tool::Highlight {
            ui.horizontal(|ui| {
                let (label, value, range) = match self.tool {
                    Tool::Text => ("字号", &mut self.font_size, 8..=128),
                    Tool::Mosaic => ("色块", &mut self.block, 2..=128),
                    _ => ("笔宽", &mut self.width, 1..=64),
                };
                ui.label(label);
                ui.add(egui::DragValue::new(value).range(range).suffix(" px"));
            });
        }
        ui.small(if self.tool == Tool::Text {
            "输入文字后在图片上单击放置。"
        } else {
            "左键拖动画图，右键平移，Ctrl+Z 撤销。"
        });
    }
}

// Read the exact fallback glyphs used by this viewer, including CJK. Request one
// atlas texel per image pixel so exported text is independent of monitor scaling.
pub(super) fn text_shape(ctx: &egui::Context, text: &str, at: Point, size: u32) -> Result<Shape> {
    if text.trim().is_empty() {
        return Err(ToolError::Invalid("请先输入标注内容".into()));
    }
    let density = ctx.pixels_per_point();
    let font = egui::FontId::proportional(size as f32 / density);
    ctx.fonts_mut(|fonts| {
        if !fonts.has_glyphs(&font, text) {
            return Err(ToolError::Invalid("当前字体无法显示部分字符".into()));
        }
        let galley = fonts.layout_no_wrap(text.to_owned(), font, Color32::WHITE);
        let stride = (galley.size().x * density).ceil() as usize + 2;
        let height = (galley.size().y * density).ceil() as usize + 2;
        if stride > 8192 || height > 512 {
            return Err(ToolError::Invalid("文字过长，请减小字号或分段标注".into()));
        }
        let [aw, ah] = fonts.font_image_size();
        let _scratch = light_image_tool::memory::reserve((aw * ah * 4 + stride * height) as u64)?;
        let atlas = fonts.image();
        let mut coverage = vec![0u8; stride * height];
        for row in &galley.rows {
            for glyph in &row.glyphs {
                let uv = glyph.uv_rect;
                let start = (glyph.pos + row.pos.to_vec2() + uv.offset) * density;
                for v in uv.min[1]..uv.max[1] {
                    let y = start.y.round() as isize + (v - uv.min[1]) as isize;
                    if y < 0 || y as usize >= height || v as usize >= ah {
                        continue;
                    }
                    for u in uv.min[0]..uv.max[0] {
                        let x = start.x.round() as isize + (u - uv.min[0]) as isize;
                        if x < 0 || x as usize >= stride || u as usize >= aw {
                            continue;
                        }
                        let opacity = &mut coverage[y as usize * stride + x as usize];
                        *opacity = (*opacity).max(atlas[(u as usize, v as usize)].a());
                    }
                }
            }
        }
        Ok(Shape::Text {
            at,
            stride,
            coverage: coverage.into(),
        })
    })
}

fn bounds(a: Point, b: Point) -> [u32; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[0].abs_diff(b[0]) + 1,
        a[1].abs_diff(b[1]) + 1,
    ]
}

impl ImageApp {
    pub(super) fn open_brush(&mut self) {
        self.enable_annotation();
        self.marks.tool = Tool::Pen;
        self.marks.kit.set_ink();
    }
    pub(super) fn enable_annotation(&mut self) {
        if self.playback.is_some() {
            self.extract_dialog = true;
            return;
        }
        if self.comparison.active() {
            self.close_comparison();
        }
        self.reader.close();
        self.browse.running = false;
        self.clear_selection_for_annotation();
        self.editing = true;
        self.info_open = false;
        self.marks.enabled = true;
    }

    fn clear_selection_for_annotation(&mut self) {
        self.crop_selecting = false;
        self.crop_anchor = None;
        self.inspector.set_alpha_available(false);
        self.marks.path.clear();
    }

    pub(super) fn paint_annotation(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        rect: Rect,
        active: bool,
    ) {
        if !self.marks.enabled || !self.editing {
            return;
        }
        if !active
            || self.loading
            || self.work.is_some()
            || !rect.is_positive()
            || response.dragged_by(egui::PointerButton::Secondary)
        {
            self.marks.path.clear();
            return;
        }
        let [w, h] = self.dimensions();
        let scale = rect.width() / w as f32;
        let point = |pt: Pos2| -> Point {
            let [x, y] = crate::crop_selection::image_point(rect, [w, h], pt).unwrap_or_default();
            [(x as u32).min(w - 1), (y as u32).min(h - 1)]
        };
        let screen = |p: Point| rect.min + Vec2::new(p[0] as f32 + 0.5, p[1] as f32 + 0.5) * scale;
        let painter = ui.painter().with_clip_rect(rect.intersect(response.rect));
        let mouse = ui.input(|i| i.pointer.latest_pos());
        let color = self.marks.ink();
        let stroke = egui::Stroke::new((self.marks.width as f32 * scale).max(1.), color);
        if response.hovered() && mouse.is_some_and(|p| rect.contains(p)) {
            if self.marks.tool == Tool::Pen
                && let Some(at) = mouse
            {
                ui.ctx().set_cursor_icon(egui::CursorIcon::None);
                self.marks.kit.pen().cursor(&painter, at, scale);
            } else {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            }
        }
        if self.marks.tool == Tool::Text {
            if let Some(pos) = mouse.filter(|&p| response.hovered() && rect.contains(p)) {
                if !self.marks.text.is_empty() {
                    painter.text(
                        pos,
                        egui::Align2::LEFT_TOP,
                        &self.marks.text,
                        egui::FontId::proportional(
                            (self.marks.font_size as f32 * scale).clamp(3., 128.),
                        ),
                        color,
                    );
                }
                if response.clicked_by(Primary) {
                    match text_shape(ui.ctx(), &self.marks.text, point(pos), self.marks.font_size) {
                        Ok(shape) => self.commit_mark(shape, ui.ctx()),
                        Err(e) => self.error = Some(e.to_string()),
                    }
                }
            }
            return;
        }
        if response.clicked_by(Primary)
            && self.marks.tool == Tool::Pen
            && let Some(pos) = mouse.filter(|&p| rect.contains(p))
        {
            self.commit_mark(self.marks.kit.pen().shape(&[point(pos)]), ui.ctx());
            return;
        }
        if response.drag_started_by(Primary) {
            self.marks.path.clear();
            if let Some(origin) = ui
                .input(|i| i.pointer.press_origin())
                .filter(|&p| rect.contains(p))
            {
                self.marks.path.push(point(origin));
            }
        }
        let Some(&start) = self.marks.path.first() else {
            return;
        };
        let Some(pos) = mouse else {
            self.marks.path.clear();
            return;
        };
        let end = point(pos);
        if self.marks.tool == Tool::Pen {
            self.marks
                .kit
                .pen()
                .track(ui, &mut self.marks.path, end, point);
        }
        let a = screen(start);
        let b = screen(end);
        let region = Rect::from_two_pos(a, b);
        match self.marks.tool {
            Tool::Arrow => {
                painter.line_segment([a, b], stroke);
                for wing in arrow_wings(start, end, self.marks.width) {
                    painter.line_segment(
                        [
                            b,
                            rect.min + Vec2::new(wing[0] + 0.5, wing[1] + 0.5) * scale,
                        ],
                        stroke,
                    );
                }
            }
            Tool::Pen => {
                self.marks
                    .kit
                    .pen()
                    .draw(&painter, &self.marks.path, scale, screen);
            }
            Tool::Rectangle => {
                painter.rect_stroke(region, 0., stroke, egui::StrokeKind::Middle);
            }
            Tool::Highlight => {
                painter.rect_filled(
                    region,
                    0.,
                    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 96),
                );
            }
            Tool::Mosaic => {
                if let Some(pixels) = &self.pixels {
                    let [x, y, rw, rh] = bounds(start, end);
                    let block = self.marks.block.max(rw.max(rh).div_ceil(60));
                    for j in (y..y + rh).step_by(block as usize) {
                        for i in (x..x + rw).step_by(block as usize) {
                            let p = pixels.get_pixel(i, j);
                            let rect = Rect::from_min_size(
                                screen([i, j]) - Vec2::splat(scale * 0.5),
                                Vec2::new(
                                    (x + rw - i).min(block) as f32,
                                    (y + rh - j).min(block) as f32,
                                ) * scale,
                            );
                            painter.rect_filled(
                                rect,
                                0.,
                                Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3]),
                            );
                        }
                    }
                }
                painter.rect_stroke(
                    region,
                    0.,
                    egui::Stroke::new(1., Color32::WHITE),
                    egui::StrokeKind::Inside,
                );
            }
            Tool::Text => unreachable!(),
        }
        if response.drag_stopped_by(Primary) {
            let path = std::mem::take(&mut self.marks.path);
            if start == end && self.marks.tool != Tool::Pen {
                return;
            }
            let shape = match self.marks.tool {
                Tool::Arrow => Shape::Arrow(start, end),
                Tool::Pen => self.marks.kit.pen().shape(&path),
                Tool::Rectangle => Shape::Rectangle(bounds(start, end)),
                Tool::Highlight => Shape::Highlight(bounds(start, end)),
                Tool::Mosaic => Shape::Mosaic(bounds(start, end)),
                Tool::Text => unreachable!(),
            };
            self.commit_mark(shape, ui.ctx());
        } else if !response.dragged_by(Primary) {
            self.marks.path.clear();
        }
    }
    fn commit_mark(&mut self, shape: Shape, ctx: &egui::Context) {
        let (color, width) = match &shape {
            Shape::Brush { kind, .. } => {
                if *kind == BrushKind::Eraser
                    && self
                        .pixels
                        .as_ref()
                        .and_then(|p| self.marks.background(p))
                        .is_none()
                {
                    self.toast(ctx, "当前没有可擦除的标注");
                    return;
                }
                let pen = self.marks.kit.pen();
                (pen.color, pen.width)
            }
            Shape::Mosaic(_) => (self.marks.color, self.marks.block),
            _ => (self.marks.color, self.marks.width),
        };
        self.start_edit(
            EditOp::Annotate(Mark {
                shape,
                color,
                width,
            }),
            ctx,
        );
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backdrop_follows_undo_but_never_another_image_of_the_same_size() {
        let image = || Arc::new(Pixels::from_image(image::RgbaImage::new(30, 20)).unwrap());
        let (original, one, two, other) = (image(), image(), image(), image());
        let mut tools = Tools::default();
        tools.remember(&original, &one);
        tools.remember(&one, &two);
        assert!(Arc::ptr_eq(&tools.background(&one).unwrap(), &original));
        assert!(Arc::ptr_eq(&tools.background(&two).unwrap(), &original));
        assert!(tools.background(&other).is_none());
        tools.clear_backdrop();
        assert!(tools.background(&two).is_none());
    }

    #[test]
    fn text_is_rasterized_at_document_resolution_with_real_glyph_coverage() {
        let ctx = egui::Context::default();
        configure(&ctx);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let text = if cfg!(windows) {
                "中文标注 123"
            } else {
                "Photo 123"
            };
            let Shape::Text {
                coverage, stride, ..
            } = text_shape(ui.ctx(), text, [1, 1], 34).unwrap()
            else {
                panic!()
            };
            assert!(stride > 80);
            assert!(coverage.iter().any(|&a| a > 200));
            assert!(coverage.iter().any(|&a| a > 0 && a < 255));
            assert!(text_shape(ui.ctx(), " ", [1, 1], 24).is_err());
        });
        output.textures_delta.clear();
    }
}
