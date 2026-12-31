use super::*;
use egui::{Align, Align2, CursorIcon, FontId, PointerButton, Stroke, StrokeKind, Ui};

use crate::app::selection::{Map, PrimaryButtons, popup_rect, shade};

// A sticker's transparent viewport covers the work area. The native window
// clips out everything except the image and one additional control surface.
fn sticker_panel(view: Rect, image: Rect) -> Rect {
    let inner = view.shrink(6.);
    let size = Vec2::new(342., image.height().clamp(390., 520.)).min(inner.size());
    let start = if image.right() + 10. + size.x <= inner.right() {
        image.right_top() + Vec2::new(10., 0.)
    } else if image.left() - 10. - size.x >= inner.left() {
        image.min - Vec2::new(size.x + 10., 0.)
    } else if image.bottom() + 10. + size.y <= inner.bottom() {
        image.right_bottom() + Vec2::new(-size.x, 10.)
    } else if image.top() - 10. - size.y >= inner.top() {
        image.right_top() - size - Vec2::new(0., 10.)
    } else {
        image.right_top() - Vec2::new(size.x + 5., -5.)
    };
    Rect::from_min_size(start.min(inner.max - size).max(inner.min), size)
}

fn text_tools_rect(view: Rect, anchor: Rect, occupied: impl Fn(Rect) -> bool) -> Rect {
    let preferred = popup_rect(view, anchor, 200., 40.);
    if preferred.top() >= anchor.bottom() && occupied(preferred) {
        let above = Rect::from_min_size(
            Pos2::new(preferred.left(), anchor.top() - preferred.height() - 9.),
            preferred.size(),
        );
        if view.shrink(6.).contains_rect(above) && !occupied(above) {
            return above;
        }
    }
    preferred
}

fn surface(ui: &mut Ui, rect: Rect, salt: &str) -> Ui {
    let p = app_theme::palette(ui.ctx());
    let painter = ui.painter();
    painter.rect_filled(
        rect.translate(Vec2::new(0., 3.)).expand(2.),
        11.,
        Color32::from_black_alpha(18),
    );
    painter.rect(
        rect,
        10.,
        p.popover,
        Stroke::new(1., p.border),
        StrokeKind::Inside,
    );
    let _ = ui.interact(
        rect,
        ui.make_persistent_id((salt, "back")),
        egui::Sense::click_and_drag(),
    );
    let mut inner = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(salt)
            .max_rect(rect.shrink(5.))
            .layout(egui::Layout::left_to_right(Align::Center)),
    );
    inner.set_clip_rect(rect.intersect(ui.clip_rect()));
    inner.spacing_mut().interact_size.y = 30.;
    inner.spacing_mut().item_spacing.x = 4.;
    inner
}

