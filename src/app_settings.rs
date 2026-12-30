//! Viewer preferences stay separate from the document and the export draft.
use super::*;
use dialog_ui::{Dialog, Tone};
use egui::{Align, Align2, Layout, Response, RichText, Stroke, StrokeKind, Ui};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Page {
    Appearance,
    Browse,
    Ai,
    #[cfg(windows)]
    Shell,
    Updates,
    Keyboard,
    Help,
}

impl Page {
    const ALL: &'static [(Self, Icon, &'static str, &'static str)] = &[
        (Self::Appearance, Icon::Theme, "外观与画布", "appearance"),
        (Self::Browse, Icon::List, "浏览与缓存", "browse"),
        (Self::Keyboard, Icon::List, "快捷键", "keys"),
        (Self::Ai, Icon::AiDetect, "AI 检测", "ai"),
        #[cfg(windows)]
        (Self::Shell, Icon::Open, "资源管理器", "shell"),
        (Self::Updates, Icon::Refresh, "应用更新", "updates"),
        (Self::Help, Icon::Info, "帮助与诊断", "help"),
    ];
}

fn record(response: &Response, id: &str, label: &str) {
    #[cfg(windows)]
    probe_ui::record(
        &response.ctx,
        format!("settings_{id}"),
        label,
        response,
        false,
        true,
    );
    #[cfg(not(windows))]
    let _ = (response, id, label);
}

fn section(ui: &mut Ui, title: &str) {
    ui.label(RichText::new(title).font(app_theme::emphasis(ui.ctx(), 15.)));
}

fn swatch(
    ui: &mut Ui,
    width: f32,
    label: &str,
    active: bool,
    background: CanvasBackground,
) -> Response {
    let p = app_theme::palette(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 72.), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), active, label)
    });
    let sample = Rect::from_min_max(
        rect.min + Vec2::splat(3.),
        rect.right_bottom() - Vec2::new(3., 26.),
    );
    let painter = ui.painter_at(rect);
    let (base, checker) = background.colors();
    let color = if background == CanvasBackground::Automatic {
        p.canvas
    } else {
        Color32::from_rgb(base[0], base[1], base[2])
    };
    painter.rect_filled(sample, 5., color);
    if let Some(checker) = checker {
        viewer_ui::paint_checker(&painter, sample, checker);
    }
    let focus = active || response.has_focus();
    painter.rect_stroke(sample, 5., Stroke::new(1., p.border), StrokeKind::Inside);
    if focus || response.hovered() {
        painter.rect_stroke(
            sample.expand(2.),
            7.,
            Stroke::new(if focus { 2. } else { 1. }, p.accent),
            StrokeKind::Inside,
        );
    }
    painter.text(
        rect.center_bottom() - Vec2::new(0., 11.),
        Align2::CENTER_CENTER,
        label,
        if active {
            app_theme::emphasis(ui.ctx(), 13.)
        } else {
            egui::FontId::proportional(13.)
        },
        if active { p.accent } else { p.text },
    );
    response
}

