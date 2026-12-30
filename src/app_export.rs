//! Export dialog state is independent from the canvas and the published file.
//! One optional inspection worker per task, created on demand.
use super::*;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PreviewKey {
    pub format: ExportFormat,
    pub quality: u8,
    pub matte: [u8; 3],
}

#[derive(Default)]
pub(super) struct Draft {
    folder: String,
    stem: String,
    path_checked: Option<PathBuf>,
    path_error: Option<String>,
    path_probe: Option<BrowserWorker<()>>,
    size_key: Option<PreviewKey>,
    size_ready_at: Option<Instant>,
    size_probe: Option<BrowserWorker<u64>>,
    size: Option<String>,
    pub preview_error: Option<String>,
}
impl Draft {
    pub fn reset(&mut self, name: &str) {
        self.cancel();
        let path = std::path::Path::new(name);
        self.stem = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.folder = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map_or_else(|| ".".into(), |p| p.to_string_lossy().into_owned());
    }
    pub fn cancel(&mut self) {
        if let Some(worker) = &self.path_probe {
            worker.cancel();
        }
        if let Some(worker) = &self.size_probe {
            worker.cancel();
        }
        self.path_checked = None;
        self.path_error = None;
        self.size = None;
        self.size_key = None;
        self.size_ready_at = None;
        self.preview_error = None;
    }
    pub fn shutdown(&mut self) {
        self.cancel();
        if let Some(worker) = &mut self.path_probe {
            worker.shutdown();
        }
        if let Some(worker) = &mut self.size_probe {
            worker.shutdown();
        }
    }
    fn destination(&self, ext: &str) -> light_image_tool::Result<PathBuf> {
        let folder = self.folder.trim().trim_matches('"');
        if folder.is_empty() {
            return Err(ToolError::Invalid("请选择保存目录".into()));
        }
        let mut stem = self.stem.as_str();
        if let Some((base, suffix)) = stem.rsplit_once('.')
            && (suffix.eq_ignore_ascii_case(ext)
                || (ext == "jpg" && suffix.eq_ignore_ascii_case("jpeg")))
        {
            stem = base;
        }
        let target = PathBuf::from(folder).join(format!("_.{ext}"));
        rename_fs::rename_target(&target, stem)
    }
    fn check_destination(
        &mut self,
        ctx: &egui::Context,
        generation: u64,
        ext: &str,
        output: &mut String,
    ) {
        let target = match self.destination(ext) {
            Ok(target) => target,
            Err(error) => {
                if let Some(worker) = &self.path_probe {
                    worker.cancel();
                }
                self.path_checked = None;
                self.path_error = Some(error.to_string());
                return;
            }
        };
        let worker = self.path_probe.get_or_insert_with(|| {
            BrowserWorker::new("export-destination", ctx.clone(), |path, cancel| {
                cancel.check()?;
                if path.try_exists()? {
                    return Err(ToolError::Invalid("名称已存在，请更换文件名".into()));
                }
                if !path.parent().is_some_and(|p| p.is_dir()) {
                    return Err(ToolError::Invalid("保存目录不存在或不可访问".into()));
                }
                Ok(())
            })
        });
        if self.path_checked.as_ref() != Some(&target) {
            self.path_error = None;
            *output = target.to_string_lossy().into_owned();
            worker.request(BrowserRequest {
                generation,
                path: target.clone(),
                cancel: Cancellation::default(),
            });
            self.path_checked = Some(target.clone());
        }
        if let Some(result) = worker.take_result()
            && result.generation == generation
            && result.path == target
        {
            self.path_error = result.result.err().map(|error| error.to_string());
        }
        if worker.is_busy() {
            ctx.request_repaint_after(Duration::from_millis(35));
        }
    }
}

/// Keep white and black swatches visible against either window theme.
pub(super) fn color_button(ui: &mut egui::Ui, color: &mut [u8; 3]) -> egui::Response {
    let response = ui.color_edit_button_srgb(color);
    ui.painter().rect_stroke(
        response.rect,
        3.,
        egui::Stroke::new(1., app_theme::palette(ui.ctx()).muted),
        egui::StrokeKind::Inside,
    );
    response
}

