use super::*;
use light_image_tool::recognition::Layout;

impl Desk {
    pub(super) fn receive(&mut self, doc: Document, corrected: Option<String>) {
        self.corrected = corrected.unwrap_or_else(|| doc.flow(Layout::Lines).text);
        self.source_text = self.corrected.clone();
        self.to_chinese = self
            .source_text
            .chars()
            .all(|ch| !('\u{3400}'..='\u{9fff}').contains(&ch));
        self.translation.clear();
        self.table = office::table(&doc);
        self.table_selection = vec![true; self.table.len()];
        self.draft.table.clear();
        self.fields = office::extract(&doc);
        self.message = if doc.truncated {
            "识别内容超过上限，请分区识别".into()
        } else {
            format!("已识别 {} 个文字区域", doc.lines.len())
        };
        self.doc = Some(doc);
    }
    pub(super) fn selected_tsv(&self) -> String {
        office::tsv(
            self.table
                .iter()
                .zip(&self.table_selection)
                .filter_map(|(cells, &enabled)| enabled.then_some(cells)),
        )
    }
    pub(super) fn mark_exported_rows(&mut self) {
        self.draft
            .table
            .retain(|row| self.table_selection.get(*row) != Some(&true));
    }
    pub(super) fn only_complete_rows(&mut self) {
        for (cells, enabled) in self.table.iter().zip(&mut self.table_selection) {
            *enabled = !cells.is_empty() && cells.iter().all(|c| !c.trim().is_empty());
        }
    }
    pub(super) fn read(&mut self, ui: &mut Ui) {
        if let Some(source) = self.source.clone() {
            self.start(ui, "正在识别当前图片", move |t| {
                let region = Zone::new(0, 0, source.width(), source.height());
                recognition::recognize(Source::Image(source), region, Mode::Text, t)
                    .map(Output::Document)
            });
        }
    }
    pub(super) fn office_ui(&mut self, ui: &mut Ui) {
        let privacy = self.page == Page::Privacy;
        if self.doc.as_ref().is_none_or(|d| d.lines.is_empty()) {
            section(
                ui,
                if privacy {
                    "提取信息与遮盖"
                } else {
                    "从图片提取文字和表格"
                },
            );
            note(
                ui,
                if self.source.is_none() {
                    "打开图片后可在此识别，也可以直接进入批量识别并选择文件。"
                } else if self.doc.is_some() {
                    "未检出文字。试试框选文字区域或先提高对比度。"
                } else if privacy {
                    "查找证件号、手机号、邮箱等内容，逐项确认后生成实色遮盖副本。"
                } else {
                    "自动排列单元格，允许校正后整表复制。也可以在看图时框选文字，再进入工具箱。"
                },
            );
            if let Some(img) = &self.source {
                picture(
                    ui,
                    &mut self.screen,
                    &self.tiles,
                    img,
                    (self.height - 155.).max(110.),
                    false,
                );
            }
            ui.horizontal_wrapped(|ui| {
                if primary(ui, "识别当前图片", self.source.is_some()) {
                    self.read(ui);
                }
                if minor(ui, "批量识别") {
                    self.switch(Page::Find);
                }
            });
            return;
        }
        if privacy {
            self.privacy_ui(ui);
            return;
        }
        ui.horizontal_wrapped(|ui| {
            for (i, label) in ["表格", "校正文字", "双栏排版", "段落", "提纲"]
                .iter()
                .enumerate()
            {
                if ui.selectable_label(self.layout == i, *label).clicked() {
                    self.layout = i;
                }
            }
        });
        let doc = self.doc.as_ref().unwrap();
        let mut formatted = match self.layout {
            2 => office::columns(doc),
            3 => doc.flow(Layout::Paragraphs).text,
            4 => office::outline(doc),
            _ => String::new(),
        };
        let height = (self.height - 146.).max(110.);
        if self.layout == 0 {
            let cols = self.table.first().map_or(0, Vec::len);
            ui.horizontal_wrapped(|ui| {
                let n = self.table_selection.iter().filter(|v| **v).count();
                let mut all = n == self.table.len();
                let mixed = n > 0 && !all;
                if ui
                    .add(egui::Checkbox::new(&mut all, "全选").indeterminate(mixed))
                    .changed()
                {
                    self.table_selection.fill(all);
                }
                if ui
                    .small_button("只选完整行")
                    .on_hover_text("排除含空白单元格的行，不会删除内容")
                    .clicked()
                {
                    self.only_complete_rows();
                }
                note(
                    ui,
                    format!("已选 {n} / {} 行 · {cols} 列", self.table.len()),
                );
                if ui.available_width() > 195. {
                    note(ui, "可直接修改，复制时只含勾选行");
                }
            });
            egui::ScrollArea::both()
                .id_salt("table")
                .max_height(height)
                .auto_shrink([false, false])
                .show_rows(ui, 32., self.table.len(), |ui, range| {
                    ui.spacing_mut().item_spacing = Vec2::splat(4.);
                    let w = ((ui.available_width() - 76.) / (cols as f32).max(1.) - 4.)
                        .clamp(96., 360.);
                    for n in range {
                        ui.push_id(n, |ui| {
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut self.table_selection[n], "")
                                    .on_hover_text(format!("复制或导出第 {} 行", n + 1));
                                ui.add_sized(
                                    [34., 32.],
                                    egui::Label::new(
                                        RichText::new(format!("{}", n + 1))
                                            .color(app_theme::palette(ui.ctx()).muted),
                                    ),
                                );
                                if !self.table_selection[n] {
                                    ui.disable();
                                }
                                for (c, cell) in self.table[n].iter_mut().enumerate() {
                                    if ui
                                        .add_sized(
                                            [w, 32.],
                                            egui::TextEdit::singleline(cell)
                                                .margin(egui::Margin::symmetric(9, 6))
                                                .id_salt((n, c))
                                                .char_limit(2000)
                                                .clip_text(true),
                                        )
                                        .changed()
                                    {
                                        self.draft.table.insert(n);
                                    }
                                }
                            })
                        });
                    }
                });
        } else {
            let editable = self.layout == 1;
            note(
                ui,
                if editable {
                    "在此校正文字，表格和坐标仍使用原始识别结果。"
                } else {
                    "按原始文字位置推断版式，请在复制前核对顺序。"
                },
            );
            let text = if editable {
                &mut self.corrected
            } else {
                &mut formatted
            };
            egui::ScrollArea::vertical()
                .max_height(height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.draft.text |= ui
                        .add_sized(
                            [ui.available_width(), height],
                            egui::TextEdit::multiline(text)
                                .interactive(editable)
                                .char_limit(120000),
                        )
                        .changed()
                        && editable;
                });
        }
        ui.horizontal_wrapped(|ui| {
            if self.layout != 0 && primary(ui, "复制文字", true) {
                self.copy(
                    ui,
                    if self.layout == 1 {
                        self.corrected.clone()
                    } else {
                        formatted
                    },
                );
            }
            if self.layout == 0
                && ui.ctx().viewport_rect().width() < 345.
                && ui
                    .add_enabled_ui(self.table_selection.contains(&true), |ui| {
                        minor(ui, "导出 TSV")
                    })
                    .inner
            {
                self.export_text(ui, "tsv", self.selected_tsv());
            }
            if minor(ui, "提取信息") {
                self.switch(Page::Privacy);
            }
            if minor(ui, "翻译文字") {
                self.source_text = self.corrected.clone();
                self.translation.clear();
                self.switch(Page::Translate);
            }
        });
    }
    fn privacy_ui(&mut self, ui: &mut Ui) {
        section(ui, "核对需要遮盖的内容");
        note(
            ui,
            "自动检测可能遗漏。对照原图检查遮盖范围，其他内容可用「图层标注」补盖。",
        );
        let Some(source) = self.source.clone() else {
            return;
        };
        let h = (self.height - 144.).max(148.);
        let mut hover = None;
        let mut map = None;
        let mut copy = None;
        let mut fields = |ui: &mut Ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.small_button("全选").clicked() {
                    self.fields.iter_mut().for_each(|f| f.mask = true);
                }
                if ui.small_button("清空").clicked() {
                    self.fields.iter_mut().for_each(|f| f.mask = false);
                }
            });
            if self.fields.is_empty() {
                note(ui, "未检出预设类型，请手动核对。");
            }
            egui::ScrollArea::vertical()
                .max_height(h - 52.)
                .show(ui, |ui| {
                    for (i, item) in self.fields.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            if ui.checkbox(&mut item.mask, item.kind).hovered() {
                                hover = Some(i);
                            }
                            let res = ui.add_sized(
                                [ui.available_width(), 30.],
                                egui::Button::new(&item.text).truncate().frame(false),
                            );
                            if res.hovered() {
                                hover = Some(i);
                            }
                            if res
                                .on_hover_text(format!("点击复制 · {}", item.text))
                                .clicked()
                            {
                                copy = Some(item.text.clone());
                            }
                        });
                    }
                });
        };
        if ui.available_width() >= 580. {
            ui.columns(2, |cols| {
                fields(&mut cols[0]);
                map = Some(
                    picture(
                        &mut cols[1],
                        &mut self.screen,
                        &self.tiles,
                        &source,
                        h,
                        false,
                    )
                    .0,
                );
            });
        } else {
            fields(ui);
            map = Some(picture(ui, &mut self.screen, &self.tiles, &source, h, false).0);
        }
        if let Some(map) = map {
            let paint = ui.painter_at(map.rect);
            for (i, item) in self.fields.iter().enumerate() {
                let r = map.project(item.zone);
                if item.mask {
                    paint.rect_filled(r, 0., Color32::from_rgb(20, 22, 24));
                }
                if hover == Some(i) {
                    paint.rect_stroke(
                        r.expand(2.),
                        2.,
                        egui::Stroke::new(2., app_theme::palette(ui.ctx()).accent),
                        egui::StrokeKind::Outside,
                    );
                }
            }
        }
        if let Some(text) = copy {
            self.copy(ui, text);
        }
        let zones = self
            .fields
            .iter()
            .filter(|i| i.mask)
            .map(|i| i.zone)
            .collect::<Vec<_>>();
        ui.horizontal_wrapped(|ui| {
            if primary(
                ui,
                &format!("预览遮盖 · {} 处", zones.len()),
                !zones.is_empty(),
            ) {
                self.start(ui, "正在生成遮盖副本", move |t| {
                    office::cover(&source, &zones, t).map(|p| Output::Image("已遮盖", p))
                });
            }
            if minor(ui, "复制所选信息") {
                let values = self
                    .fields
                    .iter()
                    .filter(|i| i.mask)
                    .map(|i| i.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                if values.is_empty() {
                    self.fail("请先选择信息");
                } else {
                    self.copy(ui, values);
                }
            }
        });
    }
    pub(super) fn qr_ui(&mut self, ui: &mut Ui) {
        section(ui, "生成二维码");
        note(
            ui,
            "将文字或链接写入二维码，扫码后可读取内容。生成时不访问链接。",
        );
        ui.add_sized(
            [ui.available_width(), 168.],
            egui::TextEdit::multiline(&mut self.qr)
                .char_limit(2200)
                .hint_text("粘贴网址、联系方式或其他文字"),
        );
        ui.horizontal_wrapped(|ui| {
            ui.label("边长");
            controls::slider(
                ui,
                egui::Slider::new(&mut self.size, 256..=2048).suffix(" px"),
            );
            note(ui, format!("{} / 2200 字节", self.qr.len()));
        });
        if primary(
            ui,
            "预览二维码",
            !self.qr.trim().is_empty() && self.qr.len() <= 2200,
        ) {
            let (text, size) = (self.qr.clone(), self.size);
            self.start(ui, "正在生成二维码", move |_| {
                office::qr(&text, size).map(|p| Output::Image("二维码", p))
            });
        }
    }
}
