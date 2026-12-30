//! Shared brush presets for the image editor, screenshot and layer editor.
use super::*;
use egui::{Stroke, StrokeKind};
use light_image_tool::annotation::{BrushKind, MAX_POINTS, Point, Shape};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Pen {
    pub kind: BrushKind,
    pub width: u32,
    pub color: [u8; 3],
    alpha: u8,
    smooth: bool,
}
impl Default for Pen {
    fn default() -> Self {
        Self {
            kind: BrushKind::Ink,
            width: 5,
            color: [227, 65, 64],
            alpha: 100,
            smooth: true,
        }
    }
}

pub(super) struct Kit {
    presets: [Pen; 4],
    current: usize,
}

impl Default for Kit {
    fn default() -> Self {
        Self {
            presets: [
                Pen::default(),
                Pen {
                    kind: BrushKind::Marker,
                    color: [255, 215, 32],
                    width: 24,
                    alpha: 54,
                    ..Default::default()
                },
                Pen {
                    kind: BrushKind::Line,
                    color: [30, 117, 235],
                    width: 4,
                    ..Default::default()
                },
                Pen {
                    kind: BrushKind::Eraser,
                    width: 28,
                    ..Default::default()
                },
            ],
            current: 0,
        }
    }
}

const LABELS: [(&str, &str); 4] = [
    ("铅笔", "自由绘制，单击可点出圆点"),
    ("荧光", "荧光笔 · 标记重点，保留深色文字"),
    ("直线", "直线笔 · 按住 Shift 吸附到 45°"),
    ("橡皮", "橡皮擦 · 局部还原本轮标注前的画面"),
];
impl Kit {
    pub fn pen(&self) -> Pen {
        self.presets[self.current]
    }
    pub fn set_ink(&mut self) {
        self.current = 0;
    }
    pub fn controls(&mut self, ui: &mut egui::Ui) {
        let colors = app_theme::palette(ui.ctx());
        let wide = ui.available_width() >= 455.;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.;
            let w = ((ui.available_width() - 6.) / 4.).floor().clamp(36., 64.);
            for (index, (name, help)) in LABELS.iter().enumerate() {
                let active = index == self.current;
                let (rect, res) = ui.allocate_exact_size(Vec2::new(w, 29.), egui::Sense::click());
                res.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::SelectableLabel,
                        ui.is_enabled(),
                        active,
                        *name,
                    )
                });
                let fg = if active { colors.accent } else { colors.text };
                let fill = if active {
                    colors.selected
                } else if res.hovered() {
                    colors.hover
                } else {
                    colors.panel
                };
                ui.painter().rect(
                    rect,
                    6.,
                    fill,
                    if res.has_focus() {
                        Stroke::new(1.5, colors.accent)
                    } else {
                        Stroke::NONE
                    },
                    StrokeKind::Inside,
                );
                let mut at = rect.center();
                if w >= 49. {
                    let c = at - Vec2::new(14., 0.);
                    let a = c + Vec2::new(-4., 4.);
                    let b = c + Vec2::new(4., -4.);
                    match index {
                        0 => {
                            ui.painter().line_segment([a, b], Stroke::new(2.3, fg));
                            ui.painter()
                                .circle_filled(a - Vec2::new(1.3, -1.3), 0.9, fg);
                        }
                        1 => {
                            ui.painter().line_segment([a, b], Stroke::new(5., fg));
                            ui.painter()
                                .hline(c.x - 6.0..=c.x + 5., c.y + 6., Stroke::new(1., fg));
                        }
                        2 => {
                            ui.painter().line_segment([a, b], Stroke::new(1.35, fg));
                            for q in [a, b] {
                                ui.painter().circle_filled(q, 1.9, fg);
                            }
                        }
                        _ => {
                            let d = Vec2::splat(2.6);
                            ui.painter().add(egui::Shape::closed_line(
                                vec![a - d, b - d, b + d, a + d],
                                Stroke::new(1.3, fg),
                            ));
                            ui.painter()
                                .line_segment([c - d, c + d], Stroke::new(1.3, fg));
                        }
                    }
                    at.x += 7.;
                }
                ui.painter().text(
                    at,
                    egui::Align2::CENTER_CENTER,
                    *name,
                    egui::FontId::proportional(12.5),
                    fg,
                );
                #[cfg(windows)]
                probe_ui::record(
                    ui.ctx(),
                    format!("brush_{index}"),
                    name,
                    &res,
                    active,
                    ui.is_enabled(),
                );
                if res
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(*help)
                    .clicked()
                {
                    self.current = index;
                }
            }
            if wide {
                ui.add_space(6.);
                self.presets[self.current].palette(ui);
            }
        });
        let pen = &mut self.presets[self.current];
        if !wide && pen.kind != BrushKind::Eraser {
            ui.horizontal(|ui| pen.palette(ui));
        }
        pen.sizes(ui);
    }

    pub fn adjust(&mut self, ui: &egui::Ui) -> bool {
        let delta = ui.input(|i| {
            if i.modifiers.command || i.modifiers.alt {
                0.
            } else {
                i.events
                    .iter()
                    .filter_map(|event| match event {
                        egui::Event::MouseWheel { delta, .. } => Some(delta.y),
                        _ => None,
                    })
                    .sum::<f32>()
            }
        });
        if delta.abs() < 0.01 {
            return false;
        }
        let pen = &mut self.presets[self.current];
        let step = if pen.width > 18 { 2 } else { 1 };
        pen.width = pen
            .width
            .saturating_add_signed(if delta > 0. { step } else { -step })
            .clamp(1, 128);
        true
    }
}

