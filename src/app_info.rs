//! Basic photo details use the hash-checked evidence already read by the isolated worker.
use super::*;

pub(super) fn byte_label(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.)
    } else {
        format!("{:.2} MiB", bytes as f64 / 1048576.)
    }
}

fn exif_label(name: &str) -> &str {
    match name {
        "Make" => "厂商",
        "Model" => "型号",
        "LensModel" => "镜头",
        "DateTimeOriginal" => "拍摄时间",
        "DateTime" => "修改时间",
        "ExposureTime" => "快门",
        "FNumber" => "光圈",
        "PhotographicSensitivity" => "ISO",
        "FocalLength" => "焦距",
        _ => name,
    }
}

fn property(ui: &mut egui::Ui, key: &str, value: impl Into<egui::WidgetText>) {
    ui.horizontal_top(|ui| {
        let label = ui.weak(key);
        ui.add_space((54. - label.rect.width()).max(0.));
        ui.add(egui::Label::new(value).wrap());
    });
}

impl ImageApp {
    pub(super) fn file_info(&mut self, ui: &mut egui::Ui) {
        let [w, h] = self.dimensions();
        let colors = app_theme::palette(ui.ctx());
        let name = self.document_name();
        ui.add(egui::Label::new(egui::RichText::new(&name).strong()).truncate())
            .on_hover_text(name);
        ui.add_space(4.);
        property(
            ui,
            if self.edited {
                "当前尺寸"
            } else {
                "尺寸"
            },
            format!("{w} × {h} 像素"),
        );
        if let Some(image) = &self.loaded {
            let format = if let Some(raw) = &image.raw {
                format!("{} · 内嵌 JPEG 预览", raw.format.label())
            } else {
                tiff_ui::image_format_label(image).to_ascii_uppercase()
            };
            property(ui, "格式", format);
            property(ui, "文件大小", byte_label(image.file_bytes));
            if let Some(raw) = &image.raw {
                if let Some((width, height)) = raw.raw_dimensions {
                    property(ui, "原片", format!("{width} × {height} 像素"));
                }
                ui.small("仅处理内嵌预览，原片未解码。");
            } else if image.preview_source.is_some() {
                ui.small("编辑与导出只使用缩小预览，原文件保持不变。");
            }
            if image.format != image::ImageFormat::Jpeg && image.pdf.is_none() {
                property(
                    ui,
                    "透明像素",
                    if self.current_has_alpha { "有" } else { "无" },
                );
            }
            if image.orientation != 1 {
                property(ui, "EXIF 方向", format!("{}（已应用）", image.orientation));
            }
            property(ui, "色彩", &image.color_status);
            for warning in &image.warnings {
                ui.colored_label(colors.warning, warning);
            }
        } else {
            property(ui, "色彩", &self.temporary_color_status);
            ui.small("临时副本没有原文件的 EXIF 或签名。");
        }
        self.icon_size_selector(ui);
        self.tiff_page_selector(ui);
        if let Some(report) = &self.evidence
            && !report.camera_exif.is_empty()
        {
            ui.separator();
            ui.strong("相机与拍摄参数");
            for field in &report.camera_exif {
                property(ui, exif_label(&field.label), field.value.trim_matches('"'));
            }
            ui.small("来自原文件的 EXIF，可被修改。");
        }
        ui.separator();
        if matches!(self.source, DocumentSource::File) {
            if self.edited {
                ui.colored_label(colors.warning, "编辑后的副本不继承原图签名。");
            }
            // CollapsingHeader lays its caption out on one unwrapped line. A
            // long status can move the panel edge under the central canvas.
            let stage = match self.evidence_stage {
                EvidenceStage::NotStarted => "未核验",
                EvidenceStage::Running => "核验中",
                EvidenceStage::Complete => "已结束",
                EvidenceStage::Cancelled => "已取消",
                EvidenceStage::Failed => "核验失败",
            };
            egui::CollapsingHeader::new(format!("来源证据 · {stage}"))
                .id_salt("file-source")
                .show(ui, |ui| self.evidence_ui(ui))
                .header_response
                .on_hover_text(evidence_stage_label(self.evidence_stage));
            let requested = std::mem::take(&mut self.ai_view.details_requested);
            let response = egui::CollapsingHeader::new("AI 检测与人工标记")
                .id_salt("file-ai")
                .open(requested.then_some(true))
                .show(ui, |ui| self.ai_details(ui));
            if requested {
                response
                    .header_response
                    .scroll_to_me(Some(egui::Align::Min));
            }
            ui.separator();
        }
    }
}
