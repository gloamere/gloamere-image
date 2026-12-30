//! Keep document actions in one place for the title bar, menu, toolbar and keys.
use super::*;

impl ImageApp {
    pub(super) fn list_selected(&self, width: f32) -> bool {
        self.preferences.list_visible
            && (width >= 1100.0 || !(self.editing || self.info_open || self.reader.panel_open()))
    }

    pub(super) fn toggle_visible_list(&mut self, width: f32) {
        if width < 1100.0 && (self.editing || self.info_open || self.reader.panel_open()) {
            self.close_inspector();
            if self.preferences.list_visible {
                self.locate_current = true;
                return;
            }
        }
        self.toggle_list();
    }

    pub(super) fn close_inspector(&mut self) {
        self.reader.close();
        self.editing = false;
        self.info_open = false;
        self.crop_selecting = false;
        self.crop_anchor = None;
        self.marks.close();
    }

    pub(super) fn toggle_edit_panel(&mut self) {
        if self.pixels.is_none() || self.loading || self.work.is_some() {
            return;
        }
        let open = !self.editing;
        self.close_inspector();
        if self.playback.is_some() {
            self.extract_dialog = true;
        } else if open {
            if self.comparison.active() {
                self.close_comparison();
            }
            self.browse.running = false;
            self.editing = true;
        }
    }

    pub(super) fn toggle_info_panel(&mut self) {
        let open = !self.info_open;
        self.close_inspector();
        self.info_open = open;
    }

    pub(super) fn viewer_panes(&mut self, ui: &mut egui::Ui, disabled: bool) {
        let colors = app_theme::palette(ui.ctx());
        let width = ui.available_width();
        // The toolbar must keep its hit targets and alignment when either panel changes.
        self.bottom_controls(ui);
        let compact = width < 800.;
        if self.list_selected(width) && !self.siblings.is_empty() {
            let panel = if compact {
                egui::Panel::left("image-list-compact")
                    .exact_size((width * 0.48).clamp(176., 224.))
                    .resizable(false)
            } else {
                egui::Panel::left("image-list")
                    .default_size(240.)
                    .min_size(200.)
                    .max_size(300.)
                    .resizable(true)
            };
            panel
                .frame(
                    egui::Frame::NONE
                        .fill(colors.panel)
                        .inner_margin(egui::Margin::same(if compact { 7 } else { 12 }))
                        .stroke(egui::Stroke::new(1., colors.separator)),
                )
                .show(ui, |ui| {
                    if disabled {
                        ui.disable();
                    }
                    ui.spacing_mut().item_spacing = Vec2::new(6., 4.);
                    self.image_list(ui);
                });
        } else {
            self.list_viewport_rect = None;
            self.selected_list_row_rect = None;
            self.thumbnail_worker.cancel();
            self.thumbnail_busy = None;
        }
        if self.reader.panel_open() {
            self.reader.side(ui, disabled);
        } else if self.info_open || self.editing {
            // A bottom sheet can leave less than a thumbnail of the canvas at high DPI.
            let panel = if compact {
                egui::Panel::right("inspector-compact")
                    .exact_size((width * 0.42).clamp(180., 238.))
                    .resizable(false)
            } else {
                egui::Panel::right("inspector")
                    .default_size(264.)
                    .min_size(248.)
                    .max_size(320.)
                    .resizable(true)
            };
            panel
                .frame(
                    egui::Frame::NONE
                        .fill(colors.panel)
                        .inner_margin(egui::Margin::symmetric(if compact { 8 } else { 12 }, 6))
                        .stroke(egui::Stroke::new(1., colors.separator)),
                )
                .show(ui, |ui| {
                    if disabled {
                        ui.disable();
                    }
                    if compact {
                        ui.spacing_mut().indent = 12.;
                    }
                    self.inspector_panel(ui);
                });
        }
    }