impl Pen {
    pub fn palette(&mut self, ui: &mut egui::Ui) {
        if self.kind == BrushKind::Eraser {
            return;
        }
        let theme = app_theme::palette(ui.ctx());
        ui.spacing_mut().item_spacing.x = 3.;
        let side = ((ui.available_width() - 18.) / 7.).floor().clamp(16., 23.);
        ui.spacing_mut().interact_size = Vec2::splat(side);
        for (c, name) in [
            ([227, 65, 64], "朱红"),
            ([255, 215, 32], "柠黄"),
            ([13, 165, 119], "青绿"),
            ([30, 117, 235], "蓝色"),
            ([31, 38, 50], "墨黑"),
            ([255; 3], "白色"),
        ] {
            let (r, res) = ui.allocate_exact_size(Vec2::splat(side), egui::Sense::click());
            let color = Color32::from_rgb(c[0], c[1], c[2]);
            res.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::SelectableLabel,
                    ui.is_enabled(),
                    self.color == c,
                    name,
                )
            });
            ui.painter().circle(
                r.center(),
                side * 0.35,
                color,
                Stroke::new(0.7, theme.border),
            );
            if self.color == c || res.hovered() || res.has_focus() {
                ui.painter()
                    .circle_stroke(r.center(), side * 0.45, Stroke::new(1.5, theme.accent));
            }
            if res
                .on_hover_text(name)
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                self.color = c;
            }
        }
        export_ui::color_button(ui, &mut self.color).on_hover_text("自定义颜色");
    }

    pub fn sizes(&mut self, ui: &mut egui::Ui) {
        let colors = app_theme::palette(ui.ctx());
        let available = ui.available_width();
        let inline = available >= 416.;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(4., 5.);
            ui.spacing_mut().interact_size.y = 24.;
            if available >= 202. {
                ui.weak("笔宽");
            }
            let side = ((available - 74.) / 4.).floor().clamp(17., 23.);
            let widths = match self.kind {
                BrushKind::Marker | BrushKind::Eraser => [8, 16, 24, 40],
                _ => [2, 5, 9, 16],
            };
            for (i, v) in widths.into_iter().enumerate() {
                let (r, response) = ui.allocate_exact_size(Vec2::splat(side), egui::Sense::click());
                let selected = self.width == v;
                let name = format!("{v} px");
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::SelectableLabel,
                        ui.is_enabled(),
                        selected,
                        &name,
                    )
                });
                if selected || response.hovered() || response.has_focus() {
                    ui.painter().rect_filled(
                        r,
                        5.,
                        if selected {
                            colors.selected
                        } else {
                            colors.hover
                        },
                    );
                }
                ui.painter().circle_filled(
                    r.center(),
                    1.5 + i as f32 * 1.55,
                    if selected { colors.accent } else { colors.text },
                );
                if response
                    .on_hover_text(name)
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    self.width = v;
                }
            }
            ui.add(
                egui::DragValue::new(&mut self.width)
                    .range(1..=128)
                    .suffix(" px"),
            )
            .on_hover_text("笔宽 · 在画面上滚动滚轮调整");
            if inline {
                ui.add_space(10.);
                self.finish_controls(ui);
            }
        });
        if !inline {
            ui.horizontal(|ui| self.finish_controls(ui));
        }
    }

    fn finish_controls(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.x = 5.;
        if self.kind != BrushKind::Eraser {
            ui.weak(if ui.available_width() < 182. {
                "浓度"
            } else {
                "不透明度"
            });
            ui.add(
                egui::DragValue::new(&mut self.alpha)
                    .range(1..=100)
                    .suffix("%"),
            );
            ui.add_space(5.);
        }
        if self.kind != BrushKind::Line {
            ui.checkbox(&mut self.smooth, "平滑")
                .on_hover_text("减轻手绘时的细小抖动");
        }
    }
    fn alpha(self) -> u8 {
        ((u16::from(self.alpha) * 255 + 50) / 100) as u8
    }
    fn path(self, points: &[Point]) -> Vec<Point> {
        if !self.smooth || self.kind == BrushKind::Line || points.len() < 3 {
            return points.to_vec();
        }
        let mut curve = Vec::with_capacity(points.len());
        curve.push(points[0]);
        for triple in points.windows(3) {
            let p =
                std::array::from_fn(|i| (triple[0][i] + 2 * triple[1][i] + triple[2][i] + 2) / 4);
            if curve.last() != Some(&p) {
                curve.push(p);
            }
        }
        if curve.last() != points.last() {
            curve.push(*points.last().unwrap());
        }
        curve
    }
    pub fn shape(self, points: &[Point]) -> Shape {
        Shape::Brush {
            kind: self.kind,
            points: self.path(points),
            opacity: self.alpha(),
        }
    }
    pub fn cursor(self, p: &egui::Painter, at: Pos2, scale: f32) {
        let radius = (self.width as f32 * scale * 0.5).max(2.5);
        p.circle_stroke(at, radius, Stroke::new(2.5, Color32::from_black_alpha(170)));
        p.circle_stroke(at, radius, Stroke::new(1., Color32::WHITE));
        if self.kind != BrushKind::Eraser {
            p.circle_filled(
                at,
                (radius - 1.).clamp(1., 3.),
                Color32::from_rgb(self.color[0], self.color[1], self.color[2]),
            );
        }
    }
    pub fn draw(
        self,
        p: &egui::Painter,
        points: &[Point],
        scale: f32,
        map: impl Fn(Point) -> Pos2,
    ) {
        let path: Vec<_> = self.path(points).into_iter().map(map).collect();
        let [r, g, b] = self.color;
        let c = if self.kind == BrushKind::Eraser {
            Color32::from_white_alpha(145)
        } else {
            Color32::from_rgba_unmultiplied(r, g, b, self.alpha())
        };
        let width = (self.width as f32 * scale).max(0.7);
        if path.len() == 1 {
            p.circle_filled(path[0], width * 0.5, c);
        } else if !path.is_empty() {
            p.add(egui::Shape::line(path, Stroke::new(width, c)));
        }
    }
    pub fn track(
        self,
        ui: &egui::Ui,
        points: &mut Vec<Point>,
        end: Point,
        convert: impl Fn(Pos2) -> Point,
    ) {
        let shift = ui.input(|i| i.modifiers.shift);
        if self.kind == BrushKind::Line || shift {
            points.truncate(1);
            let start = points[0];
            let target = if shift { aligned(start, end) } else { end };
            append(points, target);
        } else {
            ui.input(|i| {
                let skip = i
                    .events
                    .iter()
                    .rposition(|e| {
                        matches!(
                            e,
                            egui::Event::PointerButton {
                                button: egui::PointerButton::Primary,
                                pressed: true,
                                ..
                            }
                        )
                    })
                    .map_or(0, |n| n + 1);
                for event in &i.events[skip..] {
                    if let egui::Event::PointerMoved(pt) = event {
                        append(points, convert(*pt));
                    }
                }
            });
            append(points, end);
        }
    }
}

