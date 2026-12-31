use super::*;
use dialog_ui::{Tone, action, note};
use light_image_tool::recognition::models::Component;

fn section(ui: &mut Ui, name: &str) {
    ui.label(RichText::new(name).font(app_theme::emphasis(ui.ctx(), 15.)));
}

impl ImageApp {
    fn update_keys(&mut self, id: Option<Action>, key: String) {
        let result = (|| -> light_image_tool::Result<Bindings> {
            let mut next = Bindings::default();
            if let Some(id) = id {
                next = self.commands.bindings.clone();
                next.set(id, key)?;
            }
            #[cfg(windows)]
            if bindings::ALL
                .iter()
                .any(|&id| self.capture.uses_key(next.get(id)))
            {
                return Err(ToolError::Invalid(
                    "此按键已用于全局截图或贴图，请先在截图偏好中修改".into(),
                ));
            }
            if let Some(file) = &self.settings_path {
                next.save(&file.with_file_name("keymap.json"))?;
            }
            Ok(next)
        })();
        self.commands.recording = None;
        match result {
            Ok(keys) => {
                self.commands.bindings = keys;
                self.commands.warning.clear();
            }
            Err(e) => self.commands.warning = e.to_string(),
        }
    }

    pub(in crate::app) fn keyboard_options(&mut self, ui: &mut Ui) {
        let colors = app_theme::palette(ui.ctx());
        if let Some(id) = self.commands.recording
            && let Some(key) = listen(ui.ctx())
        {
            if key == "Escape" {
                self.commands.recording = None;
            } else if key == "Backspace" || key == "Delete" {
                self.update_keys(Some(id), String::new());
            } else {
                self.update_keys(Some(id), key);
            }
        }
        ui.horizontal(|ui| {
            section(ui, "看图快捷键");
            dialog_ui::right(ui, |ui| {
                if action(
                    ui,
                    Tone::Secondary,
                    "恢复默认",
                    self.commands.bindings != Bindings::default(),
                )
                .clicked()
                {
                    self.update_keys(None, String::new());
                }
            });
        });
        note(
            ui,
            "点按键后输入新组合，退格清空，Esc 取消。全局按键在截图偏好中设置。",
        );
        if self.settings_path.is_none() {
            note(ui, "当前修改仅在本次打开期间生效。");
        }
        if !self.commands.warning.is_empty() {
            ui.colored_label(colors.error, &self.commands.warning);
        }
        for id in bindings::ALL {
            #[cfg(not(windows))]
            if id == Action::Capture {
                continue;
            }
            ui.push_id(id.title(), |ui| {
                let active = self.commands.recording == Some(id);
                let key = self.commands.bindings.get(id);
                let hint = if active {
                    "请按组合键…"
                } else if key.is_empty() {
                    "未设置"
                } else {
                    key
                };
                let w = (ui.available_width() * 0.48).clamp(100., 162.);
                ui.horizontal(|ui| {
                    if ui.available_width() > 332. {
                        let (rect, _) =
                            ui.allocate_exact_size(Vec2::splat(19.), egui::Sense::hover());
                        viewer_ui::paint_icon(
                            ui.painter(),
                            rect.center(),
                            Target::Action(id).metadata().0,
                            if active { colors.accent } else { colors.muted },
                        );
                    }
                    ui.allocate_ui_with_layout(
                        Vec2::new((ui.available_width() - w - 12.).max(30.), 32.),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.add(egui::Label::new(id.title()).truncate())
                                .on_hover_text(id.title());
                        },
                    );
                    dialog_ui::right(ui, |ui| {
                        let button = ui.add_sized(
                            [w, 30.],
                            egui::Button::new(RichText::new(hint).size(13.).color(if active {
                                colors.accent
                            } else if key.is_empty() {
                                colors.muted
                            } else {
                                colors.text
                            }))
                            .selected(active),
                        );
                        if button.clicked() {
                            self.commands.recording = (!active).then_some(id);
                            self.commands.warning.clear();
                            button.request_focus();
                        } else if active && button.lost_focus() {
                            self.commands.recording = None;
                        }
                    });
                });
            });
        }
        ui.separator();
        note(
            ui,
            "可使用 Ctrl 或 Alt 加字母、数字及部分功能键。F1 帮助、Ctrl+K 查找工具等通用按键保留。",
        );
    }

    fn diagnostics(&self) -> String {
        let dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(std::path::Path::to_owned));
        let present = |ok| if ok { "存在" } else { "缺失" };
        let has = |name: &str| present(dir.as_ref().is_some_and(|d| d.join(name).exists()));
        let mut info = format!(
            "{} {}  {} {}\n渲染设备  {}\n界面缩放  {}%\n图像内存  {} MiB    峰值  {} MiB\nPDF  {}    文字识别目录  {}",
            viewer_ui::PRODUCT_NAME,
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            self.adapter,
            self.browse.options.ui_percent,
            light_image_tool::memory::in_use() >> 20,
            light_image_tool::memory::peak() >> 20,
            has("gloamere-pdf-worker.exe"),
            has("third-party-notices/recognition/runtime")
        );
        for id in [Component::ToChinese, Component::ToEnglish, Component::Matte] {
            info.push_str(&format!("\n{}  {}", id.label(), present(id.present())));
        }
        info
    }

    pub(in crate::app) fn help_page(&mut self, ui: &mut Ui) {
        section(ui, "快速上手");
        let keys = &self.commands.bindings;
        let shortcut = |id| {
            if keys.get(id).is_empty() {
                "Ctrl+K"
            } else {
                keys.get(id)
            }
        };
        for (label, key) in [
            ("查找工具和设置", "Ctrl+K"),
            ("新标签打开图片", "Ctrl+T"),
            ("识别文字、框选文字", "Shift+C / Shift+X"),
            ("查找图中文字", "Ctrl+F"),
            ("画笔、荧光笔和橡皮擦", "B"),
            ("开始截图", shortcut(Action::Capture)),
            ("将当前图片贴到桌面", shortcut(Action::Pin)),
            ("拼图、表格、翻译与抠图", shortcut(Action::Toolbox)),
            ("导出新副本", "Ctrl+Shift+S"),
        ] {
            ui.spacing_mut().interact_size.y = 23.;
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 132.).max(60.);
                ui.allocate_ui_with_layout(
                    Vec2::new(w, 23.),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.add(egui::Label::new(label).truncate())
                            .on_hover_text(label);
                    },
                );
                dialog_ui::right(ui, |ui| {
                    ui.label(
                        RichText::new(key)
                            .size(13.)
                            .color(app_theme::palette(ui.ctx()).muted),
                    )
                });
            });
        }
        ui.separator();
        section(ui, "截图与贴图");
        note(
            ui,
            "截图时直接拖选，R 复用上次选区，F5 刷新画面。双击空白处复制图片，Ctrl+T 贴到桌面，L 开始长截图。",
        );
        note(
            ui,
            "在截图选区和贴图上拖选文字，按 Ctrl+C 复制。截图时按 Ctrl+Shift+C 复制整段文字，Q 识别二维码。按住 Alt 拖动可避开文字。",
        );
        note(
            ui,
            "识别在本机运行。翻译和抠图需在工具箱导入离线组件。截图历史、近期文件和识别索引均可单独管理。",
        );
        ui.separator();
        section(ui, "本机诊断");
        let report = self.diagnostics();
        note(ui, &report);
        if action(ui, Tone::Secondary, "复制诊断信息", true).clicked() {
            ui.ctx().copy_text(report);
            self.toast(ui.ctx(), "已复制诊断信息");
        }
        note(
            ui,
            "只列出设备、版本、内存和组件文件状态，不包含图片内容与路径。",
        );
    }
}
