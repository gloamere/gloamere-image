use super::*;

impl ImageApp {
    pub(super) fn poll_browser(&mut self, ctx: &egui::Context) {
        if let Some(response) = self.directory_worker.take_result()
            && response.generation == self.directory_generation
            && self.directory_path.as_ref() == Some(&browsing::directory(&response.path))
        {
            self.directory_scanning = false;
            match response.result {
                Ok(listing) => {
                    let previous_paths = self.siblings.clone();
                    self.siblings = if let Some(path) = &self.requested_path {
                        browsing::ensure_current(listing.paths, path)
                            .unwrap_or_else(|_| vec![path.clone()])
                    } else {
                        listing.paths
                    };
                    if let Some(path) = &self.requested_path {
                        self.position = self.siblings.iter().position(|p| p == path).unwrap_or(0);
                    }
                    self.directory_warning = listing
                        .truncated
                        .then(|| "目录较大，列表已到安全上限；可直接打开其他图片".into());
                    self.locate_current = true;
                    if self.siblings != previous_paths {
                        self.ai_view.metadata = listing.metadata;
                        self.ai_sync_scope();
                    } else {
                        self.browser_set_metadata(listing.metadata);
                    }
                }
                Err(ToolError::Cancelled) => {}
                Err(error) => {
                    self.directory_warning =
                        Some(format!("目录列表不可用，仍可查看当前图片：{error}"))
                }
            }
        }
        if let Some(response) = self.thumbnail_worker.take_result() {
            self.accept_thumbnail(response, ctx);
        }
    }
    pub(super) fn refresh_browser(&mut self) {
        if let Some(path) = self.requested_path.clone() {
            self.ai.refresh();
            self.ai_rebuild_view();
            self.directory_generation += 1;
            self.directory_scanning = true;
            self.thumbnail_worker.cancel();
            self.thumbnail_busy = None;
            self.thumbnail_cache.clear();
            self.directory_worker.request(BrowserRequest {
                generation: self.directory_generation,
                path,
                cancel: Cancellation::default(),
            });
        }
    }
    pub(super) fn accept_thumbnail(
        &mut self,
        response: browsing::Response<image::RgbaImage>,
        ctx: &egui::Context,
    ) {
        if !self
            .thumbnail_busy
            .as_ref()
            .is_some_and(|(id, path)| *id == response.generation && path == &response.path)
        {
            return;
        }
        self.thumbnail_busy = None;
        if matches!(response.result, Err(ToolError::Cancelled)) {
            return;
        }
        let previous_attempts = self
            .thumbnail_cache
            .iter()
            .find(|entry| entry.path == response.path)
            .map_or(0, |entry| entry.retry_attempts);
        let previous_texture = self
            .thumbnail_cache
            .iter()
            .find(|entry| entry.path == response.path)
            .and_then(|entry| entry.texture.clone());
        let retryable = response
            .result
            .as_ref()
            .err()
            .is_some_and(browsing::thumbnail_retryable);
        let attempts = if retryable {
            previous_attempts.saturating_add(1)
        } else {
            0
        };
        let retry_after = (retryable && attempts < 3)
            .then(|| Instant::now() + std::time::Duration::from_secs(1 << attempts));
        let texture = response
            .result
            .ok()
            .map(|image| {
                let color = egui::ColorImage::from_rgba_unmultiplied(
                    [image.width() as usize, image.height() as usize],
                    image.as_raw(),
                );
                ctx.load_texture("directory-thumbnail", color, egui::TextureOptions::LINEAR)
            })
            .or(previous_texture);
        self.thumbnail_cache
            .retain(|entry| entry.path != response.path);
        while self.thumbnail_cache.len() >= browsing::THUMBNAIL_CACHE_ENTRIES {
            let oldest = self
                .thumbnail_cache
                .iter()
                .enumerate()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(index, _)| index)
                .unwrap();
            self.thumbnail_cache.swap_remove(oldest);
        }
        self.thumbnail_cache.push(ThumbnailEntry {
            path: response.path,
            texture,
            used: self.frames,
            retry_attempts: attempts,
            retry_after,
        });
    }
    pub(super) fn image_list(&mut self, ui: &mut egui::Ui) {
        let colors = app_theme::palette(ui.ctx());
        let count = self.ai_visible_count();
        let mut hide = false;
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("同目录图片")
                    .size(13.0)
                    .strong()
                    .color(colors.text),
            );
            ui.weak(if count == self.siblings.len() {
                format!("{count} 张")
            } else {
                format!("{count} / {}", self.siblings.len())
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                hide = ui
                    .add(CompactAction::new(Icon::Close, "隐藏图片列表"))
                    .clicked();
            });
        });
        if hide {
            self.toggle_list();
            return;
        }
        self.ai_list_header(ui);
        let indices = self.ai_visible_indices();
        if self.directory_scanning {
            ui.weak("正在读取目录…");
        }
        if let Some(warning) = &self.directory_warning {
            ui.label(egui::RichText::new(warning).small().color(colors.warning));
        }
        ui.add_space(4.0);
        let row_height = 60.0;
        let mut scroll = egui::ScrollArea::vertical()
            .animated(false)
            .id_salt("directory-rows")
            .auto_shrink([false, false]);
        let viewport_changed = self.list_viewport_rect.is_none_or(|previous| {
            (previous.height() - ui.available_height()).abs() > 1.0
                || (previous.width() - ui.available_width()).abs() > 2.0
        });
        if self.locate_current || viewport_changed {
            let top = indices
                .iter()
                .position(|index| *index == self.position)
                .unwrap_or(0) as f32
                * (row_height + ui.spacing().item_spacing.y);
            let state = egui::scroll_area::State::load(
                ui.ctx(),
                ui.make_persistent_id(egui::IdSalt::new("directory-rows")),
            );
            let offset = state
                .zip(self.list_viewport_rect)
                .map_or(top, |(state, viewport)| {
                    // Navigation only scrolls enough to reveal an off-screen row.
                    // Clicking a visible row must not move the list under the pointer.
                    state.offset.y.clamp(
                        (top + row_height - ui.available_height().min(viewport.height()))
                            .max(0.0)
                            .min(top),
                        top,
                    )
                });
            scroll = scroll.vertical_scroll_offset(offset);
            self.locate_current = false;
        }
        let mut select = None;
        let mut hover = None;
        let mut in_tab = None;
        let mut request = None;
        let mut visible = Vec::new();
        self.selected_list_row_rect = None;
        let output = scroll.show_rows(ui, row_height, indices.len(), |ui, rows| {
            for row in rows {
                let index = indices[row];
                let path = self.siblings[index].clone();
                visible.push(path.clone());
                let (_, rect) = ui.allocate_space(Vec2::new(ui.available_width(), row_height));
                let response = ui.interact(
                    rect,
                    ui.make_persistent_id(("directory-row", &path)),
                    egui::Sense::click(),
                );
                let selected = self.requested_path.as_ref() == Some(&path);
                if selected {
                    self.selected_list_row_rect = Some(rect);
                }
                let fill = if selected {
                    colors.selected
                } else if response.hovered() {
                    colors.hover
                } else {
                    Color32::TRANSPARENT
                };
                ui.painter().rect_filled(rect, 5.0, fill);
                if selected {
                    ui.painter().rect_filled(
                        Rect::from_min_size(
                            rect.left_center() - Vec2::new(0.0, 12.0),
                            Vec2::new(2.0, 24.0),
                        ),
                        1.0,
                        colors.accent,
                    );
                }
                if response.has_focus() {
                    ui.painter().rect_stroke(
                        rect,
                        5.0,
                        egui::Stroke::new(1.5, colors.accent),
                        egui::StrokeKind::Inside,
                    );
                }
                let image_rect =
                    Rect::from_min_size(rect.min + Vec2::new(9.0, 7.0), Vec2::splat(46.0));
                ui.painter().rect_filled(image_rect, 3.0, colors.hover);
                if let Some(entry) = self
                    .thumbnail_cache
                    .iter_mut()
                    .find(|entry| entry.path == path)
                {
                    entry.used = self.frames;
                    if let Some(retry_after) = entry.retry_after {
                        let now = Instant::now();
                        if now >= retry_after {
                            if request.is_none() {
                                request = Some(path.clone());
                            }
                        } else {
                            ui.ctx().request_repaint_after(retry_after - now);
                        }
                    }
                    if let Some(texture) = &entry.texture {
                        let image_size = texture.size_vec2();
                        let size = image_size * (46.0 / image_size.x.max(image_size.y));
                        ui.painter().image(
                            texture.id(),
                            Rect::from_center_size(image_rect.center(), size),
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    } else {
                        ui.painter().text(
                            image_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "!",
                            egui::FontId::proportional(18.0),
                            colors.muted,
                        );
                    }
                } else if request.is_none() {
                    request = Some(path.clone());
                }
                let decision = self.ai.decision(&path);
                if self.ai.settings().show_badges
                    && let Some(badge) = &decision.badge
                {
                    let label = ai_ui::thumbnail_badge_label(&decision, badge);
                    viewer_ui::paint_ai_badge(
                        &ui.painter_at(image_rect),
                        image_rect.left_bottom() - Vec2::new(0.0, 19.0),
                        label,
                        decision.suspected,
                        decision.manual_active,
                        false,
                    );
                }
                let text_rect = Rect::from_min_max(
                    rect.min + Vec2::new(65.0, 4.0),
                    rect.max - Vec2::splat(8.0),
                );
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let text_painter = ui.painter().with_clip_rect(text_rect);
                let name_color = if selected { colors.accent } else { colors.text };
                let mut title = egui::RichText::new(&*name).size(13.0).color(name_color);
                if selected {
                    title = title.strong();
                }
                let galley = egui::WidgetText::from(title).into_galley(
                    ui,
                    Some(egui::TextWrapMode::Truncate),
                    text_rect.width().max(0.0),
                    egui::TextStyle::Body,
                );
                text_painter.galley(text_rect.min + Vec2::new(0.0, 4.0), galley, name_color);
                let format = path
                    .extension()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_uppercase();
                text_painter.text(
                    text_rect.min + Vec2::new(0.0, 29.0),
                    egui::Align2::LEFT_TOP,
                    format!("{} / {} · {format}", index + 1, self.siblings.len()),
                    egui::FontId::proportional(12.0),
                    colors.muted,
                );
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::SelectableLabel,
                        true,
                        selected,
                        format!("{} {} · {}", index + 1, name, decision.label),
                    )
                });
                if response.hovered() {
                    hover = Some(index);
                }
                response.clone().on_hover_text(format!(
                    "{}\n{}\n空格预览 · Ctrl+单击在新标签打开",
                    path.file_name().unwrap_or_default().to_string_lossy(),
                    decision.label
                ));
                if response.middle_clicked()
                    || response.clicked() && ui.input(|i| i.modifiers.command)
                {
                    in_tab = Some(path.clone());
                } else if response.clicked()
                    || (response.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                {
                    select = Some(index);
                }
            }
        });
        self.tabs.set_hover(hover);
        if let Some(file) = in_tab {
            self.tab_command(tab_ui::Command::Add(vec![file]), ui.ctx());
        }
        self.ai.prioritize_visible(&visible);
        self.list_viewport_rect = Some(output.inner_rect);
        if let Some(smoke) = &self.smoke {
            let trace = serde_json::json!({"viewport":self.list_viewport_rect.map(|r|[r.min.x,r.min.y,r.max.x,r.max.y]),"selected":self.selected_list_row_rect.map(|r|[r.min.x,r.min.y,r.max.x,r.max.y]),"offset":[output.state.offset.x,output.state.offset.y],"content_size":[output.content_size.x,output.content_size.y]});
            let _ = std::fs::write(
                smoke.directory.join("list-layout.json"),
                serde_json::to_vec_pretty(&trace).unwrap_or_default(),
            );
        }
        if self.thumbnail_cache.len() >= browsing::THUMBNAIL_CACHE_ENTRIES {
            self.thumbnail_cache
                .retain(|entry| visible.contains(&entry.path));
        }
        if let Some(position) = select {
            self.select_image(position);
        }
        if self.thumbnail_busy.is_none()
            && !self.loading
            && self.work.is_none()
            && let Some(path) = request
        {
            self.thumbnail_sequence += 1;
            self.thumbnail_busy = Some((self.thumbnail_sequence, path.clone()));
            self.thumbnail_worker.request(BrowserRequest {
                generation: self.thumbnail_sequence,
                path,
                cancel: Cancellation::default(),
            });
            // This starts after logic() has decided whether to poll; workers never lock egui.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(16));
        }
    }
}
