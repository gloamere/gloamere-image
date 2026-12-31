use super::*;

impl Board {
    pub fn tool_row(&mut self, ui: &mut egui::Ui) {
        let colors = app_theme::palette(ui.ctx());
        let side = ((ui.available_width() - 52.) / 13.).floor().clamp(29., 36.);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(2., 4.);
            for (i, (tool, label)) in Tool::ALL.into_iter().enumerate() {
                if [1, 7, 10].contains(&i) {
                    let (rect, _) =
                        ui.allocate_exact_size(Vec2::new(6., 32.), egui::Sense::hover());
                    ui.painter().vline(
                        rect.center().x,
                        rect.top() + 6.0..=rect.bottom() - 6.,
                        Stroke::new(1., colors.separator),
                    );
                }
                let (r, res) = ui.allocate_exact_size(Vec2::new(side, 32.), egui::Sense::click());
                let selected = self.tool == tool;
                res.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::SelectableLabel,
                        ui.is_enabled(),
                        selected,
                        label,
                    )
                });
                let c = if !ui.is_enabled() {
                    colors.disabled
                } else if selected || res.hovered() {
                    colors.accent
                } else {
                    colors.text
                };
                let bg = if selected {
                    colors.selected
                } else if res.hovered() {
                    colors.hover
                } else {
                    Color32::TRANSPARENT
                };
                if res.clicked() {
                    self.choose(tool);
                }
                ui.painter().rect(
                    r,
                    7.,
                    bg,
                    if res.has_focus() {
                        Stroke::new(1.5, colors.accent)
                    } else {
                        Stroke::NONE
                    },
                    StrokeKind::Inside,
                );
                icon(ui.painter(), r.center(), tool, c);
                #[cfg(windows)]
                probe_ui::record(
                    ui.ctx(),
                    format!("layer_{tool:?}"),
                    label,
                    &res,
                    selected,
                    ui.is_enabled(),
                );
                res.on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(match tool {
                        Tool::Select => "选择、拖动或删除标注",
                        Tool::Box => "方框 · 按住 Shift 画正方形",
                        Tool::Oval => "椭圆 · 按住 Shift 画圆",
                        Tool::Both => "双向箭头 · 按住 Shift 对齐方向",
                        Tool::Arrow => "箭头 · 按住 Shift 对齐方向",
                        Tool::Dash => "虚线 · 按住 Shift 对齐方向",
                        Tool::Pen => "画笔 · 铅笔、荧光笔、直线和橡皮擦 · B",
                        Tool::Tint => "矩形高亮",
                        Tool::Block => "马赛克",
                        Tool::Cover => "实色遮盖",
                        Tool::Number => "自动序号",
                        Tool::Text => "多行文字",
                        _ => label,
                    });
            }
        });
    }
}

pub(in crate::app) fn icon(p: &egui::Painter, center: Pos2, tool: Tool, color: Color32) {
    let at = |x: f32, y: f32| center + Vec2::new(x, y);
    let stroke = Stroke::new(1.65, color);
    let segment = |a: (f32, f32), b: (f32, f32)| {
        p.line_segment([at(a.0, a.1), at(b.0, b.1)], stroke);
    };
    let line = |points: &[(f32, f32)]| {
        p.add(egui::Shape::line(
            points.iter().map(|&(x, y)| at(x, y)).collect(),
            stroke,
        ));
    };
    let square = |size: f32| Rect::from_center_size(center, Vec2::splat(size));
    match tool {
        Tool::Select => line(&[
            (-6., -8.),
            (7., 0.),
            (1., 1.),
            (5., 7.),
            (2., 8.),
            (-2., 2.),
            (-6., 6.),
            (-6., -8.),
        ]),
        Tool::Box => {
            p.rect_stroke(
                Rect::from_center_size(center, Vec2::new(16., 13.)),
                2.,
                stroke,
                StrokeKind::Inside,
            );
        }
        Tool::Oval => {
            p.add(egui::Shape::ellipse_stroke(
                center,
                Vec2::new(8., 6.5),
                stroke,
            ));
        }
        Tool::Arrow | Tool::Both => {
            segment((-7., 7.), (7., -7.));
            line(&[(0., -7.), (7., -7.), (7., 0.)]);
            if tool == Tool::Both {
                line(&[(-7., 0.), (-7., 7.), (0., 7.)]);
            }
        }
        Tool::Dash => {
            for i in [-7., -1., 5.] {
                segment((i, -i), (i + 3., -i - 3.));
            }
        }
        Tool::Pen => {
            line(&[
                (-7., 7.),
                (-6., 2.),
                (4., -8.),
                (8., -4.),
                (-2., 6.),
                (-7., 7.),
            ]);
            segment((-6., 2.), (-2., 6.));
            segment((1., -5.), (5., -1.));
        }
        Tool::Number => {
            p.circle_stroke(center, 8., stroke);
            line(&[(-2., -2.), (0., -4.), (0., 4.)]);
            segment((-2., 4.), (2., 4.));
        }
        Tool::Text => {
            line(&[(-7., -3.), (-7., -7.), (7., -7.), (7., -3.)]);
            segment((0., -7.), (0., 7.));
            segment((-3., 7.), (3., 7.));
        }
        Tool::Tint => {
            line(&[
                (-6., 0.),
                (2., -8.),
                (7., -3.),
                (-1., 5.),
                (-6., 0.),
                (-7., 4.),
                (-4., 5.),
                (-2., 4.),
            ]);
            p.line_segment(
                [at(-8., 8.), at(7., 8.)],
                Stroke::new(2.5, Color32::from_rgb(243, 177, 51)),
            );
        }
        Tool::Block => {
            for row in 0..3 {
                for col in 0..3 {
                    let a = at(col as f32 * 5.5 - 5.5, row as f32 * 5.5 - 5.5);
                    p.rect_filled(
                        Rect::from_center_size(a, Vec2::splat(4.5)),
                        0.7,
                        if (row + col) % 2 == 0 {
                            color
                        } else {
                            color.gamma_multiply(0.38)
                        },
                    );
                }
            }
        }
        Tool::Blur => {
            for i in -2i32..=2 {
                for j in -2i32..=2 {
                    let dist = i.abs() + j.abs();
                    if dist > 3 {
                        continue;
                    }
                    p.circle_filled(
                        at(i as f32 * 3.8, j as f32 * 3.8),
                        1.7 - dist as f32 * 0.33,
                        color,
                    );
                }
            }
        }
        Tool::Cover => {
            p.rect_filled(square(15.), 3., color);
        }
    }
}
