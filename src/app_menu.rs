use super::*;
use light_image_tool::settings::Appearance;

impl ImageApp {
    pub(super) fn more_menu_contents(
        &mut self,
        ui: &mut egui::Ui,
        ready: bool,
        newly_opened: bool,
        ctx: &egui::Context,
    ) -> bool {
        let colors = crate::app_theme::palette(ui.ctx());
        let mut close = false;
        ui.horizontal(|ui| {
            ui.add(egui::Image::new(&self.brand_texture).fit_to_exact_size(Vec2::splat(22.0)));
            ui.label(
                egui::RichText::new(viewer_ui::PRODUCT_NAME).font(app_theme::emphasis(ctx, 15.)),
            );
            dialog_ui::right(ui, |ui| {
                let button = ui.add(ActionButton::new(Icon::Settings, "设置"));
                #[cfg(windows)]
                probe_ui::record(ctx, "settings_open".into(), "设置", &button, false, true);
                if button.clicked() {
                    self.settings_page = Some(settings_ui::Page::Appearance);
                    close = true;
                }
            });
        });
        ui.separator();
        if ui
            .add(ActionButton::new(Icon::List, "查找工具 · Ctrl+K").menu())
            .clicked()
        {
            self.search_tools();
            close = true;
        }
        #[cfg(windows)]
        if ui
            .add(ActionButton::new(Icon::Region, "截图与贴图").menu())
            .clicked()
        {
            self.show_capture_panel();
            close = true;
        }
        let path = ui.add(ActionButton::new(Icon::Open, "通过路径打开…").menu());
        if newly_opened {
            path.request_focus();
        }
        if path.clicked() {
            self.path_dialog = true;
            close = true;
        }
        let list = ui.add(
            ActionButton::new(Icon::List, "图片列表")
                .selected(self.list_selected(ctx.viewport_rect().width()))
                .menu(),
        );
        #[cfg(test)]
        {
            self.menu_list_rect = Some(list.rect);
        }
        if list.clicked() {
            self.toggle_visible_list(ctx.viewport_rect().width());
            close = true;
        }
        let edit = ui.add_enabled(
            ready,
            ActionButton::new(
                Icon::Crop,
                if self.playback.is_some() {
                    "提取当前帧为静态副本"
                } else {
                    "裁剪 / 缩放 / 标注"
                },
            )
            .selected(self.editing)
            .menu(),
        );
        #[cfg(test)]
        {
            self.menu_edit_rect = Some(edit.rect);
        }
        if edit.clicked() {
            self.toggle_edit_panel();
            close = true;
        }
        ui.separator();
        close |= self.reader_menu(ui, ready);
        if ui
            .add(
                ActionButton::new(
                    Icon::Filter,
                    &self
                        .commands
                        .bindings
                        .named(settings::bindings::Action::Toolbox, "图片工具箱"),
                )
                .menu(),
            )
            .clicked()
        {
            self.show_desk(ui.ctx(), desk_ui::Page::Office);
            close = true;
        }
        if ui
            .add(
                ActionButton::new(
                    Icon::List,
                    &self
                        .commands
                        .bindings
                        .named(settings::bindings::Action::Library, "图片库"),
                )
                .menu(),
            )
            .clicked()
        {
            self.show_library(ctx, false);
            close = true;
        }
        close |= self.ai_detection_menu_entry(ui);
        ui.separator();
        if ui
            .add_enabled(
                !self.loading && self.work.is_none(),
                ActionButton::new(
                    Icon::List,
                    &self
                        .commands
                        .bindings
                        .named(settings::bindings::Action::Batch, "批量处理"),
                )
                .menu(),
            )
            .clicked()
        {
            self.begin_batch(ctx);
            close = true;
        }
        viewer_ui::probe_collapsing(ui, "文件", |ui| {
            if ui
                .add(ActionButton::new(Icon::Plus, "新标签打开 · Ctrl+T").menu())
                .clicked()
            {
                self.open_tabs_dialog(ctx);
                close = true;
            }
            if self.tabs.can_reopen()
                && ui
                    .add(ActionButton::new(Icon::Restore, "恢复关闭的标签 · Ctrl+Shift+T").menu())
                    .clicked()
            {
                self.tab_command(tab_ui::Command::Reopen, ctx);
                close = true;
            }
            let file = self.current_file_path().is_some() && self.work.is_none();
            if ui
                .add_enabled(
                    file,
                    ActionButton::new(Icon::Refresh, "重新载入当前图片 · F5").menu(),
                )
                .clicked()
            {
                self.reload_current();
                close = true;
            }
            if ui
                .add_enabled(file, ActionButton::new(Icon::Open, "在文件夹中显示").menu())
                .clicked()
            {
                self.show_current_in_folder(ctx);
                close = true;
            }
            if ui
                .add_enabled(file, ActionButton::new(Icon::Copy, "复制文件路径").menu())
                .clicked()
            {
                self.copy_path(ctx);
                close = true;
            }
            if ui
                .add_enabled(
                    ready,
                    ActionButton::new(
                        Icon::Copy,
                        if self.reader.active() {
                            "复制完整图像"
                        } else if self.playback.is_some() {
                            "复制当前帧 · Ctrl+C"
                        } else {
                            "复制图像 · Ctrl+C"
                        },
                    )
                    .menu(),
                )
                .clicked()
            {
                self.copy_image(ctx);
                close = true;
            }
            if ui
                .add_enabled(
                    !self.loading && self.work.is_none(),
                    ActionButton::new(Icon::Paste, "从剪贴板打开 · Ctrl+V").menu(),
                )
                .clicked()
            {
                self.request_intent(PendingIntent::Clipboard, ctx);
                close = true;
            }
            if ui
                .add_enabled(
                    ready,
                    ActionButton::new(Icon::Export, "导出新副本 · Ctrl+Shift+S").menu(),
                )
                .clicked()
            {
                self.begin_export();
                close = true;
            }
        });
        viewer_ui::probe_collapsing(ui, "查看", |ui| {
            close |= self.browse_menu(ui);
            viewer_ui::probe_collapsing(ui, "素材排序与筛选", |ui| {
                self.browser_sort_filter_ui(ui)
            });
            let alpha = !self.comparison.active()
                && self.playback.is_none()
                && !self.loading
                && self.work.is_none();
            if self.inspector.menu(ui, self.pixels.as_ref(), alpha) {
                self.refresh_texture(ctx);
                self.refresh_pinned_sampler();
            }
            viewer_ui::probe_collapsing(ui, "双图 A/B 对比", |ui| {
                close |= self.comparison_menu(ui);
            });
            if ui
                .add_enabled(
                    self.canvas_actions_ready(),
                    ActionButton::new(Icon::Pin, "贴图置顶（独立参考窗）").menu(),
                )
                .on_hover_text(if self.playback.is_some() {
                    "冻结当前动画帧为独立参考窗，原动画继续播放。"
                } else {
                    "创建独立置顶参考窗，继续在主窗口浏览其他图片。"
                })
                .clicked()
            {
                self.create_sticker(ctx);
                close = true;
            }
            let mut top = self.reference_on_top;
            if ui.checkbox(&mut top, "当前窗口置顶").changed() {
                self.set_reference_on_top(top, ctx);
                close = true;
            }
            ui.small("当前窗口置顶保留窗口大小和位置，不创建独立贴图。");
            if ui
                .add_enabled(
                    ready,
                    ActionButton::new(Icon::FitWidth, "长图适应宽度")
                        .selected(self.long_image)
                        .menu(),
                )
                .clicked()
            {
                self.enter_long_image();
                close = true;
            }
            if ui
                .add_enabled(
                    ready,
                    ActionButton::new(Icon::Actual, "实际像素 1:1 · 1").menu(),
                )
                .clicked()
            {
                self.actual_pixels();
                close = true;
            }
            if ui
                .add(
                    ActionButton::new(Icon::Fullscreen, "全屏 · F11")
                        .selected(self.fullscreen)
                        .menu(),
                )
                .clicked()
            {
                self.toggle_fullscreen(ctx);
                close = true;
            }
        });
        viewer_ui::probe_collapsing(ui, "编辑", |ui| {
            if ui
                .add_enabled(
                    ready && !self.undo.is_empty(),
                    ActionButton::new(Icon::Undo, "撤销 · Ctrl+Z").menu(),
                )
                .clicked()
            {
                self.undo_edit(ctx);
                close = true;
            }
            if ui
                .add_enabled(
                    ready && !self.redo.is_empty(),
                    egui::Button::new("重做 · Ctrl+Y / Ctrl+Shift+Z"),
                )
                .clicked()
            {
                self.redo_edit(ctx);
                close = true;
            }
            if ui
                .add_enabled(
                    ready,
                    ActionButton::new(Icon::Rotate, "右转 90° · R").menu(),
                )
                .clicked()
            {
                self.start_edit(EditOp::Rotate90, ctx);
                close = true;
            }
            if ui
                .add_enabled(
                    ready,
                    ActionButton::new(Icon::RotateLeft, "左转 90° · Shift+R").menu(),
                )
                .clicked()
            {
                self.start_edit(EditOp::Rotate270, ctx);
                close = true;
            }
        });
        ui.separator();
        let appearance_menu = ui.add(ActionButton::new(Icon::Theme, "外观").menu());
        egui::Popup::menu(&appearance_menu).width(150.).show(|ui| {
            for (mode, label) in [
                (Appearance::System, "跟随系统"),
                (Appearance::Light, "浅色"),
                (Appearance::Dark, "深色"),
            ] {
                let choice = ui.selectable_label(self.preferences.appearance == mode, label);
                #[cfg(test)]
                ui.ctx().data_mut(|data| {
                    data.insert_temp(egui::Id::new(("appearance-choice", label)), choice.rect)
                });
                if choice.clicked() {
                    self.set_appearance(ui.ctx(), mode);
                    close = true;
                    ui.close();
                }
            }
        });
        #[cfg(test)]
        ui.ctx().data_mut(|data| {
            data.insert_temp(
                egui::Id::new("appearance-menu-trigger"),
                appearance_menu.rect,
            )
        });
        appearance_menu.on_hover_text("跟随系统，或为查看器单独选择浅色、深色");
        if ui
            .add(
                ActionButton::new(Icon::Info, "信息与来源 · I")
                    .selected(self.info_open)
                    .menu(),
            )
            .clicked()
        {
            self.toggle_info_panel();
            close = true;
        }
        ui.separator();
        ui.add(
            egui::Label::new(
                egui::RichText::new(&self.status)
                    .size(13.)
                    .color(colors.muted),
            )
            .truncate(),
        )
        .on_hover_text(&self.status);
        if let Some(warning) = &self.settings_warning {
            ui.colored_label(colors.warning, warning);
        }
        ui.add_space(2.);
        close
    }
}
