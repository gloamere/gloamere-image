use super::*;
use light_image_tool::pipeline::PdfPage;

impl ImageApp {
    pub(super) fn pdf_page(&self) -> Option<PdfPage> {
        self.loaded.as_ref()?.pdf
    }

    pub(super) fn select_pdf_page(&mut self, page: u32) {
        let Some(pdf) = self.pdf_page() else { return };
        if self.loading
            || self.work.is_some()
            || page == pdf.page
            || !(1..=pdf.pages).contains(&page)
        {
            return;
        }
        if let Some(path) = self.current_file_path() {
            self.open_or_request(path, Some(ImageLoad::PdfPage(page, false)));
        }
    }

    pub(super) fn pdf_controls(&mut self, ui: &mut egui::Ui, pdf: PdfPage) {
        let mut selected = pdf.page;
        let ready = !self.loading
            && self.work.is_none()
            && !self.document_blocked()
            && self.pending_intent.is_none();
        ui.horizontal_centered(|ui| {
            let wide = ui.available_width() >= 540.;
            ui.add_space(10.);
            ui.strong("PDF");
            let previous = ui.add_enabled(
                ready && pdf.page > 1,
                CompactAction::new(Icon::Previous, "上一页  Page Up"),
            );
            #[cfg(windows)]
            probe_ui::record(
                ui.ctx(),
                "pdf_previous".into(),
                "PDF 上一页",
                &previous,
                false,
                true,
            );
            if previous.clicked() {
                selected = pdf.page - 1;
            }
            let input = ui.add_enabled(
                ready,
                egui::DragValue::new(&mut selected)
                    .range(1..=pdf.pages)
                    .speed(0.12)
                    .update_while_editing(false),
            );
            #[cfg(windows)]
            probe_ui::record(
                ui.ctx(),
                "pdf_page".into(),
                "跳转到页码",
                &input,
                false,
                true,
            );
            input.on_hover_text("单击输入页码，回车跳转");
            ui.label(format!("/ {} 页", pdf.pages));
            let next = ui.add_enabled(
                ready && pdf.page < pdf.pages,
                CompactAction::new(Icon::Next, "下一页  Page Down"),
            );
            #[cfg(windows)]
            probe_ui::record(
                ui.ctx(),
                "pdf_next".into(),
                "PDF 下一页",
                &next,
                false,
                true,
            );
            if next.clicked() {
                selected = pdf.page + 1;
            }
            if wide {
                ui.separator();
                ui.weak("Page Up / Down 翻页 · 导出仅保存当前页图片");
            }
        });
        self.select_pdf_page(selected);
    }
}