/// Native sliders use the input background for their rail. Use the shared
/// palette so the complete quality range remains visible in both themes.
pub(super) fn jpeg_quality(ui: &mut egui::Ui, quality: &mut u8, extra: f32) {
    let colors = app_theme::palette(ui.ctx());
    ui.label("质量");
    let width = (ui.available_width() - extra - 68.).min(156.);
    if width >= 50. {
        ui.scope(|ui| {
            ui.spacing_mut().slider_width = width;
            ui.spacing_mut().slider_rail_height = 5.;
            ui.visuals_mut().widgets.inactive.bg_fill = colors.border;
            ui.visuals_mut().selection.bg_fill = colors.accent;
            controls::slider(
                ui,
                egui::Slider::new(quality, 1..=100)
                    .show_value(false)
                    .trailing_fill(true),
            );
        });
    }
    ui.add(egui::DragValue::new(quality).range(1..=100))
        .on_hover_text("图像质量 · 1 至 100");
}

pub(super) fn formats(ui: &mut egui::Ui, format: ExportFormat, scope: &str) -> ExportFormat {
    let items = [
        ExportFormat::Png,
        ExportFormat::Jpeg,
        ExportFormat::Webp,
        ExportFormat::Avif,
    ];
    let index = if format.is_jpeg() {
        1
    } else {
        items.iter().position(|f| *f == format).unwrap_or_default()
    };
    let labels = ["PNG", "JPEG", "WebP", "AVIF"];
    let mut result = format;
    let responses = dialog_ui::segments(ui, ui.available_width(), labels, index, [true; 4]);
    for (i, response) in responses.into_iter().enumerate() {
        #[cfg(windows)]
        probe_ui::record(
            ui.ctx(),
            format!("{scope}_{}", labels[i].to_lowercase()),
            labels[i],
            &response,
            false,
            true,
        );
        if response.clicked() && index != i {
            result = items[i];
        }
        response.on_hover_text(
            [
                "无损，保留透明像素",
                "可限制文件大小，透明区域合并到底色",
                "无损 WebP，保留透明像素",
                "有损 AVIF，保留透明通道，编码需要更长时间",
            ][i],
        );
    }
    #[cfg(not(windows))]
    let _ = scope;
    result
}
pub(super) fn limit_ui(ui: &mut egui::Ui, format: ExportFormat) -> ExportFormat {
    if !format.is_jpeg() {
        return format;
    }
    let mut limit = matches!(format, ExportFormat::Target(_));
    let mut kb = if let ExportFormat::Target(n) = format {
        n
    } else {
        200
    };
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut limit, "限制文件大小");
        if limit {
            ui.add(
                egui::DragValue::new(&mut kb)
                    .range(4..=65536)
                    .suffix(" KiB"),
            );
        }
    });
    if limit {
        dialog_ui::note(ui, "优先保留原尺寸，必要时等比缩小。");
        ExportFormat::Target(kb)
    } else {
        ExportFormat::Jpeg
    }
}
impl ImageApp {
    pub(super) fn preview_key(&self) -> PreviewKey {
        PreviewKey {
            format: self.format,
            quality: self.quality,
            matte: self.matte,
        }
    }
    pub(super) fn export_options(&self) -> ExportOptions {
        ExportOptions {
            format: self.format,
            quality: self.quality,
            matte: self.matte,
            destination: self.export_name.clone().into(),
        }
    }

