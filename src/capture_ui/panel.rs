use super::*;
use controls::{Style, button};
use dialog_ui::{Dialog, Tone, action};
use egui::{RichText, Ui};
use light_image_tool::capture::Hotkey;
#[path = "gallery.rs"]
mod gallery;

#[derive(PartialEq, Eq, Copy, Clone)]
pub(super) enum Page {
    Start,
    Settings,
    History,
}
#[derive(Default)]
pub(super) struct History {
    entries: Vec<history::Entry>,
    gallery: gallery::Gallery,
    removing: Option<i64>,
    query: String,
    favorites: bool,
    clear: bool,
    all: bool,
}
impl Capture {
    pub(in crate::app) fn gallery_loading(&self) -> bool {
        self.panel == Some(Page::History) && self.history.gallery.busy()
    }
    pub(in crate::app) fn panel_report(&self) -> serde_json::Value {
        let page = self.panel.map(|page| match page {
            Page::Start => "capture",
            Page::History => "capture-history",
            Page::Settings => "capture-settings",
        });
        serde_json::json!({"page":page, "entries":self.history.entries.len(),"thumbnails":self.history.gallery.ready(), "held": self.held.is_some(), "scroll_exact": self.roll_preview.is_some()})
    }
    fn show_page(&mut self, page: Page) {
        self.panel = Some(page);
        self.history.removing = None;
        if page != Page::History {
            self.history.gallery = Default::default();
        }
        if page == Page::Settings {
            self.draft = self.options.clone();
        }
        if page == Page::History {
            self.history.clear = false;
            self.history.all = false;
            if let Some(path) = self
                .path
                .as_ref()
                .map(|p| p.with_file_name("screens.sqlite"))
            {
                match history::list(&path) {
                    Ok(rows) => {
                        self.history.gallery.retain(&rows);
                        self.history.entries = rows;
                    }
                    Err(e) => self.warning = e.to_string(),
                }
            }
        }
    }
    fn apply_settings(
        &mut self,
        ctx: &egui::Context,
        bindings: &settings::bindings::Bindings,
    ) -> Result<()> {
        Self::check_keys(&self.draft, bindings)?;
        let old = self.options.clone();
        self.options = self.draft.clone();
        let result = self.subscribe(ctx).and_then(|_| {
            if let Some(path) = &self.path {
                self.options.save(path)?;
            }
            Ok(())
        });
        if let Err(e) = result {
            self.options = old;
            self.subscribe(ctx)?;
            return Err(e);
        }
        self.warning.clear();
        self.show_page(Page::Start);
        Ok(())
    }
    fn preferences(&mut self, ui: &mut Ui) {
        let o = &mut self.draft;
        ui.checkbox(&mut o.shortcuts, "启用全局快捷键");
        dialog_ui::note(ui, "仅在应用运行时有效。点击按键框后按下新的组合键。");
        ui.add_enabled_ui(o.shortcuts, |ui| {
            egui::Grid::new("bindings")
                .num_columns(2)
                .spacing([24., 6.])
                .show(ui, |ui| {
                    for (i, label) in [
                        "截图",
                        "贴出剪贴板图片",
                        "隐藏或显示全部贴图",
                        "恢复主窗口与贴图",
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        ui.label(label);
                        let id = ui.id().with(("record-key", i));
                        let active = ui
                            .ctx()
                            .data(|d| d.get_temp::<bool>(id).unwrap_or_default());
                        let key = &mut o.keys[i];
                        let res = ui.add_sized(
                            [158., 30.],
                            egui::Button::new(if active {
                                "输入组合键…".into()
                            } else {
                                key.label()
                            })
                            .selected(active),
                        );
                        if res.clicked() {
                            res.request_focus();
                            ui.ctx().data_mut(|d| d.insert_temp(id, !active));
                        }
                        if active {
                            let new = ui.input(|input| {
                                input.events.iter().find_map(|e| {
                                    if let egui::Event::Key {
                                        key,
                                        modifiers,
                                        pressed: true,
                                        repeat: false,
                                        ..
                                    } = e
                                    {
                                        let name = key.name();
                                        if name.len() == 1 {
                                            let k = Hotkey {
                                                ctrl: modifiers.ctrl,
                                                alt: modifiers.alt,
                                                shift: modifiers.shift,
                                                key: name.as_bytes()[0].to_ascii_uppercase(),
                                            };
                                            if k.valid() {
                                                return Some(k);
                                            }
                                        }
                                    }
                                    None
                                })
                            });
                            if res.has_focus()
                                && let Some(k) = new
                            {
                                *key = k;
                            }
                            if new.is_some() || !res.has_focus() {
                                ui.ctx().data_mut(|d| d.remove::<bool>(id));
                            }
                        }
                        ui.end_row();
                    }
                });
            if ui.small_button("恢复默认按键").clicked() {
                o.keys = Hotkey::default_keys();
            }
        });
        ui.checkbox(&mut o.tray, "关闭主窗口时保留在系统托盘")
            .on_hover_text("单击托盘图标恢复窗口，右键开始截图或退出。未保存的图片仍会提示。");
        ui.separator();
        ui.checkbox(&mut o.snap, "自动选择鼠标下的窗口");
        ui.checkbox(&mut o.hide_viewer, "截图时临时隐藏看图窗口")
            .on_hover_text("结束或取消后自动恢复。如需截取当前图片，可取消勾选。");
        ui.checkbox(&mut o.pick_text, "贴图后自动识别文字并允许拖选")
            .on_hover_text("仅在本机识别，Alt 拖动贴图");
        ui.horizontal(|ui| {
            ui.label("延时截图");
            ui.add(
                egui::DragValue::new(&mut o.delay)
                    .range(1..=60)
                    .suffix(" 秒"),
            );
        });
        ui.separator();
        ui.checkbox(&mut o.history, "在此电脑保留截图历史");
        if o.history {
            ui.horizontal(|ui| {
                ui.label("保留");
                ui.add(
                    egui::DragValue::new(&mut o.days)
                        .range(1..=90)
                        .suffix(" 天"),
                );
            });
        }
        dialog_ui::note(
            ui,
            "仅保存确认后的选区，最多 100 张或 256 MiB。收藏免过期。关闭后仍可手动清除已有历史。",
        );
    }
    fn history_list(&mut self, ui: &mut Ui, layout: dialog_ui::Metrics) {
        let Some(path) = self
            .path
            .as_ref()
            .map(|p| p.with_file_name("screens.sqlite"))
        else {
            ui.label("当前会话未启用本地数据。");
            return;
        };
        let h = &mut self.history;
        h.gallery.poll(ui.ctx());
        let start = ui.cursor().top();
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut h.query)
                    .desired_width(
                        (ui.available_width() - if layout.compact { 161. } else { 176. }).max(97.),
                    )
                    .margin(egui::Margin::symmetric(9, if layout.short { 4 } else { 8 }))
                    .hint_text("搜索名称或日期"),
            );
            ui.checkbox(&mut h.favorites, "仅收藏");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(!h.entries.is_empty(), egui::Button::new("清理…"))
                    .clicked()
                {
                    h.removing = None;
                    h.clear = true;
                }
            });
        });
        if h.entries.is_empty() {
            ui.add_space(24.);
            ui.vertical_centered(|ui| {
                ui.heading("暂无截图");
                ui.weak(if self.options.history {
                    "复制、贴图或保存后可在这里找回"
                } else {
                    "历史已关闭，可在「偏好」中开启"
                });
            });
            ui.add_space(24.);
        }
        let mut change = None;
        let mut selected = None;
        if h.clear {
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut h.all, "包括收藏");
                if action(ui, Tone::Danger, "确认清除", true).clicked() {
                    change = Some(history::Change::Clear(h.all));
                }
                if ui.button("取消").clicked() {
                    h.clear = false;
                }
            });
        }
        let mut rename = None;
        let query = h.query.trim().to_lowercase();
        let mut results = 0;
        let limit = (layout.body_limit - (ui.cursor().top() - start)
            + if layout.short { 15. } else { 30. })
        .max(48.);
        egui::ScrollArea::vertical()
            .max_height(limit)
            .auto_shrink([false, true])
            .id_salt(("history-rows", &query, h.favorites))
            .show(ui, |ui| {
                for entry in &mut h.entries {
                    if h.gallery.editing != Some(entry.id)
                        && (h.favorites && !entry.favorite
                            || !format!("{} {}", entry.time, entry.name)
                                .to_lowercase()
                                .contains(&query))
                    {
                        continue;
                    }
                    results += 1;
                    ui.separator();
                    match h
                        .gallery
                        .row(ui, &path, entry, h.removing == Some(entry.id))
                    {
                        Some(gallery::Action::Edit(star)) => {
                            rename = Some((entry.id, entry.name.trim().to_owned(), star));
                        }
                        Some(gallery::Action::Use(action)) => selected = Some((entry.id, action)),
                        Some(gallery::Action::Delete) => {
                            h.clear = false;
                            h.removing = Some(entry.id);
                        }
                        Some(gallery::Action::Confirm) => {
                            change = Some(history::Change::Remove(entry.id))
                        }
                        Some(gallery::Action::Cancel) => h.removing = None,
                        None => (),
                    }
                }
                if results == 0 && !h.entries.is_empty() {
                    ui.add_space(10.);
                    dialog_ui::note(ui, "没有符合条件的截图。请调整搜索内容或收藏筛选。");
                }
            });
        if let Some((id, name, favorite)) = &rename
            && change.is_none()
        {
            change = Some(history::Change::Edit(*id, name, *favorite));
        }
        if let Some(edit) = change {
            if let Err(e) = history::change(&path, edit) {
                self.warning = e.to_string();
            }
            self.show_page(Page::History);
        }
        if let Some((id, action)) = selected {
            self.escape();
            self.other = Some(Task::spawn(ui.ctx(), move |token| {
                finish(Arc::new(history::load(&path, id)?), action, None, token)
            }));
        }
    }
}