impl Reader {
    pub(in crate::app) fn overlay(
        &mut self,
        ui: &mut Ui,
        response: &egui::Response,
        rect: Rect,
        view: Rect,
        enabled: bool,
        sticker: bool,
    ) {
        let map = Map {
            rect,
            size: self.dimensions(),
        };
        let area = if sticker { view.intersect(rect) } else { view };
        let previous = self.popup.take();
        if !area.is_positive()
            || !rect.is_positive()
            || map.size.contains(&0)
            || sticker && (!enabled || view.width() < 36. || view.height() < 36.)
        {
            return;
        }
        let buttons = ui.input(PrimaryButtons::read);
        let pointer = buttons
            .release
            .or_else(|| ui.input(|i| i.pointer.latest_pos()));
        let over_panel = buttons
            .press
            .or(pointer)
            .is_some_and(|p| previous.is_some_and(|panel| panel.contains(p)));
        let input = enabled && !buttons.modifiers.alt && !over_panel;
        let painter = ui.painter_at(view.intersect(rect));
        let p = app_theme::palette(ui.ctx());
        let accent = Color32::from_rgb(10, 163, 134);
        let hover = pointer
            .filter(|pos| input && response.hovered() && rect.contains(*pos))
            .map(|pos| map.point(pos));
        let sweep = self.direct
            && buttons
                .press
                .zip(buttons.release)
                .is_some_and(|(a, b)| rect.contains(a) && a.distance(b) >= 2.);
        let clicked = input && !sweep && response.clicked_by(PointerButton::Primary);
        let started = input && (sweep || response.drag_started_by(PointerButton::Primary));
        let origin = buttons
            .press
            .or_else(|| ui.input(|i| i.pointer.press_origin()))
            .filter(|pos| rect.contains(*pos))
            .map(|pos| map.point(pos));
        let down = ui.input(|i| i.pointer.primary_down());
        if self.region {
            if hover.is_some() {
                ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            }
            if started {
                self.anchor = origin;
                if let (Some(r), Some(pos)) = (self.bounds, origin) {
                    let scale = rect.width() / map.size[0] as f32;
                    for (a, b) in [(r.x, r.right()), (r.right(), r.x)] {
                        for (c, d) in [(r.y, r.bottom()), (r.bottom(), r.y)] {
                            if pos.distance(Pos2::new(a as f32, c as f32)) * scale < 10. {
                                self.anchor = Some(Pos2::new(b as f32, d as f32));
                            }
                        }
                    }
                }
                self.bounds = None;
                self.notice = None;
            }
            if let (Some(a), Some(pos)) = (self.anchor, pointer) {
                self.bounds = map.region(a, map.point(pos));
            }
            if !down {
                self.anchor = None;
            }
            if clicked {
                self.bounds = None;
            }
            if let Some(r) = self.bounds {
                let region = map.project(r);
                shade(&painter, view.intersect(rect), region);
                painter.rect_stroke(region, 1., Stroke::new(1.8, accent), StrokeKind::Inside);
                for corner in [
                    region.min,
                    region.max,
                    region.right_top(),
                    region.left_bottom(),
                ] {
                    painter.circle(corner, 4., Color32::WHITE, Stroke::new(1.6, accent));
                }
                let metrics = format!("{} × {} px", r.w, r.h);
                let label =
                    painter.layout_no_wrap(metrics, FontId::proportional(12.5), Color32::WHITE);
                let size = label.size() + Vec2::new(14., 8.);
                let min = region.min - Vec2::new(0., size.y + 6.);
                let label_pos = Pos2::new(
                    min.x.min(rect.right() - size.x),
                    min.y.max(rect.top() + 4.).max(view.top() + 4.),
                );
                painter.rect_filled(
                    Rect::from_min_size(label_pos, size),
                    5.,
                    Color32::from_black_alpha(184),
                );
                painter.galley(label_pos + Vec2::new(7., 4.), label, Color32::WHITE);
                if self.anchor.is_none() && enabled && region.intersects(area) {
                    let tools = popup_rect(view, region.intersect(area), 312., 40.);
                    self.popup = sticker.then_some(tools);
                    self.region_tools(ui, tools);
                }
            }
        } else {
            if let Some(r) = self.bounds
                && !self.direct
            {
                painter.rect_stroke(
                    map.project(r),
                    2.,
                    Stroke::new(1.5, accent),
                    StrokeKind::Inside,
                );
            }
            if self.mode == Some(Mode::Text) {
                let hit = hover.and_then(|q| self.flow.hit(q.x, q.y));
                if hit.is_some() || self.drag.is_some() {
                    ui.ctx().set_cursor_icon(CursorIcon::Text);
                }
                if started {
                    self.drag = origin.and_then(|q| self.flow.hit(q.x, q.y));
                    self.floating = false;
                    self.selection = None;
                }
                if let (Some(first), Some(point)) = (self.drag, pointer) {
                    let q = map.point(point);
                    if let Some(last) = self.flow.nearest(q.x, q.y) {
                        self.pick(first.min(last)..first.max(last) + 1, !down);
                    }
                }
                if !down {
                    self.drag = None;
                }
                if clicked {
                    if let Some(i) = hit {
                        self.pick(
                            if response.double_clicked() {
                                self.flow.line_at(i)
                            } else {
                                i..i + 1
                            },
                            true,
                        );
                    } else {
                        self.clear_selection();
                    }
                }
                if self.reveal {
                    for (r, _) in &self.flow.runs {
                        painter.rect_stroke(
                            map.project(*r),
                            2.,
                            Stroke::new(1., accent.gamma_multiply(0.72)),
                            StrokeKind::Inside,
                        );
                    }
                }
                if let Some(i) = hit
                    && self.drag.is_none()
                {
                    for r in self.flow.spans(self.flow.line_at(i)) {
                        painter.rect_filled(
                            map.project(r),
                            3.,
                            Color32::from_rgba_unmultiplied(16, 182, 155, 33),
                        );
                    }
                }
                if self.find.open {
                    for range in self.find.matches.iter().take(256) {
                        for r in self.flow.spans(range.clone()) {
                            painter.rect_filled(
                                map.project(r),
                                2.,
                                Color32::from_rgba_unmultiplied(252, 195, 53, 108),
                            );
                        }
                    }
                }
                if let Some(range) = self.selection.clone() {
                    let mut anchor = None;
                    for r in self.flow.spans(range) {
                        let highlight = map.project(r);
                        painter.rect_filled(
                            highlight,
                            2.,
                            Color32::from_rgba_unmultiplied(7, 179, 154, 86),
                        );
                        painter.line_segment(
                            [highlight.left_bottom(), highlight.right_bottom()],
                            Stroke::new(1.8, accent),
                        );
                        if highlight.intersects(area) {
                            anchor = Some(highlight.intersect(area));
                        }
                    }
                    if let Some(a) = anchor
                        && self.floating
                        && (!sticker || self.collapsed)
                        && enabled
                        && !response.dragged_by(PointerButton::Primary)
                    {
                        let mut anchor = a;
                        if self.direct
                            && let Some(zone) = self.bounds
                        {
                            let region = map.project(zone);
                            if region.bottom() - a.bottom() < 48. {
                                anchor.max.y = region.bottom();
                            }
                            if a.top() - region.top() < 48. {
                                anchor.min.y = region.top();
                            }
                        }
                        let popup = text_tools_rect(view, anchor, |candidate| {
                            self.direct
                                && self
                                    .flow
                                    .runs
                                    .iter()
                                    .any(|(r, _)| map.project(*r).intersects(candidate))
                        });
                        self.popup = sticker.then_some(popup);
                        let mut bar = surface(ui, popup, "read-selection");
                        if button(
                            &mut bar,
                            "float_copy",
                            "复制文字",
                            Some(Icon::Copy),
                            Style::Main,
                            102.,
                        )
                        .clicked()
                        {
                            self.copy();
                        }
                        if bar.available_width() > 72.
                            && button(&mut bar, "float_all", "全选", None, Style::Quiet, 48.)
                                .clicked()
                        {
                            self.select_all();
                        }
                        if bar.available_width() >= 28.
                            && button(&mut bar, "clear", "", Some(Icon::Close), Style::Quiet, 28.)
                                .clicked()
                        {
                            self.clear_selection();
                        }
                    }
                }
            } else if let Some(doc) = &self.report {
                for (i, code) in doc.codes.iter().enumerate() {
                    let r = map.project(code.bounds);
                    let over = hover.is_some_and(|q| code.bounds.contains(q.x, q.y));
                    if over {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        if clicked {
                            self.code_index = i;
                        }
                    }
                    let weight = if self.code_index == i { 2.5 } else { 1.3 };
                    painter.rect_stroke(r, 6., Stroke::new(weight, accent), StrokeKind::Outside);
                    let c = r.left_top()
                        + Vec2::new(
                            if r.left() > area.left() + 26. {
                                -14.
                            } else {
                                11.
                            },
                            10.,
                        );
                    painter.circle_filled(c, 10., Color32::from_rgb(5, 117, 100));
                    painter.text(
                        c,
                        Align2::CENTER_CENTER,
                        (i + 1).to_string(),
                        FontId::proportional(12.),
                        Color32::WHITE,
                    );
                }
                if self.collapsed
                    && clicked
                    && let Some(code) = doc.codes.get(self.code_index)
                    && hover.is_some_and(|q| code.bounds.contains(q.x, q.y))
                {
                    self.collapsed = false;
                }
            }
        }
        if sticker
            && self.collapsed
            && self.mode == Some(Mode::Codes)
            && !self.region
            && view.width() >= 260.
        {
            self.code_summary(ui, view, area);
            return;
        }
        if sticker && self.panel_open() {
            let panel = sticker_panel(view, area);
            self.popup = Some(panel);
            ui.painter().rect(
                panel,
                10.,
                p.panel,
                Stroke::new(1., p.border),
                StrokeKind::Inside,
            );
            ui.interact(
                panel,
                ui.make_persistent_id("read-details-bg"),
                egui::Sense::click_and_drag(),
            );
            let mut content = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("pin-read")
                    .max_rect(panel.shrink(12.))
                    .layout(egui::Layout::top_down(Align::Min)),
            );
            content.set_clip_rect(panel);
            self.contents(&mut content);
        } else if !self.direct && self.popup.is_none() && (self.region || self.collapsed) {
            self.mini(ui, view, sticker.then_some(area));
        }
        if let Some((message, _)) = &self.notice
            && (!self.panel_open() || !sticker && area.height() < 440.)
        {
            let painter = ui.painter_at(area);
            let center = area.center_bottom() - Vec2::new(0., 25.);
            let label = painter.layout_no_wrap(
                message.to_owned(),
                FontId::proportional(13.),
                Color32::WHITE,
            );
            painter.rect_filled(
                Rect::from_center_size(center, label.size() + Vec2::new(28., 16.)),
                8.,
                Color32::from_black_alpha(198),
            );
            painter.galley(center - label.size() * 0.5, label, Color32::WHITE);
        }
    }

    fn region_tools(&mut self, ui: &mut Ui, rect: Rect) {
        let mut bar = surface(ui, rect, "read-region");
        let wide = rect.width() >= 302.;
        let icon = (wide).then_some(Icon::Copy);
        let x = if wide { 104. } else { 70. };
        if button(&mut bar, "crop_copy", "复制图片", icon, Style::Main, x)
            .on_hover_text("按原图像素复制 · Ctrl+C")
            .clicked()
        {
            self.copy_region();
        }
        if button(
            &mut bar,
            "crop_text",
            if wide { "提取文字" } else { "文字" },
            wide.then_some(Icon::ReadText),
            Style::Quiet,
            if wide { 92. } else { 46. },
        )
        .clicked()
        {
            self.request(Mode::Text, self.bounds);
        }
        if button(
            &mut bar,
            "crop_codes",
            "识码",
            wide.then_some(Icon::Qr),
            Style::Quiet,
            if wide { 66. } else { 46. },
        )
        .on_hover_text("在选区内查找二维码和条码")
        .clicked()
        {
            self.request(Mode::Codes, self.bounds);
        }
        if bar.available_width() >= 26.
            && button(
                &mut bar,
                "crop_exit",
                "",
                Some(Icon::Close),
                Style::Quiet,
                26.,
            )
            .clicked()
        {
            self.close();
        }
    }

    fn code_summary(&mut self, ui: &mut Ui, view: Rect, area: Rect) {
        let codes = self.report.as_ref().map_or(&[][..], |doc| &doc.codes[..]);
        let code = codes.get(self.code_index);
        let title = match code {
            Some(item) if codes.len() > 1 => {
                format!("{}  {}/{}", item.format, self.code_index + 1, codes.len())
            }
            Some(item) => item.format.clone(),
            None if self.busy() => "正在识别…".into(),
            None if self.error.is_some() => "识别未完成".into(),
            None => "未发现二维码或条码".into(),
        };
        let rect = popup_rect(view, area, 332., if code.is_some() { 74. } else { 42. });
        self.popup = Some(rect);
        let mut surface = surface(ui, rect, "code-summary");
        let row = Rect::from_min_size(
            rect.min + Vec2::splat(6.),
            Vec2::new(rect.width() - 12., 30.),
        );
        let mut bar = surface.new_child(
            egui::UiBuilder::new()
                .max_rect(row)
                .layout(egui::Layout::left_to_right(Align::Center)),
        );
        let next = codes.len() > 1 && row.width() >= 300.;
        let width =
            row.width() - 34. - if code.is_some() { 76. } else { 0. } - if next { 34. } else { 0. };
        let expand = button(
            &mut bar,
            "code-more",
            &title,
            Some(Icon::Qr),
            Style::Quiet,
            width,
        )
        .on_hover_text("展开完整结果")
        .clicked();
        let advance = next
            && button(
                &mut bar,
                "code-next",
                "",
                Some(Icon::Next),
                Style::Quiet,
                30.,
            )
            .on_hover_text("下一个")
            .clicked();
        let copied = self.copy_succeeded();
        let copy = code.is_some()
            && button(
                &mut bar,
                "copy-code",
                if copied { "已复制" } else { "复制" },
                (!copied).then_some(Icon::Copy),
                Style::Main,
                72.,
            )
            .on_hover_text("复制内容  Ctrl+C")
            .clicked();
        let close = button(
            &mut bar,
            "close-code",
            "",
            Some(Icon::Close),
            Style::Quiet,
            30.,
        )
        .on_hover_text("返回截图  Esc")
        .clicked();
        if let Some(item) = code {
            let p = app_theme::palette(ui.ctx());
            let (value, color) = self
                .notice
                .as_ref()
                .filter(|_| !copied)
                .map_or((&item.value, p.text), |(message, _)| (message, p.error));
            let content = Rect::from_min_max(
                rect.min + Vec2::new(14., 40.),
                rect.max - Vec2::new(14., 7.),
            );
            surface.place(
                content,
                egui::Label::new(egui::RichText::new(value).size(14.).color(color))
                    .truncate()
                    .selectable(false),
            );
        }
        if close {
            self.close();
        } else if expand {
            self.collapsed = false;
        } else if advance {
            self.code_index = (self.code_index + 1) % codes.len();
            self.notice = None;
        } else if copy {
            self.copy();
        }
    }

    fn mini(&mut self, ui: &mut Ui, area: Rect, sticker: Option<Rect>) {
        if self.region && (self.bounds.is_some() || self.anchor.is_some()) {
            return;
        }
        let size = Vec2::new(
            (area.width() - 16.).clamp(90., if self.region { 272. } else { 234. }),
            40.,
        );
        let rect = if let Some(image) = sticker {
            let rect = popup_rect(area, image, size.x, size.y);
            self.popup = Some(rect);
            rect
        } else {
            Rect::from_min_size(area.center_top() + Vec2::new(-size.x / 2., 9.), size)
        };
        let mut bar = surface(ui, rect, "read-mini");
        let narrow = size.x < 210.;
        let (title, icon) = if self.region {
            (
                if narrow {
                    "拖动框选"
                } else {
                    "拖动框选 · 复制图片或识别"
                },
                Icon::Region,
            )
        } else if self.busy() {
            ("正在本机识别…", Icon::ReadText)
        } else if self.error.is_some() {
            ("识别未完成", Icon::Refresh)
        } else if self.mode == Some(Mode::Codes) {
            ("查看识码结果", Icon::Qr)
        } else if self.has_text() {
            (
                if narrow {
                    "查看文字"
                } else {
                    "拖选文字 · 展开结果"
                },
                Icon::ReadText,
            )
        } else {
            ("未识别到文字", Icon::ReadText)
        };
        if button(
            &mut bar,
            "unfold",
            title,
            (!narrow).then_some(icon),
            Style::Quiet,
            size.x - 44.,
        )
        .clicked()
            && !self.region
        {
            self.collapsed = false;
        }
        if button(
            &mut bar,
            "mini_close",
            "",
            Some(Icon::Close),
            Style::Quiet,
            30.,
        )
        .on_hover_text("退出 · Esc")
        .clicked()
        {
            self.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn floating_copy_avoids_the_next_line_when_there_is_space_above() {
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(680., 480.));
        let title = Rect::from_min_size(Pos2::new(220., 90.), Vec2::new(45., 19.));
        let next = title.translate(Vec2::new(0., 36.));
        let popup = text_tools_rect(view, title, |r| r.intersects(next));
        assert!(view.contains_rect(popup) && popup.bottom() < title.top());
        let at_top = title.translate(Vec2::new(0., -82.));
        let popup = text_tools_rect(view, at_top, |_| true);
        assert!(view.contains_rect(popup) && popup.top() > at_top.bottom());
    }

    #[test]
    fn reverse_drag_on_zoomed_image_respects_the_image_origin() {
        let map = Map {
            rect: Rect::from_min_size(Pos2::new(-75., 30.), Vec2::new(200., 100.)),
            size: [100, 50],
        };
        let a = map.point(Pos2::new(30., 60.));
        let b = map.point(Pos2::new(-20., 44.));
        assert_eq!(map.region(a, b), Some(Zone::new(27, 7, 26, 8)));
        assert_eq!(map.region(a, b), map.region(b, a));
        let region = Zone::new(4, 3, 51, 22);
        let projected = map.project(region);
        assert_eq!(
            map.region(map.point(projected.min), map.point(projected.max)),
            Some(region)
        );
    }
    #[test]
    fn tiny_stickers_use_the_visible_window_for_controls_without_covering_the_text() {
        let ctx = egui::Context::default();
        let mut reader = Reader {
            pixels: Some(Source::Image(std::sync::Arc::new(
                light_image_tool::memory::Pixels::from_image(image::RgbaImage::new(100, 36))
                    .unwrap(),
            ))),
            mode: Some(Mode::Text),
            report: Some(Document::from_lines(vec![recognition::Line::plain(
                "小贴图",
                Zone::new(5, 4, 80, 28),
            )])),
            ..Default::default()
        };
        reader.format();
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(960., 650.));
        let draw = |reader: &mut Reader, rect: Rect| {
            let input = egui::RawInput {
                screen_rect: Some(view),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let response = ui.interact(rect, ui.id(), egui::Sense::click_and_drag());
                reader.overlay(ui, &response, rect, view, true, true);
            });
            output.textures_delta.clear();
            let popup = reader
                .popup
                .expect("native window must include the controls");
            assert!(view.contains_rect(popup));
            assert!(!rect.intersects(popup));
            popup.size()
        };
        for origin in [Pos2::new(1., 2.), Pos2::new(860., 614.)] {
            let rect = Rect::from_min_size(origin, Vec2::new(100., 36.));
            let panel = draw(&mut reader, rect);
            assert!(panel.x >= 310. && panel.y >= 340.);
            reader.collapsed = true;
            let mini = draw(&mut reader, rect);
            assert!(mini.x >= 210. && mini.y >= 36.);
            reader.pick(0..2, true);
            assert!(draw(&mut reader, rect).x >= 196.);
            reader.begin_region();
            reader.bounds = Some(Zone::new(0, 0, 85, 31));
            assert!(draw(&mut reader, rect).x >= 302.);
            reader.escape();
            reader.escape();
            reader.collapsed = false;
        }
    }

    #[test]
    fn tools_stay_inside_the_canvas() {
        let area = Rect::from_min_size(Pos2::new(20., 10.), Vec2::new(220., 180.));
        for corner in [area.min, area.max, area.right_top(), area.left_bottom()] {
            assert!(area.contains_rect(popup_rect(
                area,
                Rect::from_center_size(corner, Vec2::splat(3.)),
                314.,
                40.
            )));
        }
    }
}