impl ImageApp {
    fn appearance_controls(&mut self, ui: &mut Ui) {
        section(ui, "界面主题");
        let active = Appearance::ALL
            .iter()
            .position(|mode| *mode == self.preferences.appearance)
            .unwrap_or_default();
        let themes = dialog_ui::segments(
            ui,
            ui.available_width(),
            Appearance::ALL.map(|mode| mode.label()),
            active,
            [true; 3],
        );
        for ((mode, button), id) in Appearance::ALL
            .into_iter()
            .zip(themes)
            .zip(["system", "light", "dark"])
        {
            record(&button, id, mode.label());
            if button.clicked() {
                self.set_appearance(ui.ctx(), mode);
            }
        }
        ui.add_space(4.);
        section(ui, "界面大小");
        let choices = settings::ViewerOptions::UI_SCALES;
        let active = choices
            .iter()
            .position(|percent| self.browse.options.ui_percent == *percent)
            .unwrap_or(1);
        let labels = choices.map(|percent| format!("{percent}%"));
        let sizes = dialog_ui::segments(
            ui,
            ui.available_width(),
            labels.each_ref().map(String::as_str),
            active,
            [true; 4],
        );
        for (percent, button) in choices.into_iter().zip(sizes) {
            let label = format!("{percent}%");
            record(&button, &format!("size_{percent}"), &label);
            if button.clicked() && self.browse.options.ui_percent != percent {
                self.browse.options.ui_percent = percent;
                self.save_viewer_options();
                ui.ctx().set_zoom_factor(percent as f32 / 100.);
            }
        }
        dialog_ui::note(
            ui,
            "按系统缩放调整文字、按钮和面板。图片的实际像素比例保持不变。",
        );
        ui.add_space(4.);
        section(ui, "画布背景");
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = if ui.available_width() < 370. { 4. } else { 8. };
            let width = ((ui.available_width() - 4. * ui.spacing().item_spacing.x) / 5.).floor();
            for (index, background) in CanvasBackground::ALL.into_iter().enumerate() {
                let response = swatch(
                    ui,
                    width,
                    background.label(),
                    self.preferences.background == background,
                    background,
                );
                record(&response, &format!("canvas_{index}"), background.label());
                if response.clicked() {
                    self.preferences.background = background;
                    self.save_preferences();
                }
            }
        });
        dialog_ui::note(ui, "棋盘格方便查看透明区域，导出时不会带上画布背景。");
    }

    fn settings_body(&mut self, ui: &mut Ui, page: Page) {
        ui.spacing_mut().interact_size.y = ui.spacing().interact_size.y.min(32.);
        ui.spacing_mut().item_spacing.y = if ui.available_height() < 245. { 5. } else { 8. };
        match page {
            Page::Appearance => self.appearance_controls(ui),
            Page::Keyboard => self.keyboard_options(ui),
            Page::Help => self.help_page(ui),
            Page::Browse => {
                section(ui, "翻图与预读");
                self.browse_preferences(ui);
                ui.separator();
                section(ui, "工具栏与缓存");
                self.cache_menu(ui);
            }
            Page::Ai => {
                section(ui, "本地 AI 检测");
                self.ai_settings_ui(ui);
                ui.separator();
                ui.collapsing("图片列表筛选", |ui| self.ai_filter_choices(ui));
            }
            #[cfg(windows)]
            Page::Shell => {
                section(ui, "资源管理器缩略图");
                self.shell_settings_ui(ui);
            }
            Page::Updates => {
                section(ui, "应用与组件更新");
                self.update_settings_ui(ui);
            }
        }
    }

    pub(super) fn dismiss_settings(&mut self) {
        #[cfg(windows)]
        {
            self.shell_settings = shell_ui::Settings::default();
        }
        self.commands.recording = None;
        self.settings_page = None;
        self.restore_more_focus = true;
    }

    pub(super) fn settings_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut page) = self.settings_page else {
            return;
        };
        let result =
            Dialog::new("viewer-settings", Icon::Settings, "设置", 782.).show(ctx, |ui, layout| {
                let narrow =
                    ui.available_width() < 592. || layout.short || layout.body_limit < 306.;
                let height = layout.body_limit.min(382.);
                if narrow {
                    let before = ui.cursor().top();
                    ui.horizontal(|ui| {
                        let selected = Page::ALL.iter().find(|(p, ..)| *p == page).unwrap().2;
                        egui::ComboBox::from_id_salt("settings-section")
                            .selected_text(selected)
                            .width(ui.available_width())
                            .show_ui(ui, |ui| {
                                for &(id, _, title, key) in Page::ALL {
                                    let response = ui.selectable_value(&mut page, id, title);
                                    record(&response, key, title);
                                }
                            });
                    });
                    let available = (height - (ui.cursor().top() - before)).max(42.);
                    egui::ScrollArea::vertical()
                        .id_salt(("compact-settings", page as u8))
                        .max_height(available)
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.settings_body(ui, page));
                } else {
                    ui.horizontal_top(|ui| {
                        ui.allocate_ui_with_layout(
                            Vec2::new(162., height),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.spacing_mut().item_spacing.y = 5.;
                                ui.set_width(162.);
                                for &(id, icon, title, key) in Page::ALL {
                                    let button = ui.add(
                                        ActionButton::new(icon, title).selected(page == id).menu(),
                                    );
                                    record(&button, key, title);
                                    if button.clicked() {
                                        page = id;
                                    }
                                }
                            },
                        );
                        ui.add_space(4.);
                        let (divider, _) =
                            ui.allocate_exact_size(Vec2::new(1., height), egui::Sense::hover());
                        ui.painter()
                            .rect_filled(divider, 0., app_theme::palette(ctx).separator);
                        ui.add_space(8.);
                        ui.vertical(|ui| {
                            egui::ScrollArea::vertical()
                                .id_salt(("settings-page", page as u8))
                                .max_height(height)
                                .auto_shrink([false, false])
                                .show(ui, |ui| self.settings_body(ui, page));
                        });
                    });
                }
                layout.footer(ui);
                ui.horizontal(|ui| {
                    if let Some(warning) = &self.settings_warning {
                        let available = (ui.available_width() - 108.).max(48.);
                        ui.add_sized(
                            [available, ui.spacing().interact_size.y],
                            egui::Label::new(
                                RichText::new(warning).color(app_theme::palette(ctx).warning),
                            )
                            .truncate(),
                        )
                        .on_hover_text(warning);
                    } else {
                        dialog_ui::note(
                            ui,
                            format!(
                                "{}  ·  v{}",
                                viewer_ui::PRODUCT_NAME,
                                env!("CARGO_PKG_VERSION")
                            ),
                        );
                    }
                    dialog_ui::right(ui, |ui| {
                        let finish = dialog_ui::action(ui, Tone::Primary, "完成", true);
                        record(&finish, "done", "完成");
                        finish.clicked()
                    })
                })
                .inner
            });
        if result.inner || result.dismissed {
            self.dismiss_settings();
        } else {
            if page != Page::Keyboard {
                self.commands.recording = None;
            }
            self.settings_page = Some(page);
        }
    }
}
