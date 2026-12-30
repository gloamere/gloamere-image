use super::*;

impl ImageApp {
    pub(super) fn viewer_shortcuts(&mut self, ctx: &egui::Context) {
        if !self.document_blocked() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if egui::Popup::is_any_open(ctx) {
                egui::Popup::close_all(ctx);
            } else if self.more_open {
                self.more_open = false;
                ctx.memory_mut(|memory| memory.request_focus(viewer_ui::icon_id(Icon::More)));
            } else if self.error.is_some() {
                self.error = None;
            } else if self.ai_view.confirm.is_some() {
                self.ai_view.confirm = None;
            } else if self.capture_modal() {
                self.dismiss_capture();
            } else if self.settings_page.is_some() {
                if self.commands.recording.take().is_none() {
                    self.dismiss_settings();
                }
                return;
            } else if self.extract_dialog {
                self.extract_dialog = false;
            } else if self.pending_intent.is_some() && !self.pending_export {
                self.resolve_pending_choice(3, ctx);
            } else if self.path_dialog {
                self.path_dialog = false;
            } else if self.export_dialog {
                self.close_export();
                self.pending_intent = None;
                self.pending_export = false;
            } else if self.reader.active() {
                self.reader.escape();
            } else if self.browse.running {
                self.toggle_slideshow();
            } else if self.marks.enabled {
                self.marks.close();
            } else if self.crop_selecting {
                self.crop_selecting = false;
                self.crop_anchor = None;
            } else if self.editing {
                self.editing = false;
            } else if self.info_open {
                self.info_open = false;
            } else if self.fullscreen {
                self.fullscreen = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            }
        }
        if self.info_open {
            self.start_provenance(ctx);
        }
        let root_keyboard =
            ctx.viewport_id() == egui::ViewportId::ROOT && ctx.input(|input| input.raw.focused);
        let viewer_keyboard = root_keyboard
            && (!ctx.egui_wants_keyboard_input() || viewer_ui::command_has_focus(ctx));
        if root_keyboard
            && !self.dialog_open()
            && (viewer_keyboard || self.more_open || egui::Popup::is_any_open(ctx))
            && ctx.input(|i| i.key_pressed(egui::Key::F10))
        {
            egui::Popup::close_all(ctx);
            self.more_open = !self.more_open;
            if !self.more_open {
                ctx.memory_mut(|memory| memory.request_focus(viewer_ui::icon_id(Icon::More)));
            }
        }
        if self.more_open {
            ctx.memory_mut(|memory| {
                memory.set_modal_layer(egui::LayerId::new(
                    egui::Order::Foreground,
                    egui::Id::new("viewer-more-menu"),
                ))
            });
        }
        if root_keyboard
            && !self.dialog_open()
            && !self.more_open
            && !egui::Popup::is_any_open(ctx)
            && (self.reader.active() || viewer_keyboard)
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F))
        {
            if !self.reader.active() {
                self.begin_reading(recognition_ui::Action::Text, ctx);
            }
            self.reader.open_find();
            return;
        }
        if viewer_keyboard
            && !self.dialog_open()
            && !egui::Popup::is_any_open(ctx)
            && !self.more_open
        {
            if self.tabs_key(ctx) {
                return;
            }
            if self.viewer_action_keys(ctx) {
                return;
            }
            if !self.reader.active()
                && !ctx.text_edit_focused()
                && !self.marks.enabled
                && !self.crop_selecting
                && !self.editing
                && ctx.input(|i| i.modifiers.is_none() && i.key_pressed(egui::Key::Delete))
            {
                self.show_library(ctx, true);
                return;
            }
            if let Some(action) = recognition_ui::Action::shortcut(ctx) {
                self.begin_reading(action, ctx);
            }
            self.reader.key(ctx);
            if ctx.input(|i| i.modifiers.is_none()) {
                if !self.reader.active()
                    && self.canvas_actions_ready()
                    && ctx.input(|i| i.key_pressed(egui::Key::B))
                {
                    self.open_brush();
                } else if ctx.input(|i| i.key_pressed(egui::Key::I)) {
                    self.toggle_info_panel();
                } else if ctx.input(|i| i.key_pressed(egui::Key::E)) {
                    self.toggle_edit_panel();
                } else if ctx.input(|i| i.key_pressed(egui::Key::F2)) {
                    self.begin_rename();
                }
            }
            if self.playback.is_some()
                && ctx.input(|i| i.key_pressed(egui::Key::Space))
                && !ctx.memory(|m| m.focused().is_some())
            {
                self.toggle_playback();
            }
            if !ctx.text_edit_focused() {
                let paste = ctx.input(|i| {
                    (i.modifiers.command && i.key_pressed(egui::Key::V))
                        || i.events.iter().any(|e| matches!(e, egui::Event::Paste(_)))
                });
                let copy = ctx.input(|i| {
                    (i.modifiers.command && i.key_pressed(egui::Key::C))
                        || i.events.iter().any(|e| matches!(e, egui::Event::Copy))
                });
                if paste {
                    self.request_intent(PendingIntent::Clipboard, ctx);
                } else if copy && self.reader.active() {
                    self.reader.copy();
                } else if copy {
                    self.copy_image(ctx);
                }
            }
            if ctx
                .input(|i| i.key_pressed(egui::Key::R) && !i.modifiers.command && !i.modifiers.alt)
            {
                let operation = if ctx.input(|i| i.modifiers.shift) {
                    EditOp::Rotate270
                } else {
                    EditOp::Rotate90
                };
                self.start_edit(operation, ctx);
            }
            if ctx.input(|i| i.key_pressed(egui::Key::PageDown)) {
                if let Some(pdf) = self.pdf_page() {
                    self.select_pdf_page(pdf.page.saturating_add(1));
                } else if self.long_image {
                    self.long_scroll += self.canvas_viewport.map_or(200.0, |r| r.height() * 0.9);
                } else {
                    self.navigate(1);
                }
            }
            if ctx.input(|i| i.key_pressed(egui::Key::PageUp)) {
                if let Some(pdf) = self.pdf_page() {
                    self.select_pdf_page(pdf.page.saturating_sub(1));
                } else if self.long_image {
                    self.long_scroll -= self.canvas_viewport.map_or(200.0, |r| r.height() * 0.9);
                } else {
                    self.navigate(-1);
                }
            }
            if ctx.input(|i| i.key_pressed(egui::Key::Home)) {
                if self.long_image && ctx.input(|i| i.modifiers.ctrl) {
                    self.long_scroll = 0.0;
                } else {
                    self.ai_select_boundary(false);
                }
            }
            if ctx.input(|i| i.key_pressed(egui::Key::End)) {
                if self.long_image && ctx.input(|i| i.modifiers.ctrl) {
                    self.long_to_bottom = true;
                } else {
                    self.ai_select_boundary(true);
                }
            }
            if ctx.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
                self.navigate(1);
            }
            if ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
                self.navigate(-1);
            }
            if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::O)) {
                self.open_dialog();
            }
            if ctx.input(|i| i.modifiers.is_none() && i.key_pressed(egui::Key::F)) {
                self.fit_window();
            }
            if ctx.input(|i| i.modifiers.is_none() && i.key_pressed(egui::Key::Num1)) {
                self.actual_pixels();
            }
            if ctx
                .input(|i| i.modifiers.command && i.modifiers.shift && i.key_pressed(egui::Key::S))
            {
                self.begin_export();
            }
            if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Z)) {
                if ctx.input(|i| i.modifiers.shift) {
                    self.redo_edit(ctx);
                } else {
                    self.undo_edit(ctx);
                }
            }
            if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Y)) {
                self.redo_edit(ctx);
            }
            if ctx.input(|i| i.key_pressed(egui::Key::F5)) {
                self.reload_current();
            }
            if ctx.input(|i| i.key_pressed(egui::Key::F11)) {
                self.toggle_fullscreen(ctx);
            }
        }
    }
}
