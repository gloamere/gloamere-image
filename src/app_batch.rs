use super::*;
#[path = "app_batch/engine.rs"]
mod engine;

use engine::{Recipe, Row, Stop};
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

pub(super) struct BatchDialog {
    files: Vec<PathBuf>,
    recipe: Recipe,
    destination_chosen: bool,
    rows: Vec<Row>,
    worker: BrowserWorker<(Vec<Row>, bool)>,
    stop: Stop,
    completed: Arc<AtomicUsize>,
    executing: bool,
    finished: bool,
    confirmed: bool,
    reviewing: bool,
    message: String,
}

impl Drop for BatchDialog {
    fn drop(&mut self) {
        self.stop.cancel();
        self.worker.shutdown();
    }
}

impl BatchDialog {
    fn new(ctx: &egui::Context, files: Vec<PathBuf>) -> Self {
        let recipe = Recipe {
            destination: files.first().and_then(|p| p.parent()).map(PathBuf::from),
            ..Default::default()
        };
        Self {
            files,
            recipe,
            destination_chosen: false,
            rows: vec![],
            worker: BrowserWorker::new("batch-images", ctx.clone(), |_, _| Ok((vec![], true))),
            stop: Stop::default(),
            completed: Arc::new(AtomicUsize::new(0)),
            executing: false,
            finished: false,
            confirmed: false,
            reviewing: false,
            message: String::new(),
        }
    }
    fn invalidate(&mut self) {
        self.rows.clear();
        self.confirmed = false;
        self.reviewing = false;
        self.finished = false;
        self.message.clear();
    }
    fn replace_files(&mut self, files: Vec<PathBuf>) {
        self.invalidate();
        if files.len() > browsing::MAX_DIRECTORY_IMAGES
            || files.iter().map(|p| p.as_os_str().len()).sum::<usize>()
                > light_image_tool::pipeline::MAX_SIBLING_PATH_BYTES
        {
            self.message = "文件过多，请分批处理".into();
            return;
        }
        if !self.destination_chosen {
            self.recipe.destination = files.first().and_then(|p| p.parent()).map(PathBuf::from);
        }
        self.files = files;
    }

    fn start(&mut self, run: bool, current: Option<(PathBuf, String)>, db: Option<PathBuf>) {
        if self.worker.is_busy()
            || self.files.is_empty()
            || (run
                && (self.rows.is_empty()
                    || self.finished
                    || (self.recipe.rename && !self.confirmed)))
        {
            return;
        }
        self.executing = run;
        self.completed.store(0, Ordering::Release);
        self.stop = Stop::default();
        let stop = self.stop.clone();
        let progress = self.completed.clone();
        let recipe = self.recipe.clone();
        let files = self.files.clone();
        let rows = std::mem::take(&mut self.rows);
        self.message.clear();
        self.confirmed = false;
        self.reviewing = false;
        self.finished = false;
        self.worker.request_with_operation(
            BrowserRequest {
                generation: 0,
                path: PathBuf::new(),
                cancel: Cancellation::default(),
            },
            move |_, _| {
                let report = |n| progress.store(n, Ordering::Release);
                if run {
                    let rows = engine::run(rows, &recipe, &stop, report);
                    let synced =
                        !recipe.rename || engine::follow_renames(db.as_deref(), &rows).is_ok();
                    Ok((rows, synced))
                } else {
                    engine::check(&files, &recipe, current.as_ref(), &stop, report)
                        .map(|rows| (rows, true))
                }
            },
        );
    }