    pub(super) fn zoom_preset(&mut self, scale: f32) {
        if self.long_image {
            let anchor = self.canvas_viewport.map_or(0., |r| r.height() / 2. - 12.);
            self.long_scroll = (anchor + self.long_scroll) * scale / self.zoom - anchor;
        } else {
            self.pan = Vec2::ZERO;
        }
        self.fit = false;
        self.fit_width = false;
        self.zoom = scale;
    }

    pub(super) fn toolbar_end(&mut self, ui: &mut egui::Ui, area: Rect, ready: bool, modal: bool) {
        let mut left = area.right();
        let mut slot = |width: f32| {
            if left - width < area.left() {
                return None;
            }
            let center = Pos2::new(left - width * 0.5, area.center().y);
            left -= width + 3.;
            Some(Rect::from_center_size(center, Vec2::new(width, 32.)))
        };
        let Some(zoom) = slot(area.width().min(76.)) else {
            return;
        };
        let full = self.detail_scale().unwrap_or(1.);
        let text = format!("{:.0}%", self.zoom * 100. / full);
        let response = viewer_ui::edge_action(
            ui,
            zoom,
            "zoom_preset",
            &text,
            !modal && self.pixels.is_some(),
            false,
            true,
        )
        .on_hover_text("缩放比例 · F 适应窗口，1 实际像素");
        egui::Popup::menu(&response).width(136.).show(|ui| {
            if ui.selectable_label(self.fit, "适应窗口    F").clicked() {
                self.fit_window();
                ui.close();
            }
            for percent in [25, 50, 75, 100, 150, 200, 400, 800] {
                let scale = (percent as f32 * full / 100.).min(32.);
                let label = if percent == 100 {
                    "100% · 实际像素".into()
                } else {
                    format!("{percent}%")
                };
                if ui
                    .selectable_label(
                        !self.fit && !self.fit_width && (self.zoom - scale).abs() < 0.001,
                        label,
                    )
                    .clicked()
                {
                    self.zoom_preset(scale);
                    ui.close();
                }
            }
        });
        let read = slot(52.);
        let edit = self.browse.options.quick_edit.then(|| slot(52.)).flatten();
        let info = slot(52.);
        let compare = self
            .browse
            .options
            .quick_compare
            .then(|| slot(52.))
            .flatten();
        if let Some(rect) = read
            && viewer_ui::edge_action(
                ui,
                rect,
                "quick_read",
                "识别",
                !modal && ready,
                self.reader.active(),
                false,
            )
            .on_hover_text("提取文字 · Shift+C\n框选复制 · Shift+X\n二维码与条码 · Shift+D")
            .clicked()
        {
            if self.reader.active() {
                self.reader.close();
            } else {
                self.begin_reading(recognition_ui::Action::Text, ui.ctx());
            }
        }
        if let Some(rect) = compare {
            let active = self.comparison.active();
            let can_compare = ready && self.playback.is_none() && !self.canvas_unavailable;
            if viewer_ui::edge_action(
                ui,
                rect,
                "quick_compare",
                "对比",
                !modal && (active || can_compare),
                active,
                false,
            )
            .on_hover_text(if active {
                "退出 A / B 对比"
            } else {
                "固定为 A 图，切换另一张作为 B 图"
            })
            .clicked()
            {
                if active {
                    self.close_comparison();
                } else {
                    self.close_inspector();
                    self.pin_comparison(ui.ctx());
                }
            }
        }
        if let Some(rect) = info
            && viewer_ui::edge_action(
                ui,
                rect,
                "quick_info",
                "信息",
                !modal,
                self.info_open,
                false,
            )
            .on_hover_text("图片信息 · I")
            .clicked()
        {
            self.toggle_info_panel();
        }
        if let Some(rect) = edit
            && viewer_ui::edge_action(
                ui,
                rect,
                "quick_edit",
                "编辑",
                !modal && ready,
                self.editing,
                false,
            )
            .on_hover_text(if self.playback.is_some() {
                "提取当前帧为静态副本 · E"
            } else {
                "编辑 · E\n画笔工具 · B"
            })
            .clicked()
        {
            self.toggle_edit_panel();
        }
    }
}