fn append(points: &mut Vec<Point>, point: Point) {
    if points.last() == Some(&point) {
        return;
    }
    if points.len() >= MAX_POINTS {
        let last = *points.last().unwrap();
        *points = points.iter().copied().step_by(2).collect();
        points.push(last);
    }
    points.push(point);
}
fn aligned(start: Point, end: Point) -> Point {
    let [x, y] = std::array::from_fn(|i| start[i].abs_diff(end[i]));
    if x * 1000 < y * 414 {
        return [start[0], end[1]];
    }
    if y * 1000 < x * 414 {
        return [end[0], start[1]];
    }
    let d = x.min(y);
    std::array::from_fn(|i| {
        if start[i] > end[i] {
            start[i] - d
        } else {
            start[i] + d
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strokes_retain_start_endpoint_and_style_after_thinning() {
        let mut points = vec![];
        for i in 0..25000 {
            append(&mut points, [i, i % 3]);
        }
        assert!(points.len() <= MAX_POINTS);
        let smoothed = Pen::default().path(&points);
        assert_eq!(smoothed[0], [0, 0]);
        assert_eq!(smoothed.last(), points.last());
        assert_eq!(aligned([90, 14], [20, 19]), [20, 14]);
        assert_eq!(aligned([90, 14], [12, 74]), [30, 74]);
        assert_eq!(aligned([2, 3], [3, 55]), [2, 55]);
    }
}
