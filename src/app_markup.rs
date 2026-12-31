//! Editable vector marks shared by the screenshot overlay and image tools.
//! Positions stay in source coordinates until the user explicitly flattens a copy.
use super::*;
#[path = "markup/icons.rs"]
mod icons;
#[cfg(windows)]
pub(super) use icons::icon as tool_icon;
#[path = "markup/number.rs"]
mod number;
#[path = "markup/preview.rs"]
mod preview;
use egui::{Stroke, StrokeKind};
use light_image_tool::{
    Result,
    annotation::{BrushKind, MAX_POINTS, Mark, Point, Shape},
    memory::{self, Pixels},
};
pub(super) use preview::region;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Tool {
    #[default]
    Select,
    Box,
    Oval,
    Arrow,
    Both,
    Dash,
    Pen,
    Number,
    Text,
    Tint,
    Block,
    Blur,
    Cover,
}
impl Tool {
    pub(super) const ALL: [(Self, &'static str); 13] = [
        (Self::Select, "选择"),
        (Self::Box, "方框"),
        (Self::Oval, "椭圆"),
        (Self::Arrow, "箭头"),
        (Self::Both, "双向"),
        (Self::Dash, "虚线"),
        (Self::Pen, "画笔"),
        (Self::Number, "序号"),
        (Self::Text, "文字"),
        (Self::Tint, "高亮"),
        (Self::Block, "马赛克"),
        (Self::Blur, "模糊"),
        (Self::Cover, "遮盖"),
    ];
    fn is_text(self) -> bool {
        matches!(self, Self::Text | Self::Number)
    }

    fn constrain(self, start: Point, point: Point, size: Point) -> Point {
        let delta = [
            point[0] as i32 - start[0] as i32,
            point[1] as i32 - start[1] as i32,
        ];
        let [x, y] = delta.map(i32::unsigned_abs);
        if matches!(self, Self::Arrow | Self::Both | Self::Dash) {
            if x * 1000 < y * 414 {
                return [start[0], point[1]];
            }
            if y * 1000 < x * 414 {
                return [point[0], start[1]];
            }
        } else if !matches!(self, Self::Box | Self::Oval) {
            return point;
        }
        let available = |i: usize| {
            if delta[i] < 0 {
                start[i]
            } else {
                size[i] - 1 - start[i]
            }
        };
        let d = x.max(y).min(available(0)).min(available(1));
        std::array::from_fn(|i| {
            if delta[i] < 0 {
                start[i] - d
            } else {
                start[i] + d
            }
        })
    }
}

#[derive(Clone)]
struct Layer {
    brush: brush_ui::Pen,
    tool: Tool,
    color: [u8; 3],
    width: u32,
    text: String,
    points: Vec<Point>,
}
impl Layer {
    fn endpoints(&self) -> (Point, Point) {
        (self.points[0], *self.points.last().unwrap())
    }
    fn rect(&self) -> [u32; 4] {
        let [mut x, mut y] = self.points[0];
        if self.tool == Tool::Number {
            return [x, y, self.width, self.width];
        }
        let [mut r, mut b] = [x, y];
        for &[i, j] in &self.points {
            x = x.min(i);
            y = y.min(j);
            r = r.max(i);
            b = b.max(j);
        }
        if self.tool.is_text() {
            r = x + self.width
                * self
                    .text
                    .lines()
                    .map(|l| l.chars().count() as u32)
                    .max()
                    .unwrap_or(1);
            b = y + self.width * 3 / 2 * self.text.lines().count().max(1) as u32;
        }
        [x, y, r + 1 - x, b + 1 - y]
    }
    fn shift(&mut self, delta: Vec2, size: [u32; 2]) {
        let [x, y, w, h] = self.rect();
        let dx = (delta.x.round() as i32)
            .clamp(-(x as i32), size[0].saturating_sub(w) as i32 - x as i32);
        let dy = (delta.y.round() as i32)
            .clamp(-(y as i32), size[1].saturating_sub(h) as i32 - y as i32);
        for p in &mut self.points {
            p[0] = p[0].saturating_add_signed(dx);
            p[1] = p[1].saturating_add_signed(dy);
        }
    }
    fn commands(&self, ctx: &egui::Context) -> Result<Vec<Mark>> {
        let (a, b) = self.endpoints();
        let bounds = self.rect();
        let make = |shape| Mark {
            shape,
            color: self.color,
            width: self.width,
        };
        let single = match self.tool {
            Tool::Box => Shape::Rectangle(bounds),
            Tool::Pen => self.brush.shape(&self.points),
            Tool::Arrow => Shape::Arrow(a, b),
            Tool::Both => return Ok(vec![make(Shape::Arrow(a, b)), make(Shape::Arrow(b, a))]),
            Tool::Text => annotation_ui::text_shape(ctx, &self.text, a, self.width)?,
            Tool::Number => return number::marks(ctx, self),
            Tool::Oval => {
                let [x, y, w, h] = bounds;
                let n = (w.max(h) * 2).clamp(32, 4096);
                Shape::Pen(
                    (0..=n)
                        .map(|i| {
                            let angle = std::f32::consts::TAU * i as f32 / n as f32;
                            [
                                x + ((w - 1) as f32 * (1. + angle.cos()) * 0.5).round() as u32,
                                y + ((h - 1) as f32 * (1. + angle.sin()) * 0.5).round() as u32,
                            ]
                        })
                        .collect(),
                )
            }
            Tool::Dash => {
                let start = Pos2::new(a[0] as f32, a[1] as f32);
                let end = Pos2::new(b[0] as f32, b[1] as f32);
                let len = start.distance(end).max(1.);
                let at = |n: u32| {
                    let q = start.lerp(end, (n as f32 / len).min(1.));
                    [q.x.round() as u32, q.y.round() as u32]
                };
                let step = self.width * 4 + 6;
                return Ok((0..len.ceil() as u32)
                    .step_by(step as usize)
                    .map(|n| make(Shape::Pen(vec![at(n), at(n + step / 2)])))
                    .collect());
            }
            Tool::Tint => Shape::Highlight(bounds),
            Tool::Block => Shape::Mosaic(bounds),
            Tool::Blur => Shape::Blur(bounds),
            Tool::Cover => Shape::Cover(bounds),
            Tool::Select => return Ok(vec![]),
        };
        Ok(vec![make(single)])
    }
}

pub(super) fn flatten(src: &Pixels, commands: &[Mark], token: &Cancellation) -> Result<Pixels> {
    region(
        src,
        light_image_tool::recognition::Zone::new(0, 0, src.width(), src.height()),
        commands,
        token,
    )
}

#[derive(Default)]
pub(super) struct Board {
    kit: brush_ui::Kit,
    pub tool: Tool,
    revision: u64,
    filter: preview::Preview,
    layers: Vec<Layer>,
    undo: Vec<Vec<Layer>>,
    redo: Vec<Vec<Layer>>,
    selected: Option<usize>,
    drawing: Option<Layer>,
    moving: Option<(Pos2, Layer)>,
    pub text: String,
    color: Option<[u8; 3]>,
    width: Option<u32>,
    canvas: Option<Point>,
    pub error: Option<String>,
}
impl Board {
    #[cfg(windows)]
    pub(super) fn demo_annotations(&mut self, size: Point) {
        // The isolated viewer fixture uses a table with a revised price.
        let at = |x: u32, y: u32| [x * size[0] / 100, y * size[1] / 100];
        self.choose(Tool::Arrow);
        for (tool, width, points) in [
            (Tool::Box, 4, vec![at(76, 42), at(91, 55)]),
            (Tool::Arrow, 4, vec![at(64, 61), at(74, 50)]),
            (Tool::Number, 40, vec![number::origin(at(62, 63), 40, size)]),
        ] {
            self.layers.push(Layer {
                brush: Default::default(),
                tool,
                width,
                points,
                color: [235, 70, 54],
                text: if tool == Tool::Number {
                    "1".into()
                } else {
                    String::new()
                },
            });
        }
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn empty(&self) -> bool {
        self.layers.is_empty() && self.drawing.is_none()
    }
    pub fn active_drag(&self) -> bool {
        self.drawing.is_some() || self.moving.is_some()
    }
    pub fn choose(&mut self, tool: Tool) {
        if self.tool != tool {
            self.width = None;
        }
        self.tool = tool;
        self.selected = None;
        self.drawing = None;
        self.moving = None;
        self.error = None;
    }
    pub fn commands(&self, ctx: &egui::Context) -> Result<Vec<Mark>> {
        let mut out = Vec::new();
        let mut bytes = 0;
        for layer in &self.layers {
            for mark in layer.commands(ctx)? {
                if let Shape::Text { coverage, .. } = &mark.shape {
                    bytes += coverage.len();
                }
                if bytes > 16 * 1024 * 1024 || out.len() > 16384 {
                    return Err(ToolError::Invalid("标注过多，请先合成再编辑".into()));
                }
                out.push(mark);
            }
        }
        Ok(out)
    }
    fn checkpoint(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.filter.invalidate();
        self.redo.clear();
        self.undo.push(self.layers.clone());
        while self.undo.len() > 32
            || self
                .undo
                .iter()
                .flatten()
                .map(|l| l.points.len())
                .sum::<usize>()
                > 400_000
                && self.undo.len() > 1
        {
            self.undo.remove(0);
        }
    }
    #[cfg(windows)]
    pub(super) fn can_undo(&self, redo: bool) -> bool {
        if redo {
            !self.redo.is_empty()
        } else {
            !self.undo.is_empty()
        }
    }
    pub fn undo(&mut self, redo: bool) {
        let (from, to) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if let Some(old) = from.pop() {
            self.revision = self.revision.wrapping_add(1);
            self.filter.invalidate();
            to.push(std::mem::replace(&mut self.layers, old));
            self.choose(if self.tool == Tool::Pen {
                Tool::Pen
            } else {
                Tool::Select
            });
        }
    }
    fn remove(&mut self) {
        if let Some(i) = self.selected.take() {
            self.checkpoint();
            self.layers.remove(i);
            for (number, layer) in self
                .layers
                .iter_mut()
                .filter(|l| l.tool == Tool::Number)
                .enumerate()
            {
                layer.text = (number + 1).to_string();
            }
            self.moving = None;
        }
    }
    pub fn options(&mut self, ui: &mut egui::Ui) {
        let selected = self.selected.and_then(|i| self.layers.get(i));
        let tool = selected.map_or(self.tool, |l| l.tool);
        if tool == Tool::Pen {
            if let Some(i) = self.selected {
                let mut brush = self.layers[i].brush;
                ui.horizontal_wrapped(|ui| {
                    if brush.kind != BrushKind::Eraser {
                        brush.palette(ui);
                    }
                    if ui.small_button("删除这笔").clicked() {
                        self.remove();
                    }
                });
                brush.sizes(ui);
                if self.selected == Some(i) && self.layers[i].brush != brush {
                    self.checkpoint();
                    let layer = &mut self.layers[i];
                    layer.brush = brush;
                    layer.width = brush.width;
                    layer.color = brush.color;
                }
            } else {
                self.kit.controls(ui);
            }
            if let Some(message) = &self.error {
                ui.colored_label(app_theme::palette(ui.ctx()).error, message);
            }
            return;
        }
        let mut color = selected
            .map(|l| l.color)
            .or(self.color)
            .unwrap_or([235, 70, 54]);
        let mut width = selected
            .map(|l| l.width)
            .or(self.width)
            .unwrap_or(match tool {
                Tool::Number => 32,
                Tool::Text => 24,
                Tool::Block => 14,
                Tool::Blur => 8,
                _ => 4,
            });
        let mut text = selected
            .map(|l| l.text.clone())
            .unwrap_or_else(|| self.text.clone());
        let before = (color, width, text.clone());
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(5., 4.);
            if tool == Tool::Select {
                ui.weak("点选标注后拖动，按 Delete 删除");
                return;
            }
            if !matches!(tool, Tool::Block | Tool::Blur) {
                for (c, name) in [
                    ([235, 70, 54], "红色"),
                    ([253, 181, 40], "琥珀色"),
                    ([38, 125, 255], "蓝色"),
                    ([14, 170, 118], "绿色"),
                    ([255; 3], "白色"),
                    ([20; 3], "黑色"),
                ] {
                    let (r, res) = ui.allocate_exact_size(Vec2::splat(23.), egui::Sense::click());
                    ui.painter().circle(
                        r.center(),
                        7.5,
                        Color32::from_rgb(c[0], c[1], c[2]),
                        Stroke::new(0.8, ui.visuals().weak_text_color()),
                    );
                    if color == c || res.hovered() {
                        ui.painter().circle_stroke(
                            r.center(),
                            10.,
                            Stroke::new(1.5, app_theme::palette(ui.ctx()).accent),
                        );
                    }
                    if res
                        .on_hover_text(name)
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        color = c;
                    }
                }
            }
            if !matches!(tool, Tool::Tint | Tool::Cover) {
                ui.add(
                    egui::DragValue::new(&mut width)
                        .range(match tool {
                            Tool::Number => 16..=96,
                            Tool::Text => 8..=96,
                            _ => 1..=48,
                        })
                        .suffix(" px"),
                );
            }
            if self.selected.is_some() && ui.small_button("删除").clicked() {
                self.remove();
            }
        });
        if tool == Tool::Text {
            ui.add(
                egui::TextEdit::multiline(&mut text)
                    .desired_rows(2)
                    .desired_width(ui.available_width())
                    .char_limit(256)
                    .hint_text("输入文字后单击放置"),
            );
        }
        if before != (color, width, text.clone())
            && let Some(i) = self.selected
        {
            self.checkpoint();
            let l = &mut self.layers[i];
            if tool == Tool::Number
                && let Some(size) = self.canvas
            {
                let center = l.points[0].map(|v| v + l.width / 2);
                width = width.min(size[0]).min(size[1]);
                l.points[0] = number::origin(center, width, size);
            }
            l.width = width;
            l.color = color;
            l.text.clone_from(&text);
        }
        if self.selected.is_none() {
            self.color = Some(color);
            self.width = Some(width);
            self.text = text;
        }
        if let Some(msg) = &self.error {
            ui.colored_label(app_theme::palette(ui.ctx()).error, msg);
        }
    }

    pub fn input(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        map: selection::Map,
        enabled: bool,
        source: &Arc<Pixels>,
        zone: light_image_tool::recognition::Zone,
    ) {
        self.canvas = Some(map.size);
        let screen = map.rect;
        let pos = ui.input(|i| i.pointer.latest_pos());
        if enabled
            && self.tool == Tool::Pen
            && response.hovered()
            && !egui::Popup::is_any_open(ui.ctx())
            && pos.is_some_and(|at| screen.contains(at))
            && !self.active_drag()
        {
            self.kit.adjust(ui);
        }
        let point = |p: Pos2| {
            let p = map.point(p);
            [
                (p.x.floor() as u32).min(map.size[0] - 1),
                (p.y.floor() as u32).min(map.size[1] - 1),
            ]
        };
        let start = ui
            .input(|i| i.pointer.press_origin())
            .or(pos)
            .filter(|p| screen.contains(*p));
        if enabled && !ui.ctx().text_edit_focused() {
            if ui.input(|i| i.key_pressed(egui::Key::Delete)) {
                self.remove();
            }
            if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Z)) {
                self.undo(ui.input(|i| i.modifiers.shift));
            }
            if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Y)) {
                self.undo(true);
            }
        }
        if enabled
            && !egui::Popup::is_any_open(ui.ctx())
            && let Some(origin) = start
            && (response.drag_started_by(egui::PointerButton::Primary)
                || response.clicked_by(egui::PointerButton::Primary))
        {
            let at = point(origin);
            self.error = None;
            if self.tool == Tool::Select {
                self.selected = self.layers.iter().rposition(|l| {
                    let [x, y, w, h] = l.rect();
                    map.project(light_image_tool::recognition::Zone::new(x, y, w, h))
                        .expand(5.)
                        .contains(origin)
                });
                if let Some(i) = self.selected
                    && response.drag_started()
                {
                    self.checkpoint();
                    self.moving = Some((map.point(origin), self.layers[i].clone()));
                }
            } else if self.tool == Tool::Pen
                && self.kit.pen().kind == BrushKind::Eraser
                && self.layers.is_empty()
            {
                self.error = Some("当前没有可擦除的标注".into());
            } else if self.layers.len() >= 128 {
                self.error = Some("一张图最多放置 128 处标注".into());
            } else if self.tool == Tool::Text && self.text.trim().is_empty() {
                self.error = Some("请先输入文字".into());
            } else if self.tool == Tool::Number && map.size[0].min(map.size[1]) < 16 {
                self.error = Some("至少需要 16 × 16 像素才可放置序号".into());
            } else if response.drag_started() || self.tool.is_text() || self.tool == Tool::Pen {
                let text = match self.tool {
                    Tool::Number => format!(
                        "{}",
                        self.layers
                            .iter()
                            .filter(|l| l.tool == Tool::Number)
                            .count()
                            + 1
                    ),
                    Tool::Text => self.text.clone(),
                    _ => String::new(),
                };
                let brush = self.kit.pen();
                self.drawing = Some(Layer {
                    brush,
                    tool: self.tool,
                    color: if self.tool == Tool::Pen {
                        brush.color
                    } else {
                        self.color.unwrap_or([235, 70, 54])
                    },
                    width: if self.tool == Tool::Pen {
                        brush.width
                    } else if self.tool == Tool::Number {
                        self.width
                            .unwrap_or(32)
                            .clamp(16, map.size[0].min(map.size[1]))
                    } else {
                        self.width.unwrap_or(4)
                    },
                    text,
                    points: vec![at],
                });
            }
        }
        let down = ui.input(|i| i.pointer.primary_down());
        if let Some(p) = pos {
            if let Some((at, original)) = &self.moving
                && let Some(i) = self.selected
            {
                self.layers[i] = original.clone();
                self.layers[i].shift(map.point(p) - *at, map.size);
            }
            if let Some(l) = &mut self.drawing {
                if l.tool == Tool::Pen {
                    l.brush.track(ui, &mut l.points, point(p), point);
                } else {
                    let q = if ui.input(|i| i.modifiers.shift) {
                        l.tool.constrain(l.points[0], point(p), map.size)
                    } else {
                        point(p)
                    };
                    if l.tool == Tool::Number {
                        l.points[0] = number::origin(q, l.width, map.size);
                    } else if l.tool == Tool::Text {
                        l.points[0] = q;
                    } else {
                        l.points.truncate(1);
                    }
                    if l.points.len() < MAX_POINTS && l.points.last() != Some(&q) {
                        l.points.push(q);
                    }
                }
            }
        }
        if !down {
            self.moving = None;
            if let Some(l) = self.drawing.take()
                && (l.points.len() > 1 || l.tool.is_text() || l.tool == Tool::Pen)
            {
                self.checkpoint();
                self.layers.push(l);
            }
        }
        self.update_preview(ui.ctx(), source, zone);
        self.draw(ui, map);
        if enabled
            && self.tool == Tool::Pen
            && response.hovered()
            && !egui::Popup::is_any_open(ui.ctx())
            && let Some(at) = pos.filter(|at| screen.contains(*at))
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
            self.kit.pen().cursor(
                &ui.painter_at(screen),
                at,
                screen.width() / map.size[0] as f32,
            );
        }
    }
    pub(super) fn draw(&mut self, ui: &egui::Ui, map: selection::Map) {
        let preview = self.paint_preview(ui, map.rect);
        let p = ui.painter_at(map.rect);
        let pixel = map.rect.size() / Vec2::new(map.size[0] as f32, map.size[1] as f32);
        let scale = pixel.min_elem();
        let pt = |v: Point| map.rect.min + Vec2::new(v[0] as f32, v[1] as f32) * pixel;
        for (i, l) in self.layers.iter().chain(&self.drawing).enumerate() {
            let [x, y, w, h] = l.rect();
            let r = map.project(light_image_tool::recognition::Zone::new(x, y, w, h));
            let (a, b) = l.endpoints();
            let rgb = Color32::from_rgb(l.color[0], l.color[1], l.color[2]);
            let stroke = Stroke::new((l.width as f32 * scale).max(1.), rgb);
            if !preview || i >= self.layers.len() {
                match l.tool {
                    Tool::Box => {
                        p.rect_stroke(r, 0., stroke, StrokeKind::Middle);
                    }
                    Tool::Oval => {
                        p.add(egui::Shape::ellipse_stroke(
                            r.center(),
                            r.size() / 2.,
                            stroke,
                        ));
                    }
                    Tool::Arrow | Tool::Both => {
                        for (start, end) in [(a, b), (b, a)] {
                            p.line_segment([pt(start), pt(end)], stroke);
                            for wing in
                                light_image_tool::annotation::arrow_wings(start, end, l.width)
                            {
                                p.line_segment(
                                    [pt(end), map.rect.min + Vec2::new(wing[0], wing[1]) * pixel],
                                    stroke,
                                );
                            }
                            if l.tool == Tool::Arrow {
                                break;
                            }
                        }
                    }
                    Tool::Dash => {
                        let d = scale * (l.width * 2 + 3) as f32;
                        p.extend(egui::Shape::dashed_line(
                            &[pt(a), pt(b)],
                            stroke,
                            d.max(2.),
                            d.max(2.),
                        ));
                    }
                    Tool::Pen => {
                        l.brush.draw(&p, &l.points, scale, |q| pt(q) + pixel * 0.5);
                    }
                    Tool::Tint => {
                        p.rect_filled(r, 0., rgb.gamma_multiply(0.38));
                    }
                    Tool::Number => number::draw(&p, r, l),
                    Tool::Text => {
                        p.text(
                            pt(a),
                            egui::Align2::LEFT_TOP,
                            &l.text,
                            egui::FontId::proportional((l.width as f32 * scale).clamp(2., 240.)),
                            rgb,
                        );
                    }
                    Tool::Cover => {
                        p.rect_filled(r, 0., rgb);
                    }
                    Tool::Block | Tool::Blur => {
                        p.rect_filled(r, 1., Color32::from_gray(91));
                        p.with_clip_rect(r.intersect(p.clip_rect())).text(
                            r.center(),
                            egui::Align2::CENTER_CENTER,
                            if l.tool == Tool::Blur {
                                "模糊"
                            } else {
                                "马赛克"
                            },
                            egui::FontId::proportional(12.),
                            Color32::WHITE,
                        );
                    }
                    Tool::Select => {}
                }
            }
            if self.selected == Some(i) {
                p.rect_stroke(
                    r.expand(4.),
                    2.,
                    Stroke::new(1.5, app_theme::palette(ui.ctx()).accent),
                    StrokeKind::Outside,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constrained_marks_snap_to_axes_and_keep_their_extent_in_bounds() {
        let size = [700, 480];
        let a = [200, 230];
        assert_eq!(Tool::Arrow.constrain(a, [500, 208], size), [500, 230]);
        assert_eq!(Tool::Both.constrain(a, [155, 440], size), [200, 440]);
        assert_eq!(Tool::Dash.constrain(a, [70, 156], size), [70, 100]);
        assert_eq!(Tool::Box.constrain(a, [50, 479], size), [0, 430]);
        assert_eq!(Tool::Oval.constrain(a, [699, 390], size), [449, 479]);
        assert_eq!(Tool::Cover.constrain(a, [410, 297], size), [410, 297]);
        assert_eq!(Tool::Pen.constrain(a, [410, 297], size), [410, 297]);
    }
}