    fn update_size_hint(&mut self, ctx: &egui::Context) {
        if self.format == ExportFormat::Avif {
            self.export_draft.size = Some("保存时编码并回读".into());
            return;
        }
        let options = self.export_options();
        let key = self.preview_key();
        let draft = &mut self.export_draft;
        if draft.size_key != Some(key) {
            if let Some(worker) = &draft.size_probe {
                worker.cancel();
            }
            draft.size_key = Some(key);
            draft.size = None;
            draft.size_ready_at = Some(Instant::now() + Duration::from_millis(320));
        }
        if let Some(at) = draft.size_ready_at {
            let now = Instant::now();
            if at > now {
                ctx.request_repaint_after(at - now);
                return;
            }
            let Some(pixels) = self.pixels.clone() else {
                return;
            };
            draft.size_ready_at = None;
            let worker = draft.size_probe.get_or_insert_with(|| {
                BrowserWorker::new("export-size", ctx.clone(), |_, _| Ok(0))
            });
            worker.request_with_operation(
                BrowserRequest {
                    generation: self.generation,
                    path: PathBuf::new(),
                    cancel: Cancellation::default(),
                },
                move |_, token| export::encoded_size(&pixels, &options, token),
            );
        }
        if let Some(worker) = &draft.size_probe {
            if let Some(response) = worker.take_result()
                && response.generation == self.generation
            {
                draft.size = Some(
                    response
                        .result
                        .map(info_ui::byte_label)
                        .unwrap_or_else(|_| "大小暂不可用".into()),
                );
            }
            if worker.is_busy() {
                ctx.request_repaint_after(Duration::from_millis(60));
            }
        }
    }

    fn export_format(&mut self, ui: &mut egui::Ui) {
        let format = formats(ui, self.format, "export");
        if format != self.format {
            self.set_export_format(format);
        }
    }