impl ImageApp {
    pub(in crate::app) fn preview_capture_panel(&mut self, name: &str) {
        if name == "capture-history"
            && let Some(test) = self.smoke.as_ref().filter(|s| s.isolated_input)
        {
            self.capture.path = Some(test.directory.join("profile").join("capture.json"));
        }
        self.capture.show_page(match name {
            "capture-history" => Page::History,
            "capture-settings" => Page::Settings,
            _ => Page::Start,
        });
    }
    pub(in crate::app) fn show_capture_panel(&mut self) {
        self.capture.show_page(Page::Start);
    }
    pub(in crate::app) fn capture_dialog(&mut self, ctx: &egui::Context) {
        if self.capture.held.is_some() {
            self.held_dialog(ctx);
            return;
        }
        let bindings = &self.commands.bindings;
        let c = &mut self.capture;
        let Some(mut page) = c.panel else { return };
        let colors = app_theme::palette(ctx);
        let out =
            Dialog::new("capture", Icon::Region, "截图与贴图", 558.).show(ctx, |ui, layout| {
                let tabs = dialog_ui::segments(
                    ui,
                    ui.available_width(),
                    ["截图", "历史", "偏好"],
                    match page {
                        Page::Start => 0,
                        Page::History => 1,
                        Page::Settings => 2,
                    },
                    [true; 3],
                );
                for (i, tab) in tabs.iter().enumerate() {
                    if tab.clicked() {
                        page = [Page::Start, Page::History, Page::Settings][i];
                        c.show_page(page);
                    }
                }
                ui.add_space(6.);
                let body = dialog_ui::Metrics {
                    body_limit: (layout.body_limit - ui.spacing().interact_size.y - 22.).max(58.),
                    ..layout
                };
                // Recompute space when switching from a short start page to a
                // longer history. The filter must stay above the scrolling rows.
                let body_top = ui.cursor().top();
                if page == Page::History {
                    ui.allocate_ui(
                        Vec2::new(ui.available_width(), body.body_limit + 30.),
                        |ui| {
                            c.history_list(ui, body);
                        },
                    );
                } else {
                    body.body(
                        ui,
                        if page == Page::Start {
                            "capture-items"
                        } else {
                            "capture-options"
                        },
                        |ui| match page {
                            Page::Start => {
                                ui.spacing_mut().interact_size.y = 38.;
                                ui.vertical(|ui| {
                                    let w = ui.available_width();
                                    if button(
                                        ui,
                                        "screen",
                                        "开始截图",
                                        Some(Icon::Region),
                                        Style::Main,
                                        w,
                                    )
                                    .clicked()
                                    {
                                        c.schedule(ctx, Scope::Pick, 0);
                                    }
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing.x = 8.;
                                        let width = ((w - 18.) / 3.).floor().max(80.);
                                        for (id, label, scope, delay) in [
                                            ("monitor", "当前屏幕".into(), Scope::Display, 0),
                                            ("desktop", "全部屏幕".into(), Scope::Desktop, 0),
                                            (
                                                "delay",
                                                format!("延时 {} 秒", c.options.delay),
                                                Scope::Pick,
                                                c.options.delay,
                                            ),
                                        ] {
                                            if button(ui, id, &label, None, Style::Border, width)
                                                .clicked()
                                            {
                                                c.schedule(ctx, scope, delay);
                                            }
                                        }
                                    });
                                    ui.add_space(3.);
                                    let hint = if c.options.shortcuts && c.listener.is_some() {
                                        format!(
                                            "全局截图    {}    ·    恢复贴图    {}",
                                            c.options.keys[0].label(),
                                            c.options.keys[3].label()
                                        )
                                    } else {
                                        format!(
                                            "{}。跨应用使用可在偏好中启用全局快捷键。",
                                            bindings.named(
                                                settings::bindings::Action::Capture,
                                                "当前窗口截图"
                                            )
                                        )
                                    };
                                    dialog_ui::note(ui, hint);
                                    ui.add_space(5.);
                                    ui.separator();
                                    ui.label(
                                        RichText::new(format!(
                                            "独立贴图    {} / 3",
                                            self.stickers.count()
                                        ))
                                        .font(app_theme::emphasis(ctx, 15.)),
                                    );
                                    ui.horizontal_wrapped(|ui| {
                                        if ui
                                            .add(ActionButton::new(Icon::Paste, "贴出剪贴板图片"))
                                            .clicked()
                                        {
                                            c.escape();
                                            c.pin_clipboard(ctx);
                                        }
                                        if ui
                                            .add_enabled(
                                                self.stickers.count() > 0,
                                                egui::Button::new(if self.stickers.hidden() {
                                                    "全部显示"
                                                } else {
                                                    "全部隐藏"
                                                }),
                                            )
                                            .clicked()
                                        {
                                            self.stickers.toggle_hidden();
                                        }
                                        if ui
                                            .add_enabled(
                                                self.stickers.count() > 0,
                                                egui::Button::new("恢复贴图"),
                                            )
                                            .on_hover_text(
                                                "显示所有贴图，解除锁定与鼠标穿透，恢复不透明",
                                            )
                                            .clicked()
                                        {
                                            self.stickers.recover();
                                        }
                                    });
                                    self.stickers.show_pin_list(ui);
                                    dialog_ui::note(
                                        ui,
                                        "滚轮缩放 · Ctrl + 滚轮调透明度 · R 折叠 · L 锁定 · B 隐藏",
                                    );
                                });
                            }
                            Page::Settings => c.preferences(ui),
                            Page::History => unreachable!(),
                        },
                    );
                }
                if !c.warning.is_empty() {
                    ui.colored_label(colors.error, &c.warning);
                }
                if page == Page::Settings {
                    layout.footer(ui);
                    dialog_ui::right(ui, |ui| {
                        if action(ui, Tone::Primary, "应用", true).clicked() {
                            if let Err(e) = c.apply_settings(ctx, bindings) {
                                c.warning = e.to_string();
                            }
                            self.stickers.auto_read = c.options.pick_text;
                        }
                        if action(ui, Tone::Secondary, "取消", true).clicked() {
                            c.show_page(Page::Start);
                        }
                    });
                }
                tabs.iter().all(|tab| tab.rect.bottom() <= body_top)
            });
        if self.smoke.is_some() && !out.inner {
            self.error = Some("QA capture controls overlap the header".into());
        }
        if out.dismissed || out.cancel_requested {
            c.escape();
        }
    }
}
