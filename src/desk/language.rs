use super::*;
use light_image_tool::annotation::{Mark, Shape};

/// Join glyphs that the reader presents as one line. The editable transcription
/// may change text, but a changed line count cannot be mapped safely.
fn line_boxes(doc: &Document) -> Vec<Zone> {
    let flow = doc.flow(recognition::Layout::Lines);
    let mut boxes = vec![];
    let mut current = None::<Zone>;
    for (c, r) in flow.text.chars().zip(flow.boxes) {
        if c == '\n' {
            if let Some(z) = current.take() {
                boxes.push(z);
            }
        } else if let Some(r) = r {
            current = Some(current.map_or(r, |z| z.union(r)));
        }
    }
    if let Some(z) = current {
        boxes.push(z);
    }
    boxes
}
fn translated_marks(ctx: &egui::Context, boxes: Vec<Zone>, translated: &str) -> Result<Vec<Mark>> {
    let segments = translated.split('\n').collect::<Vec<_>>();
    if boxes.len() != segments.len() || segments.len() > 30 {
        return Err(ToolError::Invalid(
            "译文行数与原图不一致，请保留原有换行".into(),
        ));
    }
    let mut out = vec![];
    let mut labels = vec![];
    let mut used = 0;
    for (area, text) in boxes.into_iter().zip(segments) {
        if text.trim().is_empty() {
            continue;
        }
        let size = area.h.clamp(14, 84);
        let Shape::Text {
            stride, coverage, ..
        } = annotation_ui::text_shape(ctx, text.trim(), [0, 0], size)?
        else {
            unreachable!()
        };
        let h = coverage.len() / stride;
        let ratio = (area.w as f32 / stride as f32)
            .min(area.h as f32 / h as f32)
            .min(1.);
        let (w, h2) = ((ratio * stride as f32) as u32, (ratio * h as f32) as u32);
        if w < 2 || h2 < 4 {
            return Err(ToolError::Invalid(
                "有一行译文过长，无法清晰放回图片，请缩短该行".into(),
            ));
        }
        used += w * h2;
        if used > 12 * 1024 * 1024 {
            return Err(ToolError::Invalid("译文图层过大，请分区处理".into()));
        }
        let mask = image::GrayImage::from_raw(stride as u32, h as u32, coverage.to_vec()).unwrap();
        let mask = image::imageops::resize(&mask, w, h2, image::imageops::FilterType::Triangle);
        let area = [area.x, area.y, area.w, area.h];
        out.push(Mark {
            shape: Shape::Cover(area),
            width: 1,
            color: [250, 250, 248],
        });
        labels.push(Mark {
            shape: Shape::Text {
                at: [area[0], area[1] + (area[3] - h2) / 2],
                stride: w as usize,
                coverage: mask.into_raw().into(),
            },
            width: 1,
            color: [22, 30, 38],
        });
    }
    out.extend(labels);
    Ok(out)
}
fn editor(
    ui: &mut Ui,
    caption: &str,
    text: &mut String,
    height: f32,
    limit: usize,
    placeholder: &str,
) -> bool {
    dialog_ui::field_label(ui, caption);
    egui::ScrollArea::vertical()
        .id_salt(caption)
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_sized(
                [ui.available_width(), height],
                egui::TextEdit::multiline(text)
                    .margin(egui::Margin::same(10))
                    .hint_text(placeholder)
                    .char_limit(limit),
            )
            .changed()
        })
        .inner
}
impl Desk {
    pub(super) fn translate_ui(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            let first = ui
                .selectable_value(&mut self.to_chinese, true, "英文 → 中文")
                .changed();
            let second = ui
                .selectable_value(&mut self.to_chinese, false, "中文 → 英文")
                .changed();
            if first || second {
                self.translation.clear();
            }
            if self.source.is_some() && minor(ui, "读取图片文字") {
                if self.doc.is_some() {
                    self.source_text = self.corrected.clone();
                    self.translation.clear();
                } else {
                    self.read(ui);
                }
            }
            if minor(ui, "离线组件") {
                self.switch(Page::Components);
            }
        });
        let component = if self.to_chinese {
            Component::ToChinese
        } else {
            Component::ToEnglish
        };
        let narrow = ui.available_width() < 540.;
        let h = (self.height - 202.).clamp(100., 360.) / if narrow { 1.6 } else { 1. };
        if narrow {
            if editor(
                ui,
                "原文",
                &mut self.source_text,
                h,
                1000,
                "粘贴文字，或从图片识别",
            ) {
                self.translation.clear();
            }
            editor(
                ui,
                "译文",
                &mut self.translation,
                h,
                8000,
                "翻译后可校正文字",
            );
        } else {
            ui.columns(2, |cols| {
                if editor(
                    &mut cols[0],
                    "原文",
                    &mut self.source_text,
                    h,
                    1000,
                    "粘贴文字，或从图片识别",
                ) {
                    self.translation.clear();
                }
                editor(
                    &mut cols[1],
                    "译文",
                    &mut self.translation,
                    h,
                    8000,
                    "翻译后可校正文字",
                );
            });
        }
        note(
            ui,
            format!(
                "{} / 1000 字    每行最多 300 字。按图片原有换行翻译，可将译文覆盖到副本上。",
                self.source_text.chars().count()
            ),
        );
        ui.horizontal_wrapped(|ui| {
            if primary(ui, "本地翻译", !self.source_text.trim().is_empty()) {
                let lines = self
                    .source_text
                    .split('\n')
                    .map(str::to_owned)
                    .collect::<Vec<_>>();
                self.start(ui, "正在离线翻译", move |t| {
                    let text = models::translate(component, &lines, t)?;
                    Ok(Output::Translation(text.join("\n")))
                });
            }
            if action(
                ui,
                Tone::Secondary,
                "复制译文",
                !self.translation.is_empty(),
            )
            .clicked()
            {
                self.copy(ui, self.translation.clone());
            }
            if action(
                ui,
                Tone::Secondary,
                "预览译图",
                self.doc.is_some() && !self.translation.is_empty(),
            )
            .clicked()
                && let (Some(img), Some(doc)) = (self.source.clone(), &self.doc)
            {
                match translated_marks(ui.ctx(), line_boxes(doc), &self.translation) {
                    Ok(marks) => self.start(ui, "正在排版译文", move |t| {
                        markup::flatten(&img, &marks, t).map(|p| Output::Image("翻译副本", p))
                    }),
                    Err(e) => self.fail(e),
                }
            }
        });
    }
    pub(super) fn components_ui(&mut self, ui: &mut Ui) {
        section(ui, "按需导入离线组件");
        note(
            ui,
            "选取包含模型文件的文件夹。导入时验证版本和完整性，组件只在执行对应操作时加载。",
        );
        ui.add_space(5.);
        let p = app_theme::palette(ui.ctx());
        for (item, size) in [
            (Component::Matte, "4.4 MiB"),
            (Component::ToChinese, "114 MiB"),
            (Component::ToEnglish, "114 MiB"),
        ] {
            let present = item.present();
            egui::Frame::new()
                .inner_margin(12.)
                .fill(p.panel)
                .corner_radius(9)
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(item.label()).font(app_theme::emphasis(ui.ctx(), 14.)),
                        );
                        ui.label(RichText::new(size).size(13.).color(p.muted));
                        ui.label(
                            RichText::new(if present { "已导入" } else { "未安装" })
                                .color(if present { p.accent } else { p.muted }),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if minor(ui, if present { "重新导入" } else { "导入" })
                                && let Some(dir) = rfd::FileDialog::new()
                                    .set_title("选择模型包目录")
                                    .pick_folder()
                            {
                                self.start(ui, "正在校验离线组件", move |t| {
                                    item.install(&dir, t)?;
                                    Ok(Output::Notice(format!("{}已就绪", item.label())))
                                });
                            }
                        });
                    });
                });
        }
        if let Ok(dir) = models::directory() {
            dialog_ui::field_label(ui, "本机模型目录");
            let path = dir.display().to_string();
            ui.add(egui::Label::new(&path).truncate())
                .on_hover_text(&path);
            if minor(ui, "复制路径") {
                self.copy(ui, path);
            }
        }
    }
    pub(super) fn matte_ui(&mut self, ui: &mut Ui) {
        section(ui, "移除背景，保留主体");
        note(
            ui,
            "适合单个主体。以透明 PNG 导出可保留边缘，向右调节可保留更多前景。",
        );
        let Some(img) = self.source.clone() else {
            note(ui, "请先打开图片。");
            return;
        };
        picture(
            ui,
            &mut self.screen,
            &self.tiles,
            &img,
            (self.height - 163.).max(120.),
            false,
        );
        ui.horizontal_wrapped(|ui| {
            ui.label("边缘");
            controls::slider(ui, egui::Slider::new(&mut self.edge, -80..=80));
            if primary(ui, "预览抠图", true) {
                let edge = self.edge;
                self.start(ui, "正在分离主体", move |t| {
                    models::matte(&img, edge, t).map(|p| Output::Image("透明背景", p))
                });
            }
            if minor(ui, "离线组件") {
                self.switch(Page::Components);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn translation_uses_the_same_lines_as_reader() {
        let doc = Document::from_lines(vec![
            recognition::Line::plain("图", Zone::new(0, 0, 14, 12)),
            recognition::Line::plain("片", Zone::new(16, 0, 14, 12)),
            recognition::Line::plain("文字", Zone::new(0, 36, 30, 14)),
        ]);
        assert_eq!(
            line_boxes(&doc),
            [Zone::new(0, 0, 30, 12), Zone::new(0, 36, 30, 14)]
        );
        assert!(translated_marks(&egui::Context::default(), line_boxes(&doc), "image").is_err());
    }
}
