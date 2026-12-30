//! Editor tools share the document commands used by the canvas and shortcuts.
use super::*;

impl ImageApp {
    pub(super) fn editor_contents(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.spacing_mut().item_spacing.x = 4.;
        if ui.available_height() < 230. {
            ui.spacing_mut().interact_size.y = 25.;
            ui.spacing_mut().button_padding.y = 2.;
            ui.spacing_mut().item_spacing.y = 3.;
        }
        ui.horizontal(|ui| {
            if ui
                .add(
                    CompactAction::new(Icon::Crop, "裁剪参数")
                        .caption("裁剪")
                        .selected(!self.resize_tool && !self.marks.enabled),
                )
                .clicked()
            {
                self.marks.close();
                self.resize_tool = false;
            }
            if ui
                .add(
                    CompactAction::new(Icon::ResizeApply, "缩放参数")
                        .caption("缩放")
                        .selected(self.resize_tool && !self.marks.enabled),
                )
                .clicked()
            {
                self.marks.close();
                self.resize_tool = true;
                self.crop_selecting = false;
                self.crop_anchor = None;
            }
            let annotation = ui
                .selectable_label(self.marks.enabled, "标注")
                .on_hover_text("箭头、画笔、荧光笔和橡皮擦 · B 快速打开画笔");
            #[cfg(windows)]
            probe_ui::record(&ctx, "annotate".into(), "标注", &annotation, false, true);
            if annotation.clicked() {
                self.enable_annotation();
            }
        });
        ui.separator();
        if self.marks.enabled {
            self.marks.panel(ui);
        } else if self.resize_tool {
            self.resize_controls(ui);
        } else {
            self.crop_controls(ui);
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.weak("变换");
            if ui
                .add(
                    CompactAction::new(Icon::RotateLeft, "逆时针旋转 90°")
                        .help("逆时针旋转 90° · Shift+R"),
                )
                .clicked()
            {
                self.start_edit(EditOp::Rotate270, &ctx);
            }
            if ui
                .add(CompactAction::new(Icon::Rotate, "顺时针旋转 90°").help("顺时针旋转 90° · R"))
                .clicked()
            {
                self.start_edit(EditOp::Rotate90, &ctx);
            }
            if ui.add(CompactAction::new(Icon::Flip, "水平翻转")).clicked() {
                self.start_edit(EditOp::FlipHorizontal, &ctx);
            }
        });
        ui.horizontal(|ui| {
            if ui
                .add(
                    egui::Label::new(
                        egui::RichText::new("历史").color(app_theme::palette(&ctx).accent),
                    )
                    .sense(egui::Sense::click()),
                )
                .on_hover_text("查看编辑记录并跳转")
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                self.show_desk(&ctx, desk_ui::Page::History);
            }
            if ui
                .add_enabled(
                    !self.undo.is_empty(),
                    CompactAction::new(Icon::Undo, "撤销").help("撤销上一次编辑 · Ctrl+Z"),
                )
                .clicked()
            {
                self.undo_edit(&ctx);
            }
            if ui
                .add_enabled(
                    !self.redo.is_empty(),
                    CompactAction::new(Icon::Redo, "重做").help("重做 · Ctrl+Y"),
                )
                .clicked()
            {
                self.redo_edit(&ctx);
            }
            if ui
                .add(
                    CompactAction::new(Icon::Restore, "恢复原图")
                        .help("恢复原图并清除本次编辑记录"),
                )
                .clicked()
            {
                self.request_intent(PendingIntent::Restore, &ctx);
            }
        });
    }

    fn crop_controls(&mut self, ui: &mut egui::Ui) {
        if ui
            .add(
                CompactAction::new(Icon::Crop, "拖拽选择裁剪")
                    .caption(if self.crop_selecting {
                        "结束框选"
                    } else {
                        "拖动框选"
                    })
                    .selected(self.crop_selecting)
                    .help("左键框选，右键平移。Esc 返回浏览平移。"),
            )
            .clicked()
        {
            self.crop_selecting = !self.crop_selecting;
            self.crop_anchor = None;
        }
        if self.crop_selecting && ui.available_height() >= 120. {
            ui.small("左键框选 · 右键平移 · 应用后才裁剪");
        }
        let [w, h] = self.dimensions();
        let wide = ui.available_width() >= 193.;
        egui::Grid::new("crop")
            .num_columns(if wide { 4 } else { 2 })
            .min_col_width(22.)
            .spacing(Vec2::new(6., 6.))
            .show(ui, |ui| {
                for (i, label) in ["左 X", "上 Y", "宽", "高"].iter().enumerate() {
                    let range = match i {
                        0 => 0..=w - 1,
                        1 => 0..=h - 1,
                        2 => 1..=w.saturating_sub(self.crop[0]).max(1),
                        _ => 1..=h.saturating_sub(self.crop[1]).max(1),
                    };
                    ui.label(*label);
                    ui.add(egui::DragValue::new(&mut self.crop[i]).range(range));
                    if !wide || i % 2 == 1 {
                        ui.end_row();
                    }
                }
            });
        if !self.crop_selecting
            && ui
                .add(CompactAction::new(Icon::CropApply, "应用裁剪").caption("应用裁剪"))
                .clicked()
        {
            self.apply_crop(&ui.ctx().clone());
        }
    }

    fn resize_controls(&mut self, ui: &mut egui::Ui) {
        let [w, h] = self.dimensions();
        ui.weak(format!("当前尺寸  {w} × {h} px"));
        ui.checkbox(&mut self.keep_ratio, "锁定宽高比");
        let before = self.resize;
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(&mut self.resize[0]).range(1..=32768));
            ui.label("×");
            ui.add(egui::DragValue::new(&mut self.resize[1]).range(1..=32768));
        });
        if self.keep_ratio {
            if before[0] != self.resize[0] {
                self.resize[1] = (self.resize[0] as f64 * h as f64 / w as f64)
                    .round()
                    .max(1.) as u32;
            } else if before[1] != self.resize[1] {
                self.resize[0] = (self.resize[1] as f64 * w as f64 / h as f64)
                    .round()
                    .max(1.) as u32;
            }
        }
        let [width, height] = self.resize;
        let valid = light_image_tool::pipeline::validate_dimensions(width, height);
        let shrinking = width <= w && height <= h && (w, h) != (width, height);
        ui.add_enabled(
            shrinking,
            egui::Checkbox::new(&mut self.resize_text, "缩小时增强文字"),
        )
        .on_hover_text("适合截图、表格和文档。仅缩小时生效，导出副本也会保留增强效果。");
        if let Err(error) = &valid {
            ui.colored_label(app_theme::palette(ui.ctx()).warning, error.to_string());
        }
        if ui
            .add_enabled(
                valid.is_ok(),
                CompactAction::new(Icon::ResizeApply, "应用缩放").caption("应用缩放"),
            )
            .clicked()
        {
            let op = if shrinking && self.resize_text {
                EditOp::ResizeText { width, height }
            } else {
                EditOp::Resize { width, height }
            };
            self.start_edit(op, &ui.ctx().clone());
        }
    }
}
