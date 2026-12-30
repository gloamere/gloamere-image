use super::*;
use light_image_tool::studio::{
    compose::{self, Direction},
    pdf::{self, Paper},
};
pub(super) struct Files {
    items: Vec<PathBuf>,
    selected: usize,
    options: compose::Options,
    pdf: pdf::Options,
}
impl Files {
    pub(super) fn new(current: Option<PathBuf>) -> Self {
        Self {
            items: current
                .into_iter()
                .filter(|p| !p.extension().is_some_and(|s| s.eq_ignore_ascii_case("pdf")))
                .collect(),
            selected: 0,
            options: Default::default(),
            pdf: Default::default(),
        }
    }
    fn list(&mut self, ui: &mut Ui, h: f32) {
        let count = self.items.len();
        if count == 0 {
            let p = app_theme::palette(ui.ctx());
            egui::Frame::new()
                .fill(p.panel)
                .corner_radius(10)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_min_height(h);
                    ui.vertical_centered(|ui| {
                        ui.add_space((h * 0.5 - 16.).max(2.));
                        note(ui, "添加图片后，按列表顺序合成。");
                    });
                });
            return;
        }
        let mut move_to = None;
        let mut remove = None;
        egui::ScrollArea::vertical()
            .max_height(h)
            .id_salt("arrange")
            .auto_shrink([false, false])
            .show_rows(ui, 32., count, |ui, range| {
                for i in range {
                    let path = &self.items[i];
                    ui.push_id(i, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.;
                            ui.spacing_mut().button_padding.x = 4.;
                            ui.spacing_mut().interact_size.y = 30.;
                            let s = format!(
                                "{:02}     {}",
                                i + 1,
                                path.file_name().unwrap_or_default().to_string_lossy()
                            );
                            let w = (ui.available_width() - 128.).max(48.);
                            if ui
                                .add_sized(
                                    [w, 32.],
                                    egui::Button::selectable(i == self.selected, s).truncate(),
                                )
                                .on_hover_text(path.display().to_string())
                                .clicked()
                            {
                                self.selected = i;
                            }
                            if ui.add_enabled(i > 0, egui::Button::new("上移")).clicked() {
                                move_to = Some((i, i - 1));
                            }
                            if ui
                                .add_enabled(i + 1 < count, egui::Button::new("下移"))
                                .clicked()
                            {
                                move_to = Some((i, i + 1));
                            }
                            if ui
                                .add(CompactAction::new(Icon::Close, "从列表移除"))
                                .clicked()
                            {
                                remove = Some(i);
                            }
                        });
                    });
                }
            });
        if let Some((i, j)) = move_to {
            self.items.swap(i, j);
            self.selected = j;
        }
        if let Some(i) = remove {
            self.items.remove(i);
            self.selected = self.selected.min(self.items.len().saturating_sub(1));
        }
    }
    fn settings(&mut self, ui: &mut Ui, is_pdf: bool) {
        if is_pdf {
            ui.horizontal_wrapped(|ui| {
                ui.label("纸张");
                ui.selectable_value(&mut self.pdf.paper, Paper::Image, "适应图片");
                ui.selectable_value(&mut self.pdf.paper, Paper::A4, "A4");
                ui.selectable_value(&mut self.pdf.paper, Paper::Letter, "Letter");
                ui.add(
                    egui::DragValue::new(&mut self.pdf.margin)
                        .range(0..=96)
                        .prefix("页边距  ")
                        .suffix(" pt"),
                );
            });
            note(
                ui,
                "每张图片一页，横图自动使用横向页面。透明区域以白色显示。",
            );
            return;
        }
        let options = &mut self.options;
        ui.horizontal_wrapped(|ui| {
            for (id, name) in [
                (Direction::Vertical, "竖排"),
                (Direction::Horizontal, "横排"),
                (Direction::Grid, "网格"),
                (Direction::Scroll, "纵向去重"),
                (Direction::ScrollAcross, "横向去重"),
            ] {
                ui.selectable_value(&mut options.layout, id, name);
            }
        });
        if matches!(options.layout, Direction::Scroll | Direction::ScrollAcross) {
            note(
                ui,
                "按重叠区域拼接同尺寸截图。画面重复或找不到可靠接缝时会提示调整顺序。",
            );
        } else {
            ui.horizontal_wrapped(|ui| {
                let size = match options.layout {
                    Direction::Vertical => "单图最大宽度",
                    Direction::Horizontal => "单图最大高度",
                    _ => "单图最长边",
                };
                ui.label(size);
                ui.add(
                    egui::DragValue::new(&mut options.across)
                        .range(48..=8192)
                        .suffix(" px"),
                );
                if options.layout == Direction::Grid {
                    ui.add(
                        egui::DragValue::new(&mut options.columns)
                            .range(1..=16)
                            .suffix(" 列"),
                    );
                }
                ui.add(
                    egui::DragValue::new(&mut options.gap)
                        .range(0..=500)
                        .prefix("间隔  ")
                        .suffix(" px"),
                );
                ui.label("底色");
                ui.color_edit_button_srgba_unmultiplied(&mut options.background);
            });
        }
    }
}
impl Desk {
    pub(super) fn arrange_ui(&mut self, ui: &mut Ui) {
        let is_pdf = self.page == Page::Pdf;
        let start = ui.cursor().top();
        ui.horizontal_wrapped(|ui| {
            if minor(ui, "添加图片…")
                && let Some(files) = rfd::FileDialog::new()
                    .set_title("按所需顺序选择图片")
                    .pick_files()
            {
                if self.arrange.items.len() + files.len() > 150 {
                    self.fail("每次最多合成 150 张图片");
                } else {
                    self.arrange.items.extend(files);
                }
            }
            if minor(ui, "倒序") {
                self.arrange.items.reverse();
                self.arrange.selected = self
                    .arrange
                    .items
                    .len()
                    .saturating_sub(self.arrange.selected + 1);
            }
            if minor(ui, "清空列表") {
                self.arrange.items.clear();
                self.arrange.selected = 0;
            }
            ui.label(format!("共 {} 张", self.arrange.items.len()));
        });
        self.arrange.settings(ui, is_pdf);
        let h = (self.height - (ui.cursor().top() - start) - 54.).max(120.);
        self.arrange.list(ui, h);
        ui.horizontal_wrapped(|ui| {
            let n = self.arrange.items.len();
            if primary(
                ui,
                if is_pdf { "导出 PDF" } else { "预览拼图" },
                n >= if is_pdf { 1 } else { 2 },
            ) {
                let files = self.arrange.items.clone();
                let status = self.progress.clone();
                let progress = move |i| {
                    *status.lock().unwrap_or_else(|e| e.into_inner()) =
                        format!("正在处理第 {i} / {n} 张图片")
                };
                if is_pdf {
                    if let Some(target) = rfd::FileDialog::new()
                        .set_title("将图片合成 PDF")
                        .add_filter("PDF 文档", &["pdf"])
                        .set_file_name("图片合成.pdf")
                        .save_file()
                    {
                        let options = self.arrange.pdf;
                        self.start(ui, "准备 PDF 页面", move |t| {
                            pdf::save(&files, &target, options, progress, t)?;
                            Ok(Output::Notice(format!(
                                "已保存 {n} 页文档 · {}",
                                target.display()
                            )))
                        });
                    }
                } else {
                    let options = self.arrange.options;
                    self.start(ui, "准备拼接", move |t| {
                        compose::join(&files, options, progress, t)
                            .map(|p| Output::Image("拼图", p))
                    });
                }
            }
            note(ui, "按列表顺序读取磁盘文件。");
        });
    }
}