    fn options_ui(&mut self, ui: &mut egui::Ui, can_rename: bool) {
        let before = self.recipe.clone();
        let r = &mut self.recipe;
        let [convert, rename] = dialog_ui::choices_enabled(
            ui,
            ui.available_width(),
            ["转换与压缩", "重命名原文件"],
            &mut r.rename,
            can_rename,
        );
        record_button(&convert, "batch_convert", "转换与压缩");
        record_button(&rename, "batch_rename", "重命名原文件");
        rename.on_disabled_hover_text("请先保存或放弃当前图片的编辑");
        let compact = ui.available_width() < 345.;
        if !r.rename {
            ui.add_space(2.);
            if r.stamp.is_some() {
                ui.horizontal_wrapped(|ui| {
                    ui.label("已应用工具箱水印");
                    if ui.small_button("移除").clicked() {
                        r.stamp = None;
                    }
                });
            }
            r.format = export_ui::formats(ui, r.format, "batch");
            r.format = export_ui::limit_ui(ui, r.format);
            if r.format.is_jpeg() || r.format == ExportFormat::Avif {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 7.;
                    if !matches!(r.format, ExportFormat::Target(_)) {
                        export_ui::jpeg_quality(
                            ui,
                            &mut r.quality,
                            if r.format.is_jpeg() { 90. } else { 0. },
                        );
                    }
                    if r.format.is_jpeg() {
                        dialog_ui::right(ui, |ui| {
                            export_ui::color_button(ui, &mut r.matte)
                                .on_hover_text("JPEG 的透明区域将填充为此颜色");
                            ui.label("底色");
                        });
                    }
                });
            }
            ui.horizontal(|ui| {
                let resize = ui.checkbox(&mut r.resize, "等比缩小");
                record_button(&resize, "batch_resize", "等比缩小");
                dialog_ui::right(ui, |ui| {
                    ui.add_enabled(
                        r.resize,
                        egui::DragValue::new(&mut r.edge)
                            .range(1..=32768)
                            .suffix(" px"),
                    );
                    dialog_ui::note(ui, "最长边");
                });
            });
            ui.checkbox(&mut r.allow_preview, "允许使用超大图的缩小预览")
                .on_hover_text("默认跳过需要缩小预览的图片。启用后按预览尺寸生成副本。");
            ui.horizontal(|ui| {
                dialog_ui::field_label(ui, "文件命名");
                dialog_ui::choices(
                    ui,
                    ui.available_width(),
                    ["原名-副本", "前缀 + 编号"],
                    &mut r.numbered,
                );
            });
        }
        if r.rename || r.numbered {
            ui.horizontal(|ui| {
                dialog_ui::field_label(ui, "文件前缀");
                let prefix = ui.add(
                    dialog_ui::text_field(ui, &mut r.prefix, ui.available_width()).char_limit(128),
                );
                record_button(&prefix, "batch_prefix", "文件前缀");
            });
            ui.horizontal(|ui| {
                dialog_ui::field_label(ui, "起始编号");
                ui.add(egui::DragValue::new(&mut r.start).range(0..=99_999_999));
                dialog_ui::right(ui, |ui| {
                    ui.add(egui::DragValue::new(&mut r.digits).range(1..=8));
                    dialog_ui::field_label(ui, "位数");
                });
            });
        }
        if r.rename {
            let p = app_theme::palette(ui.ctx());
            ui.add_space(4.);
            ui.colored_label(p.warning, "将直接修改磁盘上的文件名");
            dialog_ui::note(
                ui,
                "保留目录、扩展名和文件内容。已改名的文件无法通过取消任务恢复。",
            );
        } else {
            ui.horizontal(|ui| {
                dialog_ui::field_label(ui, "输出目录");
                let path = r
                    .destination
                    .as_ref()
                    .map_or_else(|| "未选择".to_owned(), |p| p.display().to_string());
                let width = (ui.available_width() - if compact { 74. } else { 92. }).max(34.);
                ui.allocate_ui_with_layout(
                    Vec2::new(width, ui.spacing().interact_size.y),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_width(width);
                        let short_path = dialog_ui::short_path(ui, &path, width);
                        ui.add(egui::Label::new(short_path).truncate())
                            .on_hover_text(&path);
                    },
                );
                if dialog_ui::right(ui, |ui| ui.button("更改…").clicked())
                    && let Some(dir) = rfd::FileDialog::new().pick_folder()
                {
                    r.destination = Some(dir);
                    self.destination_chosen = true;
                }
            });
            dialog_ui::note(
                ui,
                "读取磁盘原件，跳过动画、RAW、PDF 及多页图片。同名文件不会被覆盖。",
            );
        }
        if *r != before {
            self.invalidate();
        }
    }

    fn file_row(&self, ui: &mut egui::Ui, index: usize, busy: bool) -> bool {
        let p = app_theme::palette(ui.ctx());
        let row = self.rows.get(index);
        let source = row.map_or(&self.files[index], |r| &r.source);
        let title = source.file_name().unwrap_or_default().to_string_lossy();
        let ext = source.extension().unwrap_or_default().to_string_lossy();
        let kind = ext.chars().take(4).collect::<String>().to_ascii_uppercase();
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 58.), egui::Sense::hover());
        let icon =
            Rect::from_center_size(rect.left_center() + Vec2::new(23., 0.), Vec2::new(38., 32.));
        let painter = ui.painter_at(rect);
        if index > 0 {
            painter.hline(
                rect.x_range(),
                rect.top(),
                egui::Stroke::new(1., p.separator),
            );
        }
        painter.rect_filled(icon, 6., p.selected);
        painter.text(
            icon.center(),
            egui::Align2::CENTER_CENTER,
            if kind.is_empty() { "FILE" } else { &kind },
            app_theme::emphasis(ui.ctx(), 11.5),
            p.accent,
        );
        let removable = !busy && !self.finished;
        let right = rect.right() - if removable { 36. } else { 4. };
        let left = icon.right() + 10.;
        let bottom = rect.center().y + 1.;
        let mut lines = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_max(
                    Pos2::new(left, rect.top() + 8.),
                    Pos2::new(right, rect.bottom()),
                ))
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        lines.spacing_mut().item_spacing.y = 3.;
        lines
            .add(egui::Label::new(egui::RichText::new(&*title).color(p.text)).truncate())
            .on_hover_text(source.display().to_string());
        // Only format names for visible rows. File checks stay on the worker.
        let proposed = (row.is_none() && !busy).then(|| self.recipe.target(source, index));
        let target = row
            .and_then(|r| r.target.as_ref())
            .or_else(|| proposed.as_ref()?.as_ref().ok());
        let status = if let Some(row) = row {
            if row.done {
                "已完成"
            } else if row.error.is_some() {
                "已跳过"
            } else if self.finished {
                "未执行"
            } else if row.preview {
                "缩小预览"
            } else {
                "待处理"
            }
        } else if busy {
            "处理中"
        } else {
            "未检查"
        };
        let invalid = proposed
            .as_ref()
            .and_then(|result| result.as_ref().err())
            .map(ToString::to_string);
        let error = row.and_then(|r| r.error.as_deref()).or(invalid.as_deref());
        let color = if error.is_some() {
            p.error
        } else if row.is_some_and(|r| r.done) {
            p.accent
        } else {
            p.muted
        };
        let detail = if let Some(e) = error {
            format!("{status} · {e}")
        } else if let Some(path) = target {
            format!(
                "{status}  →  {}",
                path.file_name().unwrap_or_default().to_string_lossy()
            )
        } else {
            status.to_string()
        };
        let full = error
            .map(str::to_owned)
            .or_else(|| target.map(|p| p.display().to_string()));
        let label = lines
            .add(egui::Label::new(egui::RichText::new(detail).size(13.).color(color)).truncate());
        if let Some(full) = full {
            label.on_hover_text(full);
        }
        if removable {
            let button =
                Rect::from_center_size(Pos2::new(rect.right() - 16., bottom), Vec2::splat(30.));
            return ui
                .put(
                    button,
                    CompactAction::new(Icon::Close, "从列表移除").help("从列表移除，不删除文件"),
                )
                .clicked();
        }
        false
    }

    fn list(&mut self, ui: &mut egui::Ui, height: f32, busy: bool) {
        let p = app_theme::palette(ui.ctx());
        let mut remove = None;
        let frame = egui::Frame::new()
            .stroke(egui::Stroke::new(1., p.border))
            .corner_radius(9)
            .inner_margin(egui::Margin::symmetric(7, 3));
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            let inner = (height - 8.).max(50.);
            ui.set_min_height(inner);
            if self.files.is_empty() {
                ui.centered_and_justified(|ui| {
                    dialog_ui::note(ui, "选择文件，或使用当前图片列表");
                });
                return;
            }
            ui.spacing_mut().item_spacing.y = 0.;
            egui::ScrollArea::vertical()
                .id_salt("batch-rows")
                .max_height(inner)
                .auto_shrink([false, false])
                .show_rows(ui, 58., self.files.len(), |ui, range| {
                    for index in range {
                        if ui.push_id(index, |ui| self.file_row(ui, index, busy)).inner {
                            remove = Some(index);
                        }
                    }
                });
        });
        if let Some(index) = remove {
            self.files.remove(index);
            self.invalidate();
            self.reviewing = !self.files.is_empty();
        }
    }

    fn report(&self) -> String {
        self.rows
            .iter()
            .map(|r| {
                format!(
                    "{} → {}  {}",
                    r.source.display(),
                    r.target
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                    r.error
                        .as_deref()
                        .unwrap_or(if r.done { "完成" } else { "未执行" })
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn record_button(button: &egui::Response, id: &str, label: &str) {
    #[cfg(windows)]
    probe_ui::record(&button.ctx, id.to_owned(), label, button, false, true);
    #[cfg(not(windows))]
    let _ = (button, id, label);
}

impl ImageApp {
    pub(super) fn document_blocked(&self) -> bool {
        self.commands.search.is_some()
            || self.rename.blocks_document()
            || self.batch.is_some()
            || self.desk.is_some()
            || self.library.open()
            || self.tabs.previewing()
            || self.strip.is_some()
    }
    pub(super) fn stamped_batch(
        &mut self,
        ctx: &egui::Context,
        stamp: light_image_tool::studio::watermark::Stamp,
    ) {
        self.begin_batch(ctx);
        if let Some(batch) = &mut self.batch {
            batch.recipe.stamp = Some(stamp);
        }
    }
    pub(super) fn begin_batch(&mut self, ctx: &egui::Context) {
        if self.document_blocked()
            || self.work.is_some()
            || self.loading
            || self.pending_intent.is_some()
        {
            return;
        }
        self.loader.cancel_prefetch();
        self.browse.running = false;
        self.batch = Some(BatchDialog::new(
            ctx,
            self.current_file_path().into_iter().collect(),
        ));
        self.more_open = false;
        egui::Popup::close_all(ctx);
    }
    fn finish_batch(&mut self, dialog: &mut BatchDialog, ctx: &egui::Context) {
        let Some(response) = dialog.worker.take_result() else {
            return;
        };
        match response.result {
            Ok((rows, synced)) => {
                let done = rows.iter().filter(|r| r.done).count();
                let skipped = rows.iter().filter(|r| r.error.is_some()).count();
                dialog.finished = dialog.executing;
                dialog.message = if dialog.executing {
                    if done > 0 {
                        if dialog.recipe.rename {
                            // Keep the old names in the report, but follow committed paths
                            // for the next operation in this same dialog.
                            for (file, row) in dialog.files.iter_mut().zip(&rows) {
                                if row.done
                                    && let Some(target) = row.target.as_ref()
                                {
                                    self.tabs.retarget(&row.source, target);
                                    file.clone_from(target);
                                }
                            }
                        }
                        if dialog.recipe.rename
                            && let Some(current) = self.current_file_path()
                            && let Some(target) = rows
                                .iter()
                                .find(|r| r.done && r.source == current)
                                .and_then(|r| r.target.as_ref())
                        {
                            self.apply_renamed_path(&current, target, ctx);
                        } else {
                            self.refresh_browser();
                        }
                    }
                    let mut summary = format!(
                        "已完成 {done} 项 · 跳过或失败 {skipped} 项 · 未执行 {} 项",
                        rows.len() - done - skipped
                    );
                    if !synced {
                        summary.push_str("。图片库未能同步标记和书签，请核对");
                    }
                    summary
                } else {
                    format!("待处理 {} 项 · 跳过 {skipped} 项", rows.len() - skipped)
                };
                dialog.reviewing = !rows.is_empty();
                dialog.rows = rows;
            }
            Err(e) => dialog.message = e.to_string(),
        }
        dialog.executing = false;
    }
    fn batch_sources(&self, ui: &mut egui::Ui, dialog: &mut BatchDialog, compact: bool) {
        ui.horizontal(|ui| {
            ui.spacing_mut().button_padding.x = 7.;
            let n = dialog.files.len();
            if !compact {
                ui.label(
                    egui::RichText::new(format!("文件列表  {n}"))
                        .font(app_theme::emphasis(ui.ctx(), 15.)),
                );
            }
            dialog_ui::right(ui, |ui| {
                if compact {
                    let toggle = ui.button(if dialog.reviewing {
                        "处理参数".to_owned()
                    } else {
                        format!("列表 {n}")
                    });
                    record_button(&toggle, "batch_toggle", "切换文件列表与参数");
                    if toggle.clicked() {
                        dialog.reviewing = !dialog.reviewing;
                    }
                }
                let count = self.ai_visible_count();
                let name = if compact {
                    "使用当前列表".to_owned()
                } else {
                    format!("使用当前列表 ({count})")
                };
                let use_list = ui.add_enabled(
                    !self.directory_scanning && count > 0,
                    egui::Button::new(name),
                );
                record_button(&use_list, "batch_list", "使用当前列表");
                if use_list
                    .on_hover_text(format!("使用当前筛选出的 {count} 个文件"))
                    .clicked()
                {
                    dialog.replace_files(
                        self.ai_visible_indices()
                            .into_iter()
                            .filter_map(|i| self.siblings.get(i).cloned())
                            .collect(),
                    );
                }
                if ui.button("选择文件…").clicked()
                    && let Some(paths) = rfd::FileDialog::new()
                        .add_filter("图片与文档", browsing::EXTENSIONS)
                        .pick_files()
                {
                    dialog.replace_files(paths);
                }
            });
        });
    }

    fn batch_body(&self, ui: &mut egui::Ui, dialog: &mut BatchDialog, busy: bool, height: f32) {
        let wide = ui.available_width() >= 744. && height >= 282.;
        let can_rename = !self.unsaved() && !self.edited;
        if wide {
            ui.horizontal_top(|ui| {
                let width = (ui.available_width() * 0.47).floor();
                ui.allocate_ui_with_layout(
                    Vec2::new(width, height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.add_enabled_ui(!busy, |ui| self.batch_sources(ui, dialog, false));
                        let list_height =
                            height - ui.spacing().interact_size.y - ui.spacing().item_spacing.y;
                        dialog.list(ui, list_height, busy);
                    },
                );
                ui.add_space(12.);
                ui.vertical(|ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("batch-fields")
                        .max_height(height)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.add_enabled_ui(!busy, |ui| dialog.options_ui(ui, can_rename));
                        });
                });
            });
        } else {
            ui.add_enabled_ui(!busy, |ui| self.batch_sources(ui, dialog, true));
            let remaining =
                (height - ui.spacing().interact_size.y - ui.spacing().item_spacing.y).max(54.);
            if dialog.reviewing {
                dialog.list(ui, remaining, busy);
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("batch-fields-small")
                    .max_height(remaining)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_enabled_ui(!busy, |ui| dialog.options_ui(ui, can_rename));
                    });
            }
        }
    }

    pub(super) fn batch_dialog(&mut self, ctx: &egui::Context) {
        use dialog_ui::{Dialog, Tone};
        let Some(mut dialog) = self.batch.take() else {
            return;
        };
        self.finish_batch(&mut dialog, ctx);
        let busy = dialog.worker.is_busy();
        let mut close = false;
        let mut action = None;
        let response = Dialog::new("batch-images", Icon::List, "批量处理", 920.)
            .busy(busy)
            .show(ctx, |ui, layout| {
                let narrow = ui.available_width() < 744.;
                let checked_before =
                    !dialog.finished && dialog.rows.iter().any(|r| r.error.is_none());
                let confirm = checked_before && dialog.recipe.rename;
                let extra = if narrow && (!dialog.message.is_empty() || busy) || confirm {
                    if layout.short { 32. } else { 48. }
                } else {
                    0.
                };
                let preferred = if dialog.files.len() > 5 || dialog.recipe.numbered {
                    416.
                } else if dialog.recipe.rename {
                    288.
                } else {
                    358.
                };
                let height = (layout.body_limit - extra).clamp(78., preferred);
                self.batch_body(ui, &mut dialog, busy, height);
                let checked = !dialog.finished && dialog.rows.iter().any(|r| r.error.is_none());
                let needs_confirm = checked && dialog.recipe.rename;
                if needs_confirm {
                    let n = dialog.rows.iter().filter(|r| r.error.is_none()).count();
                    let confirm = ui
                        .checkbox(
                            &mut dialog.confirmed,
                            format!("已核对列表，确认修改 {n} 个文件名"),
                        )
                        .on_hover_text(&dialog.message);
                    record_button(&confirm, "batch_confirm", "确认改名");
                }
                layout.footer(ui);
                if busy {
                    ctx.request_repaint_after(Duration::from_millis(60));
                    let n = dialog.completed.load(Ordering::Acquire);
                    let total = dialog.files.len().max(1);
                    let step = if dialog.stop.cancelled() {
                        "正在取消"
                    } else if dialog.executing {
                        "正在处理"
                    } else {
                        "正在检查"
                    };
                    ui.horizontal(|ui| {
                        let w = (ui.available_width() - 135.).max(80.);
                        ui.add(
                            egui::ProgressBar::new(n as f32 / total as f32)
                                .desired_width(w)
                                .text(format!("{step}  {n} / {total}")),
                        );
                        dialog_ui::right(ui, |ui| {
                            if dialog_ui::action(
                                ui,
                                Tone::Secondary,
                                "取消后续任务",
                                !dialog.stop.cancelled(),
                            )
                            .clicked()
                            {
                                dialog.stop.cancel();
                            }
                        });
                    });
                    return;
                }
                let message = if dialog.message.is_empty() {
                    if dialog.files.is_empty() {
                        "请选择要处理的文件"
                    } else {
                        "先检查目标文件名和冲突，再执行操作"
                    }
                } else {
                    &dialog.message
                };
                if narrow && !dialog.message.is_empty() && !needs_confirm {
                    ui.add(egui::Label::new(egui::RichText::new(message).size(13.)).truncate())
                        .on_hover_text(message);
                }
                ui.horizontal(|ui| {
                    if !narrow {
                        dialog_ui::note(ui, message);
                    }
                    dialog_ui::right(ui, |ui| {
                        if dialog.finished {
                            if dialog_ui::action(ui, Tone::Primary, "复制结果", true).clicked()
                            {
                                ctx.copy_text(dialog.report());
                            }
                        } else {
                            let can_run = checked
                                && (!dialog.recipe.rename
                                    || (dialog.confirmed && !self.edited && !self.unsaved()));
                            let tone = if !checked {
                                Tone::Secondary
                            } else if dialog.recipe.rename {
                                Tone::Danger
                            } else {
                                Tone::Primary
                            };
                            let run = dialog_ui::action(
                                ui,
                                tone,
                                if dialog.recipe.rename {
                                    "执行重命名"
                                } else {
                                    "开始导出"
                                },
                                can_run,
                            );
                            record_button(&run, "batch_start", "执行批处理");
                            if run.clicked() {
                                action = Some(true);
                            }
                        }
                        let preview = dialog_ui::action(
                            ui,
                            if checked || dialog.finished {
                                Tone::Secondary
                            } else {
                                Tone::Primary
                            },
                            if checked || dialog.finished {
                                "重新检查"
                            } else {
                                "检查并预览"
                            },
                            !dialog.files.is_empty(),
                        );
                        record_button(&preview, "batch_check", "检查并预览");
                        if preview.clicked() {
                            action = Some(false);
                        }
                        let dismiss = dialog_ui::action(ui, Tone::Secondary, "关闭", true);
                        record_button(&dismiss, "batch_close", "关闭");
                        close = dismiss.clicked();
                    });
                });
            });
        if let Some(run) = action {
            self.loader.clear_cache();
            self.thumbnail_worker.cancel();
            self.thumbnail_busy = None;
            dialog.start(
                run,
                self.loaded
                    .as_ref()
                    .map(|im| (im.path.clone(), im.source_sha256.clone())),
                self.library_db(),
            );
            ctx.request_repaint();
        } else if !busy && (close || response.dismissed || response.cancel_requested) {
            return;
        }
        self.batch = Some(dialog);
    }
}