    fn export_quality(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            let matte = self.current_has_alpha && self.format.is_jpeg();
            if !matches!(self.format, ExportFormat::Target(_)) {
                jpeg_quality(ui, &mut self.quality, if matte { 90. } else { 0. });
            }
            if matte {
                dialog_ui::right(ui, |ui| {
                    color_button(ui, &mut self.matte).on_hover_text("为透明区域选择填充色");
                    ui.label("底色");
                });
            }
        });
    }

    fn export_field(&mut self, ui: &mut egui::Ui, name: bool, compact: bool) {
        let label = if name { "文件名" } else { "保存到" };
        if !compact {
            dialog_ui::field_label(ui, label);
        }
        ui.horizontal(|ui| {
            if compact {
                ui.label(label);
            }
            let width = (ui.available_width() - 36. - ui.spacing().item_spacing.x).max(44.);
            if name {
                accessible_path_input(ui, &mut self.export_draft.stem, "export-name-input", width)
                    .on_hover_text(&self.export_draft.stem);
                ui.weak(format!(".{}", self.format.extension()));
            } else {
                let field = accessible_path_input(
                    ui,
                    &mut self.export_draft.folder,
                    "export-path-input",
                    width,
                );
                field.on_hover_text(&self.export_draft.folder);
                if ui
                    .add(CompactAction::new(Icon::Open, "选择保存目录"))
                    .clicked()
                {
                    let picker = rfd::FileDialog::new()
                        .set_title("选择保存目录")
                        .set_directory(&self.export_draft.folder);
                    if let Some(path) = picker.pick_folder() {
                        self.export_draft.folder = path.to_string_lossy().into_owned();
                    }
                }
            }
        });
    }

    fn export_form(&mut self, ui: &mut egui::Ui, compact: bool) {
        if compact {
            ui.horizontal(|ui| {
                let sample = if ui.available_width() < 340. {
                    58.
                } else {
                    78.
                };
                self.sample_image(ui, Vec2::new(sample, 36.));
                ui.vertical(|ui| self.export_format(ui));
            });
        } else {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 5.;
                dialog_ui::field_label(ui, "图片格式");
                self.export_format(ui);
            });
        }
        let limited = limit_ui(ui, self.format);
        if limited != self.format {
            self.set_export_format(limited);
        }
        if self.format.is_jpeg() || self.format == ExportFormat::Avif {
            self.export_quality(ui);
        }
        for name in [true, false] {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 5.;
                self.export_field(ui, name, compact);
            });
        }
        let ext = self.format.extension();
        self.export_draft
            .check_destination(ui.ctx(), self.generation, ext, &mut self.export_name);
        if let Some(error) = &self.export_draft.path_error {
            ui.colored_label(app_theme::palette(ui.ctx()).error, error);
        }
    }

    fn sample_image(&self, ui: &mut egui::Ui, size: Vec2) {
        let colors = app_theme::palette(ui.ctx());
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 5., colors.canvas);
        if let Some(texture) = &self.preview_texture
            && self.preview_key == Some(self.preview_key())
        {
            let scale = (rect.size() - Vec2::splat(8.)) / texture.size_vec2();
            let size = texture.size_vec2() * scale.x.min(scale.y);
            let sample = Rect::from_center_size(rect.center(), size);
            if !self.format.is_jpeg() && self.current_has_alpha {
                let rgb = |c: Color32| [c.r(), c.g(), c.b()];
                let checker = self
                    .canvas_colors(ui.ctx())
                    .1
                    .unwrap_or((rgb(colors.panel), rgb(colors.border)));
                viewer_ui::paint_checker(&painter, sample, checker);
            }
            painter.image(
                texture.id(),
                sample,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
                Color32::WHITE,
            );
            response.on_hover_text(if self.format == ExportFormat::Jpeg {
                "缩略图按当前质量实际压缩，文件大小按完整输出尺寸计算"
            } else {
                "原画面缩略预览，实际编码会在导出时完成"
            });
        } else {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                if self.export_draft.preview_error.is_some() {
                    "预览暂不可用"
                } else {
                    "生成预览中…"
                },
                egui::FontId::proportional(12.),
                colors.muted,
            );
            if let Some(error) = &self.export_draft.preview_error {
                response.on_hover_text(error);
            }
        }
        painter.rect_stroke(
            rect,
            5.,
            egui::Stroke::new(1., colors.border),
            egui::StrokeKind::Inside,
        );
    }

    pub(super) fn export_content(
        &mut self,
        ui: &mut egui::Ui,
        layout: dialog_ui::Metrics,
    ) -> (bool, bool) {
        use dialog_ui::{Tone, action};
        let [w, h] = self.dimensions();
        let stacked = ui.available_width() < 574. || layout.short;
        let detail = |app: &Self| {
            format!(
                "{w} × {h} px   ·   {}",
                app.export_draft.size.as_deref().unwrap_or("计算中…")
            )
        };
        layout.body(ui, "export-dialog-options", |ui| {
            if let Some([ow, oh]) = self.loaded.as_ref().and_then(|image| image.preview_source) {
                ui.colored_label(
                    app_theme::palette(ui.ctx()).warning,
                    format!("原图 {ow} × {oh}，仅导出缩小预览及其编辑结果。"),
                );
            } else if let Some(page) = self.pdf_page() {
                ui.label(format!("仅导出第 {} 页，共 {} 页。", page.page, page.pages));
            } else if self
                .loaded
                .as_ref()
                .is_some_and(|image| image.raw.is_some())
            {
                ui.label("仅导出内嵌预览及其编辑结果。");
            }
            if stacked {
                self.export_form(ui, true);
                if !layout.short {
                    dialog_ui::note(
                        ui,
                        "仅新建副本，不覆盖同名文件。转为 sRGB，移除 EXIF、定位和原文件签名。",
                    );
                }
            } else {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 24.;
                    let sample_width = (ui.available_width() * 0.38).floor();
                    ui.allocate_ui_with_layout(
                        Vec2::new(sample_width, 0.),
                        egui::Layout::top_down(egui::Align::Center),
                        |ui| {
                            let height = if self.format == ExportFormat::Jpeg {
                                220.
                            } else {
                                174.
                            };
                            self.sample_image(ui, Vec2::new(sample_width, height));
                            dialog_ui::note(ui, detail(self));
                        },
                    );
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(8., 12.);
                        self.export_form(ui, false);
                    });
                });
            }
        });
        self.update_size_hint(ui.ctx());
        layout.footer(ui);
        let mut save = false;
        let mut cancel = false;
        ui.horizontal(|ui| {
            if stacked {
                let space = if layout.compact { 160. } else { 208. };
                let width = (ui.available_width() - space).max(40.);
                let label = detail(self);
                if width >= 178. {
                    ui.add_sized(
                        [width, ui.spacing().interact_size.y],
                        egui::Label::new(egui::RichText::new(&label).weak().size(13.)).truncate(),
                    )
                    .on_hover_text(label);
                } else {
                    ui.allocate_ui_with_layout(
                        Vec2::new(width, 0.),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.spacing_mut().item_spacing.y = 0.;
                            dialog_ui::note(ui, format!("{w} × {h}"));
                            dialog_ui::note(
                                ui,
                                self.export_draft.size.as_deref().unwrap_or("计算中…"),
                            );
                        },
                    );
                }
            } else {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.;
                    dialog_ui::note(ui, "仅创建新副本，不覆盖同名文件");
                    dialog_ui::note(ui, "转为 sRGB，移除 EXIF、位置与原文件签名");
                });
            }
            dialog_ui::right(ui, |ui| {
                let export = action(
                    ui,
                    Tone::Primary,
                    "导出副本",
                    self.work.is_none() && self.export_draft.path_error.is_none(),
                );
                #[cfg(windows)]
                probe_ui::record(
                    ui.ctx(),
                    "export_save".into(),
                    "导出副本",
                    &export,
                    false,
                    true,
                );
                save = export
                    .on_hover_text(
                        "保存为新文件，不覆盖同名文件。转为 sRGB，移除 EXIF、位置和原文件签名。",
                    )
                    .clicked();
                cancel = action(ui, Tone::Secondary, "取消", true).clicked();
            });
        });
        (save, cancel)
    }
}

