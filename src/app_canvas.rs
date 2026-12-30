use super::*;

impl ImageApp {
    pub(super) fn canvas(&mut self, ui: &mut egui::Ui) {
        self.canvas_image_rect = None;
        if !self.editing {
            self.marks.close();
            self.crop_selecting = false;
            self.crop_anchor = None;
        }
        let (area, response) =
            ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
        self.canvas_viewport = Some(area);
        let menu_was_open = egui::Popup::is_any_open(ui.ctx());
        if self
            .smoke
            .as_ref()
            .is_some_and(|smoke| smoke.show_context_menu)
            && !self.loading
            && self.work.is_none()
        {
            let started = self
                .smoke
                .as_mut()
                .unwrap()
                .context_menu_started
                .get_or_insert_with(Instant::now);
            if started.elapsed() < std::time::Duration::from_millis(250) {
                ui.ctx().request_repaint_after(
                    std::time::Duration::from_millis(250) - started.elapsed(),
                );
            }
            egui::Popup::context_menu(&response)
                .at_position(area.center())
                .open(true)
                .show(|ui| self.canvas_context_menu(ui));
        } else {
            response.context_menu(|ui| self.canvas_context_menu(ui));
        }
        let canvas_input = !menu_was_open
            && !egui::Popup::is_any_open(ui.ctx())
            && !self.dialog_open()
            && !self.more_open;
        let painter = ui.painter_at(area);
        let colors = app_theme::palette(ui.ctx());
        let (background, checker) = self.canvas_colors(ui.ctx());
        painter.rect_filled(
            area,
            0.0,
            Color32::from_rgb(background[0], background[1], background[2]),
        );
        if let Some(colors) = checker {
            viewer_ui::paint_checker(&painter, area, colors);
        }
        let dark_canvas =
            u32::from(background[0]) + u32::from(background[1]) + u32::from(background[2]) < 384;
        let text_color = if dark_canvas {
            Color32::from_gray(221)
        } else {
            Color32::from_gray(74)
        };
        if self.pixels.is_none() {
            painter.image(
                self.brand_texture.id(),
                viewer_ui::empty_brand_rect(area),
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
            if !self.loading {
                painter.text(
                    area.center() - Vec2::new(0.0, 35.0),
                    egui::Align2::CENTER_CENTER,
                    "拖入图片，或 Ctrl+O",
                    egui::FontId::proportional(25.0),
                    text_color,
                );
                painter.text(
                    area.center() + Vec2::new(0.0, 10.0),
                    egui::Align2::CENTER_CENTER,
                    "也可显式粘贴剪贴板图片 · Ctrl+V",
                    egui::FontId::proportional(15.0),
                    text_color,
                );
            }
            if canvas_input && response.double_clicked() {
                self.open_dialog();
            }
            return;
        }
        if self.canvas_unavailable {
            let panel = Rect::from_center_size(
                area.center(),
                Vec2::new(
                    (area.width() - 24.0).clamp(140.0, 380.0),
                    area.height().min(86.0),
                ),
            );
            painter.rect_filled(panel, 6.0, colors.popover);
            painter.text(
                panel.center() - Vec2::new(0.0, 20.0),
                egui::Align2::CENTER_CENTER,
                "画布上传未完成；未显示旧图片",
                egui::FontId::proportional(15.0),
                colors.text,
            );
            let retry =
                Rect::from_center_size(panel.center() + Vec2::new(0.0, 18.0), Vec2::splat(32.0));
            if ui
                .put(retry, CompactAction::new(Icon::Refresh, "重试画布上传"))
                .clicked()
            {
                self.refresh_texture(&ui.ctx().clone());
            }
            return;
        }
        let [w, h] = self.dimensions();
        let ppp = ui.ctx().pixels_per_point();
        let base = Vec2::new(w as f32 / ppp, h as f32 / ppp);
        if self.long_image && self.fit_width {
            self.zoom = ((area.width() - 40.0) / base.x).clamp(0.01, 32.0);
        } else if self.fit {
            self.zoom = ((area.width() - 40.0) / base.x)
                .min((area.height() - 40.0) / base.y)
                .clamp(0.01, 1.0);
        }
        if canvas_input && response.dragged_by(egui::PointerButton::Secondary) {
            self.crop_anchor = None;
        }
        if canvas_input
            && response.dragged()
            && (!self.reader.active()
                || ui.input(|i| i.modifiers.alt)
                || response.dragged_by(egui::PointerButton::Secondary))
            && ((!self.crop_selecting && !self.marks.enabled)
                || response.dragged_by(egui::PointerButton::Secondary))
        {
            let delta = ui.input(|i| i.pointer.delta());
            if self.long_image {
                self.long_scroll -= delta.y;
                self.pan.x += delta.x;
            } else {
                self.pan += delta;
            }
            self.fit = false;
        }
        if canvas_input
            && response.hovered()
            && !self.marks.brush_wheel(ui)
            && (self.reader.active() || !self.browse_wheel(ui))
        {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y + i.zoom_delta().ln() * 500.0);
            if scroll.abs() > 0.01 {
                if self.long_image && !ui.input(|i| i.modifiers.ctrl) {
                    self.long_scroll -= scroll;
                } else {
                    let old = self.zoom;
                    self.zoom = (self.zoom * (scroll * 0.002).exp()).clamp(0.01, 32.0);
                    self.fit = false;
                    self.fit_width = false;
                    if let Some(mouse) = ui.input(|i| i.pointer.hover_pos()) {
                        if self.long_image {
                            let anchor = mouse.y - area.top() - 12.0;
                            self.long_scroll =
                                (anchor + self.long_scroll) * self.zoom / old - anchor;
                            self.pan.x = (mouse.x - area.center().x)
                                - (mouse.x - area.center().x - self.pan.x) * self.zoom / old;
                        } else {
                            self.pan = (mouse - area.center())
                                - (mouse - area.center() - self.pan) * (self.zoom / old);
                        }
                    }
                }
            }
        }
        if canvas_input
            && response.double_clicked()
            && !self.crop_selecting
            && !self.marks.enabled
            && !self.inspector.is_enabled()
            && !self.reader.active()
        {
            self.fit_window();
        }
        self.sync_display_level(ui.ctx());
        let size = base * self.zoom;
        let max_scroll = (size.y - area.height() + 24.0).max(0.0);
        if self.long_to_bottom {
            self.long_scroll = max_scroll;
            self.long_to_bottom = false;
        }
        self.long_scroll = self.long_scroll.clamp(0.0, max_scroll);
        let top = if self.long_image {
            Pos2::new(
                area.center().x + self.pan.x - size.x / 2.0,
                area.top() + 12.0 - self.long_scroll,
            )
        } else {
            area.center() + self.pan - size / 2.0
        };
        let rect = Rect::from_min_size(top, size);
        self.canvas_image_rect = Some(rect);
        if self.crop_selecting
            && canvas_input
            && !self.loading
            && self.work.is_none()
            && !self.tiles.is_empty()
            && !response.dragged_by(egui::PointerButton::Secondary)
        {
            if response.drag_started_by(egui::PointerButton::Primary) {
                self.crop_anchor = ui
                    .input(|i| i.pointer.press_origin())
                    .filter(|point| rect.contains(*point))
                    .and_then(|point| crate::crop_selection::image_point(rect, [w, h], point));
            }
            if (response.dragged_by(egui::PointerButton::Primary)
                || response.drag_stopped_by(egui::PointerButton::Primary))
                && let Some(start) = self.crop_anchor
                && let Some(point) = ui.input(|i| i.pointer.latest_pos())
                && let Some(end) = crate::crop_selection::image_point(rect, [w, h], point)
                && let Some(crop) = crate::crop_selection::from_points([w, h], start, end)
            {
                self.crop = crop;
            }
            if response.drag_stopped_by(egui::PointerButton::Primary) {
                self.crop_anchor = None;
            }
        }
        let alpha_drawn = self.composite_layers(&painter, area, rect)
            || self
                .pixels
                .as_ref()
                .is_some_and(|pixels| self.inspector.draw_alpha(&painter, rect, area, pixels));
        let tiles = if !alpha_drawn
            && self.playback.is_none()
            && !self.loading
            && self.inspector.texture_options() != egui::TextureOptions::NEAREST
            && let Some(pixels) = &self.pixels
        {
            self.screen_preview.for_view(
                ui.ctx(),
                &light_image_tool::recognition::Source::Image(pixels.clone()),
                rect,
                &self.tiles,
            )
        } else {
            self.screen_preview.clear();
            &self.tiles[..]
        };
        for tile in tiles.iter().filter(|_| !alpha_drawn) {
            let dest = tile.destination(rect);
            if dest.intersects(area) {
                painter.image(
                    tile.texture.id(),
                    dest,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        }
        self.refine_canvas(ui, area, rect, alpha_drawn);
        self.paint_annotation(ui, &response, rect, canvas_input);
        if self.reader.active() {
            self.reader
                .overlay(ui, &response, rect, area, canvas_input, false);
        }
        if let Some(pixels) = &self.pixels {
            self.inspector.overlay(
                ui,
                &response,
                rect,
                area,
                pixels,
                canvas_input
                    && !self.loading
                    && !self.crop_selecting
                    && !self.marks.enabled
                    && !self.reader.active()
                    && self.work.is_none(),
            );
        }
        if self.long_image && !self.reader.active() {
            let label = if self.fit_width {
                "长图 · 适应宽度"
            } else {
                "长图 · 滚轮纵向滚动"
            };
            let state_rect = Rect::from_min_size(
                area.left_top() + Vec2::new(10.0, 10.0),
                Vec2::new(if self.fit_width { 142.0 } else { 174.0 }, 26.0),
            );
            painter.rect_filled(state_rect, 5.0, colors.popover);
            painter.rect_stroke(
                state_rect,
                5.0,
                egui::Stroke::new(1.0, colors.border),
                egui::StrokeKind::Inside,
            );
            painter.text(
                state_rect.center(),
                egui::Align2::CENTER_CENTER,
                label,
                egui::FontId::proportional(13.0),
                colors.text,
            );
            if max_scroll > 0.0 {
                let rail = Rect::from_min_size(
                    area.right_top() + Vec2::new(-32.0, 58.0),
                    Vec2::new(28.0, (area.height() - 110.0).clamp(32.0, 180.0)),
                );
                let response = ui.interact(
                    rail,
                    egui::Id::new("long-image-position"),
                    egui::Sense::click_and_drag(),
                );
                let thumb_height =
                    (rail.height() * area.height() / size.y).clamp(12.0, rail.height());
                let thumb_y =
                    rail.top() + (rail.height() - thumb_height) * self.long_scroll / max_scroll;
                painter.rect_filled(
                    rail.shrink2(Vec2::new(7.0, 0.0)),
                    5.0,
                    Color32::from_black_alpha(38),
                );
                painter.rect_filled(
                    Rect::from_min_size(
                        Pos2::new(rail.left() + 5.0, thumb_y),
                        Vec2::new(18.0, thumb_height),
                    ),
                    4.0,
                    colors.accent,
                );
                if canvas_input
                    && (response.clicked() || response.dragged())
                    && let Some(pointer) = response.interact_pointer_pos()
                {
                    self.long_scroll = ((pointer.y - rail.top() - thumb_height / 2.0)
                        / (rail.height() - thumb_height).max(1.0))
                    .clamp(0.0, 1.0)
                        * max_scroll;
                }
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Slider, true, "长图阅读位置")
                });
            }
        }
        if self.crop_selecting
            && let Some(selection) = crate::crop_selection::screen_rect(rect, [w, h], self.crop)
        {
            for shade in [
                Rect::from_min_max(rect.min, Pos2::new(rect.max.x, selection.min.y)),
                Rect::from_min_max(Pos2::new(rect.min.x, selection.max.y), rect.max),
                Rect::from_min_max(
                    Pos2::new(rect.min.x, selection.min.y),
                    Pos2::new(selection.min.x, selection.max.y),
                ),
                Rect::from_min_max(
                    Pos2::new(selection.max.x, selection.min.y),
                    Pos2::new(rect.max.x, selection.max.y),
                ),
            ] {
                let shade = shade.intersect(area);
                if shade.is_positive() {
                    painter.rect_filled(shade, 0.0, Color32::from_black_alpha(150));
                }
            }
            let stroke = egui::Stroke::new(1.5, colors.accent);
            painter.rect_stroke(selection, 0.0, stroke, egui::StrokeKind::Inside);
            for fraction in [1.0 / 3.0, 2.0 / 3.0] {
                let x = selection.min.x + selection.width() * fraction;
                let y = selection.min.y + selection.height() * fraction;
                painter.line_segment(
                    [Pos2::new(x, selection.min.y), Pos2::new(x, selection.max.y)],
                    egui::Stroke::new(1.0, Color32::from_white_alpha(150)),
                );
                painter.line_segment(
                    [Pos2::new(selection.min.x, y), Pos2::new(selection.max.x, y)],
                    egui::Stroke::new(1.0, Color32::from_white_alpha(150)),
                );
            }
        }
        if !self.loading
            && self
                .requested_path
                .as_ref()
                .zip(self.loaded.as_ref())
                .is_some_and(|(requested, loaded)| requested != &loaded.path)
        {
            let warning_rect = Rect::from_min_size(
                area.left_top() + Vec2::splat(12.0),
                Vec2::new((area.width() - 24.0).clamp(160.0, 370.0), 38.0),
            );
            painter.rect_filled(warning_rect, 6.0, colors.error_bg);
            painter.rect_stroke(
                warning_rect,
                6.0,
                egui::Stroke::new(1.0, colors.border),
                egui::StrokeKind::Inside,
            );
            painter.text(
                warning_rect.center(),
                egui::Align2::CENTER_CENTER,
                "打开失败；画面仍是上一张",
                egui::FontId::proportional(15.0),
                colors.error,
            );
        }
    }
}
