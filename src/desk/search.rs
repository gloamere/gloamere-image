use super::*;

impl Desk {
    pub(super) fn search(&mut self) {
        self.matches = self
            .book
            .pages
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.snippet(&self.query).map(|s| (i, s)))
            .collect();
    }
    fn batch(&mut self, ui: &Ui, input: index::Input) {
        let progress = self.progress.clone();
        self.start(ui, "准备识别", move |cancel| {
            index::build(
                input,
                move |i, n, p, pages| {
                    *progress.lock().unwrap_or_else(|e| e.into_inner()) =
                        format!("正在识别第 {i} / {n} 份文件    第 {p} / {pages} 页");
                },
                cancel,
            )
            .map(Output::Book)
        });
    }
    pub(super) fn export_text(&mut self, ui: &Ui, ext: &'static str, text: String) {
        if let Some(file) = rfd::FileDialog::new()
            .set_title("另存文字")
            .add_filter("文本文件", &[ext])
            .set_file_name(format!("识别结果.{ext}"))
            .save_file()
        {
            self.start(ui, "正在导出", move |token| {
                token.check()?;
                recognition_ui::export_text(&file, ext, &text)?;
                let kind = if ext == "tsv" {
                    CopyKind::Table
                } else {
                    CopyKind::Other
                };
                Ok(Output::Delivered(
                    kind,
                    format!("已导出到 {}", file.display()),
                ))
            });
        }
    }
    pub(super) fn find_ui(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            if primary(ui, "选择文件", true)
                && let Some(files) = rfd::FileDialog::new()
                    .set_title("选择图片或 PDF")
                    .pick_files()
            {
                self.batch(ui, index::Input::Files(files));
            }
            if minor(ui, "选择文件夹")
                && let Some(dir) = rfd::FileDialog::new()
                    .set_title("识别本层目录的图片与 PDF")
                    .pick_folder()
            {
                self.batch(ui, index::Input::Folder(dir));
            }
            if let Some(file) = self.current.clone()
                && minor(ui, "当前文件全部页")
            {
                self.batch(ui, index::Input::Files(vec![file]));
            }
            if minor(ui, "读取本地索引") {
                self.start(ui, "正在读取索引", |_| {
                    index::restore(&index::location()?).map(Output::Book)
                });
            }
        });
        note(
            ui,
            "默认只保留本次结果。保存索引会在本机记录路径和识别文字，再次保存将替换旧索引。",
        );
        ui.horizontal_wrapped(|ui| {
            let width = (ui.available_width() - 178.).max(120.);
            if ui
                .add(
                    egui::TextEdit::singleline(&mut self.query)
                        .hint_text("按文字、文件名搜索")
                        .char_limit(160)
                        .desired_width(width),
                )
                .changed()
            {
                self.search();
            }
            let n = self.book.issues.len();
            ui.label(format!(
                "{} / {} 页",
                self.matches.len(),
                self.book.pages.len()
            ));
            if n > 0 {
                ui.colored_label(app_theme::palette(ui.ctx()).warning, format!("{n} 条提示"));
            }
        });
        let p = app_theme::palette(ui.ctx());
        let height = (self.height - 199.).max(132.);
        if self.matches.is_empty() && self.book.issues.is_empty() {
            egui::Frame::new()
                .fill(p.panel)
                .corner_radius(9)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_min_height(height);
                    ui.vertical_centered(|ui| {
                        ui.add_space((height / 2. - 34.).max(2.));
                        if self.book.pages.is_empty() {
                            section(ui, "查找一组图片中的文字");
                            note(ui, "每次最多 500 份文件，PDF 按页处理，点击结果回到原图。");
                        } else {
                            section(ui, "没有匹配内容");
                            note(ui, "换一个关键词，或清空搜索框查看全部结果。");
                        }
                    });
                });
        } else {
            ui.spacing_mut().item_spacing.y = 5.;
            egui::ScrollArea::vertical()
                .id_salt(("hits", &self.query))
                .max_height(height)
                .auto_shrink([false, false])
                .show_rows(
                    ui,
                    58.,
                    self.matches.len() + self.book.issues.len(),
                    |ui, range| {
                        for i in range {
                            if let Some((idx, snippet)) = self.matches.get(i) {
                                let hit = &self.book.pages[*idx];
                                let (r, response) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 58.),
                                    egui::Sense::click(),
                                );
                                response.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::WidgetType::Button,
                                        ui.is_enabled(),
                                        hit.title(),
                                    )
                                });
                                let painter = ui.painter_at(r.shrink(1.));
                                let hover = response.hovered() || response.has_focus();
                                painter.rect_filled(
                                    r,
                                    8.,
                                    if hover { p.selected } else { p.panel },
                                );
                                let title = format!(
                                    "{}{}",
                                    hit.title(),
                                    if hit.partial { "    部分识别" } else { "" }
                                );
                                for (y, s, font, color) in [
                                    (
                                        17.,
                                        title.as_str(),
                                        app_theme::emphasis(ui.ctx(), 14.),
                                        p.text,
                                    ),
                                    (
                                        40.,
                                        snippet.as_str(),
                                        egui::FontId::proportional(13.),
                                        p.muted,
                                    ),
                                ] {
                                    painter.text(
                                        Pos2::new(r.left() + 12., r.top() + y),
                                        egui::Align2::LEFT_CENTER,
                                        s,
                                        font,
                                        color,
                                    );
                                }
                                if response
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text(hit.path.display().to_string())
                                    .clicked()
                                {
                                    self.jump = Some(PendingIntent::SearchMatch(
                                        hit.path.clone(),
                                        hit.page,
                                        hit.sha.clone(),
                                        self.query.trim().to_string(),
                                    ));
                                }
                            } else {
                                let text = &self.book.issues[i - self.matches.len()];
                                ui.add_sized(
                                    [ui.available_width(), 58.],
                                    egui::Label::new(RichText::new(text).color(p.error)).truncate(),
                                )
                                .on_hover_text(text);
                            }
                        }
                    },
                );
        }
        ui.spacing_mut().item_spacing.y = 8.;
        ui.horizontal_wrapped(|ui| {
            if self.confirming {
                ui.label("清空内存及已保存的索引？");
                if action(ui, Tone::Danger, "确定清空", true).clicked() {
                    self.confirming = false;
                    self.start(ui, "清空识别索引", |_| {
                        index::erase(&index::location()?)?;
                        Ok(Output::Cleared)
                    });
                }
                if minor(ui, "保留") {
                    self.confirming = false;
                }
                return;
            }
            if !self.book.pages.is_empty() {
                if minor(ui, "导出 TXT") {
                    self.export_text(ui, "txt", self.book.plain());
                }
                if minor(ui, "保存索引") {
                    let book = self.book.clone();
                    self.start(ui, "正在写入本地索引", move |_| {
                        index::save(&index::location()?, &book)?;
                        Ok(Output::Notice("索引已保存，可在下次启动后读取".into()))
                    });
                }
                if minor(ui, "清除本次") {
                    self.book = Arc::default();
                    self.search();
                }
            }
            if minor(ui, "清空全部…") {
                self.confirming = true;
            }
        });
    }
}
