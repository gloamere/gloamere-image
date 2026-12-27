use super::*;

impl ImageApp {
    pub(super) fn select_tiff_page(&mut self, index: usize) {
        if self.loading || self.work.is_some() {
            return;
        }
        let Some(image) = &self.loaded else {
            return;
        };
        let Some(tiff) = &image.tiff else {
            return;
        };
        if index >= tiff.entries.len() {
            self.error = Some("TIFF 页码超出范围".into());
            return;
        }
        if index != tiff.selected_index {
            self.open_or_request(image.path.clone(), Some(ImageLoad::TiffPage(index)));
        }
    }

    pub(super) fn tiff_page_selector(&mut self, ui: &mut egui::Ui) {
        let Some(tiff) = self.loaded.as_ref().and_then(|image| image.tiff.clone()) else {
            return;
        };
        ui.label("TIFF 多页图片");
        let mut selected = tiff.selected_index;
        let ready = !self.loading && self.work.is_none();
        ui.horizontal(|ui| {
            let previous = ui.add_enabled(
                ready && tiff.selected_index > 0,
                CompactAction::new(Icon::Previous, "TIFF 上一页"),
            );
            if previous.clicked() {
                selected = tiff.selected_index - 1;
            }
            #[cfg(test)]
            ui.ctx().data_mut(|data| {
                data.insert_temp(egui::Id::new("tiff-previous-page"), previous.rect)
            });
            ui.add_enabled_ui(ready, |ui| {
                let menu = egui::ComboBox::from_id_salt("tiff-page")
                    .width((ui.available_width() - 40.0).max(80.0))
                    .selected_text(format!(
                        "第 {} 页 / 共 {} 页",
                        tiff.selected_index + 1,
                        tiff.entries.len()
                    ))
                    .show_ui(ui, |ui| {
                        for page in &tiff.entries {
                            let choice = ui.selectable_value(
                                &mut selected,
                                page.index,
                                format!(
                                    "第 {} 页 · {} × {} · {} 位",
                                    page.index + 1,
                                    page.width,
                                    page.height,
                                    page.bit_depth
                                ),
                            );
                            #[cfg(test)]
                            ui.ctx().data_mut(|data| {
                                data.insert_temp(
                                    egui::Id::new(("tiff-page-choice", page.index)),
                                    choice.rect,
                                )
                            });
                            #[cfg(not(test))]
                            let _ = choice;
                        }
                    });
                #[cfg(test)]
                ui.ctx().data_mut(|data| {
                    data.insert_temp(egui::Id::new("tiff-page-trigger"), menu.response.rect)
                });
                if menu.response.has_focus() {
                    ui.ctx().data_mut(|data| {
                        data.insert_temp(egui::Id::new("viewer-command-focus"), menu.response.id)
                    });
                }
                menu.response.on_hover_text("选择 TIFF 文件中的页面");
            });
            let next = ui.add_enabled(
                ready && tiff.selected_index + 1 < tiff.entries.len(),
                CompactAction::new(Icon::Next, "TIFF 下一页"),
            );
            if next.clicked() {
                selected = tiff.selected_index + 1;
            }
            #[cfg(test)]
            ui.ctx()
                .data_mut(|data| data.insert_temp(egui::Id::new("tiff-next-page"), next.rect));
        });
        ui.small("复制和导出使用当前页，保存为单张 PNG / JPEG 新副本");
        if selected != tiff.selected_index {
            self.select_tiff_page(selected);
        }
    }
}

pub(super) fn image_format_label(image: &LoadedImage) -> String {
    if let Some(pdf) = image.pdf {
        format!("PDF · 第 {} 页 / 共 {} 页", pdf.page, pdf.pages)
    } else if let Some([w, h]) = image.preview_source {
        format!("{:?} 预览 · 原图 {w} × {h}", image.format)
    } else if image.format == image::ImageFormat::Png && image.animation.is_some() {
        "APNG".into()
    } else {
        format!("{:?}", image.format)
    }
}