impl ImageApp {
    pub(super) fn update_preview(&mut self, _ctx: &egui::Context) {
        if !self.export_dialog {
            if let Some(task) = &self.preview_task {
                task.cancel.cancel();
            }
            return;
        }
        let key = self.preview_key();
        if self.preview_key == Some(key) {
            return;
        }
        self.preview_texture = None;
        self.preview_reservation = None;
        self.export_draft.preview_error = None;
        if let Some(task) = &self.preview_task {
            if task.key != key {
                task.cancel.cancel();
            }
            return;
        }
        let Some(pixels) = self.pixels.clone() else {
            return;
        };
        let cancel = Cancellation::default();
        let token = cancel.clone();
        let options = self.export_options();
        let (tx, receiver) = mpsc::sync_channel(1);
        let thread = std::thread::spawn(move || {
            let result = protected(
                || export::preview(&pixels, &options, &token),
                "预览后台异常",
            );
            let _ = tx.try_send(result);
        });
        self.preview_task = Some(PreviewTask {
            generation: self.generation,
            key,
            cancel,
            receiver,
            thread: Some(thread),
        });
    }

    pub(super) fn poll_preview(&mut self, ctx: &egui::Context) {
        let Some(task) = &self.preview_task else {
            return;
        };
        let result = match task.receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(ToolError::Invalid("预览后台意外退出".into()))
            }
        };
        let task = self.preview_task.take().unwrap();
        if !self.export_dialog
            || task.generation != self.generation
            || task.key != self.preview_key()
            || task.cancel.check().is_err()
        {
            return;
        }
        self.preview_key = Some(task.key);
        match result.and_then(|pixels| {
            let allocation = light_image_tool::memory::reserve(pixels.as_raw().len() as u64 * 2)?;
            Ok((pixels, allocation))
        }) {
            Ok((pixels, allocation)) => {
                self.preview_reservation = Some(allocation);
                self.preview_texture = Some(ctx.load_texture(
                    "export-preview",
                    egui::ColorImage::from_rgba_unmultiplied(
                        [pixels.width() as usize, pixels.height() as usize],
                        pixels.as_raw(),
                    ),
                    egui::TextureOptions::LINEAR,
                ));
            }
            Err(error) => self.export_draft.preview_error = Some(error.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn export_name_does_not_move_files_or_duplicate_the_selected_suffix() {
        let mut draft = Draft::default();
        draft.reset("images/山间日落-edited.jpg");
        assert_eq!(
            draft.destination("png").unwrap(),
            PathBuf::from("images/山间日落-edited.png")
        );
        draft.stem = "副本.JPEG".into();
        assert_eq!(
            draft.destination("jpg").unwrap(),
            PathBuf::from("images/副本.jpg")
        );
        for bad in ["", "..", "../x", r"other\name", "CON", "a:ads", "a."] {
            draft.stem = bad.into();
            assert!(draft.destination("png").is_err(), "{bad}");
        }
    }
}
