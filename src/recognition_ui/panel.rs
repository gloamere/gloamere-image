use super::*;
use egui::{Align, FontId, Frame, Margin, RichText, Stroke, StrokeKind, Ui};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Style {
    Main,
    Border,
    Quiet,
    Active,
}

pub(super) fn button(
    ui: &mut Ui,
    id: &str,
    label: &str,
    icon: Option<Icon>,
    style: Style,
    width: f32,
) -> egui::Response {
    let colors = app_theme::palette(ui.ctx());
    let h = ui.spacing().interact_size.y;
    let (rect, mut res) = ui.allocate_exact_size(Vec2::new(width, h), egui::Sense::click());
    let name = if label.is_empty() {
        icon.map_or("", Icon::label)
    } else {
        label
    };
    res.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), name));
    if ui.is_enabled() {
        res = res.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    let main = style == Style::Main;
    let active = style == Style::Active;
    let has_focus = res.has_focus();
    let over = res.hovered() || has_focus;
    let mut bg = if main {
        colors.accent
    } else if active {
        colors.selected
    } else if style == Style::Border {
        colors.input
    } else {
        Color32::TRANSPARENT
    };
    let mut fg = if main {
        colors.on_accent
    } else if active {
        colors.accent
    } else {
        colors.text
    };
    if !ui.is_enabled() {
        bg = colors.hover;
        fg = colors.disabled;
    } else if main {
        if res.is_pointer_button_down_on() {
            bg = bg.gamma_multiply(0.75);
        } else if over {
            bg = bg.gamma_multiply(0.9);
        }
    } else if res.is_pointer_button_down_on() {
        bg = colors.pressed;
    } else if over {
        bg = colors.hover;
        fg = colors.accent;
    }
    let stroke = if has_focus {
        Stroke::new(1.5, colors.accent)
    } else if style == Style::Border {
        Stroke::new(1., colors.border)
    } else {
        Stroke::NONE
    };
    let painter = ui.painter_at(rect);
    painter.rect(rect, 7., bg, stroke, StrokeKind::Inside);
    let font = if main {
        app_theme::emphasis(ui.ctx(), 14.)
    } else {
        FontId::proportional(13.5)
    };
    let galley = painter.layout_no_wrap(label.to_owned(), font, fg);
    let mut center = rect.center();
    if let Some(icon) = icon {
        let gap = if label.is_empty() { 0. } else { 7. };
        viewer_ui::paint_icon(
            &painter,
            center - Vec2::new((galley.size().x + gap) * 0.5, 0.),
            icon,
            fg,
        );
        center.x += (17. + gap) * 0.5;
    }
    if !label.is_empty() {
        painter.galley(center - galley.size() * 0.5, galley, fg);
    }
    #[cfg(windows)]
    probe_ui::record(
        ui.ctx(),
        format!("reader_{id}"),
        name,
        &res,
        false,
        ui.is_enabled(),
    );
    #[cfg(not(windows))]
    let _ = id;
    res
}

fn note(ui: &mut Ui, label: impl Into<String>) {
    ui.label(
        RichText::new(label)
            .size(13.)
            .color(app_theme::palette(ui.ctx()).muted),
    );
}

impl Reader {
    pub(in crate::app) fn side(&mut self, ui: &mut Ui, disabled: bool) {
        let p = app_theme::palette(ui.ctx());
        let w = ui.available_width();
        let compact = w < 930.;
        let panel = if compact {
            egui::Panel::right("read-compact")
                .exact_size((w * 0.4).clamp(246., 316.))
                .resizable(false)
        } else {
            egui::Panel::right("read-inspector")
                .default_size(354.)
                .min_size(310.)
                .max_size(460.)
                .resizable(true)
        };
        panel
            .frame(
                Frame::NONE
                    .fill(p.panel)
                    .stroke(Stroke::new(1., p.separator))
                    .inner_margin(Margin::symmetric(if compact { 12 } else { 16 }, 12)),
            )
            .show(ui, |ui| {
                if disabled {
                    ui.disable();
                }
                self.contents(ui);
            });
    }

    pub(super) fn contents(&mut self, ui: &mut Ui) {
        let p = app_theme::palette(ui.ctx());
        let full = ui.available_rect_before_wrap();
        let w = full.width();
        let tight = full.height() < 450. || w < 268.;
        let spacing = if tight { 6. } else { 10. };
        ui.spacing_mut().item_spacing = Vec2::splat(spacing);
        ui.spacing_mut().interact_size.y = 30.;
        let tiny = full.height() < 242.;
        if tiny {
            self.small_header(ui);
            if !self.active() || self.region {
                return;
            }
        } else {
            let mut closed = false;
            ui.horizontal(|ui| {
                let (icon, _) = ui.allocate_exact_size(Vec2::new(24., 30.), egui::Sense::hover());
                viewer_ui::paint_icon(ui.painter(), icon.center(), Icon::ReadText, p.accent);
                ui.label(
                    RichText::new("图片识别")
                        .font(app_theme::emphasis(ui.ctx(), 18.))
                        .color(p.text),
                );
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.;
                    closed = button(ui, "close", "", Some(Icon::Close), Style::Quiet, 30.)
                        .on_hover_text("退出识别 · Esc")
                        .clicked();
                    if button(ui, "fold", "", Some(Icon::Fold), Style::Quiet, 30.)
                        .on_hover_text("收起侧栏，留在图上选字")
                        .clicked()
                    {
                        self.collapsed = true;
                    }
                });
            });
            if closed {
                self.close();
                return;
            }
            ui.spacing_mut().interact_size.y = if tight { 32. } else { 36. };
            let codes = self.mode == Some(Mode::Codes);
            let tabs = dialog_ui::segments(
                ui,
                w,
                ["提取文字", "二维码与条码"],
                usize::from(codes),
                [true; 2],
            );
            if tabs[0].clicked() && codes {
                self.switch_tab(Mode::Text);
            }
            if tabs[1].clicked() && !codes {
                self.switch_tab(Mode::Codes);
            }
            let codes = self.mode == Some(Mode::Codes);
            ui.spacing_mut().interact_size.y = 28.;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.;
                let name = if self.bounds.is_none() {
                    "整张图片"
                } else {
                    "选区"
                };
                let stats = if self.busy() || self.error.is_some() {
                    name.to_owned()
                } else if codes {
                    format!(
                        "{} · {} 项",
                        name,
                        self.report.as_ref().map_or(0, |r| r.codes.len())
                    )
                } else {
                    format!("{} · {} 字", name, self.edited.chars().count())
                };
                note(ui, stats);
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if button(
                        ui,
                        "region",
                        "框选",
                        (!tight).then_some(Icon::Region),
                        Style::Border,
                        if tight { 48. } else { 74. },
                    )
                    .on_hover_text("框选识别或复制局部图片 · Shift+X")
                    .clicked()
                    {
                        self.begin_region();
                    }
                    if let Some(mode) = self.mode {
                        let whole = self.bounds.is_some();
                        if button(
                            ui,
                            "retry",
                            if whole { "全图" } else { "" },
                            (!whole).then_some(Icon::Refresh),
                            Style::Quiet,
                            if whole { 46. } else { 30. },
                        )
                        .on_hover_text(if whole {
                            "识别整张图片"
                        } else {
                            "重新识别"
                        })
                        .clicked()
                        {
                            self.request(mode, None);
                        }
                    }
                });
            });
            if self.region {
                return;
            }
        }
        let codes = self.mode == Some(Mode::Codes);
        if self.busy()
            || self.error.is_some()
            || (!codes && !self.has_text())
            || (codes && self.report.as_ref().is_none_or(|r| r.codes.is_empty()))
        {
            self.empty(ui, codes);
            return;
        }
        let short = ui.available_height() < 232.;
        let controls = if codes {
            0.
        } else if short {
            38.
        } else {
            if tight { 112. } else { 134. }
        };
        let hint = if short { 0. } else { 26. };
        let h = (ui.available_height() - controls - hint).max(40.);
        if codes {
            self.code_list(ui, h);
        } else {
            self.editor(ui, h);
        }
        if !short {
            if let Some((msg, _)) = &self.notice {
                ui.add(egui::Label::new(RichText::new(msg).size(13.).color(p.accent)).truncate())
                    .on_hover_text(msg);
            } else if self.report.as_ref().is_some_and(|doc| doc.truncated) {
                ui.colored_label(p.warning, "仅显示部分内容，请分区识别");
            } else if codes {
                note(ui, "点击结果定位，链接不会自动打开");
            } else if self.changed() {
                note(ui, "已校正 · 导出与复制采用当前文字");
            } else if self.selection.is_some() {
                note(ui, "拖选文字后按 Ctrl+C 复制");
            } else if tight {
                note(ui, "图上拖选 · 双击选块");
            } else {
                note(ui, "图上拖选文字，双击选中文字块");
            }
        }
        if !codes {
            self.text_controls(ui, tight, short);
        }
    }

    fn small_header(&mut self, ui: &mut Ui) {
        let codes = self.mode == Some(Mode::Codes);
        ui.spacing_mut().interact_size.y = 28.;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.;
            let tabs = dialog_ui::segments(
                ui,
                (ui.available_width() - 96.).max(88.),
                ["文字", "识码"],
                usize::from(codes),
                [true; 2],
            );
            if tabs[0].clicked() && codes {
                self.switch_tab(Mode::Text);
            }
            if tabs[1].clicked() && !codes {
                self.switch_tab(Mode::Codes);
            }
            if button(ui, "region", "", Some(Icon::Region), Style::Quiet, 28.)
                .on_hover_text("框选 · Shift+X")
                .clicked()
            {
                self.begin_region();
            }
            if button(ui, "fold", "", Some(Icon::Fold), Style::Quiet, 28.)
                .on_hover_text("收起侧栏")
                .clicked()
            {
                self.collapsed = true;
            }
            if button(ui, "close", "", Some(Icon::Close), Style::Quiet, 28.)
                .on_hover_text("退出识别 · Esc")
                .clicked()
            {
                self.close();
            }
        });
    }

    fn empty(&mut self, ui: &mut Ui, codes: bool) {
        let p = app_theme::palette(ui.ctx());
        let rect = ui.available_rect_before_wrap();
        let busy = self.busy();
        ui.add_space(((rect.height() - 130.) * 0.38).max(0.));
        ui.vertical_centered(|ui| {
            if rect.height() >= 140. && busy {
                ui.add(egui::Spinner::new().size(24.).color(p.accent));
            } else if rect.height() >= 140. {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(42.), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 21., p.selected);
                viewer_ui::paint_icon(
                    ui.painter(),
                    r.center(),
                    if codes { Icon::Qr } else { Icon::ReadText },
                    p.accent,
                );
            }
            let (title, detail) = if busy {
                ("正在本机识别", "图片仅在本机处理")
            } else if let Some(error) = &self.error {
                ("识别未完成", error.as_str())
            } else if codes {
                ("没有找到可读的码", "请框选完整的码，保留四周空白")
            } else {
                ("没有找到文字", "试试框选清晰的文字区域")
            };
            ui.label(RichText::new(title).font(app_theme::emphasis(ui.ctx(), 16.)));
            note(ui, detail);
            if busy {
                if button(ui, "cancel", "取消", None, Style::Border, 82.).clicked() {
                    self.close();
                }
            } else if button(
                ui,
                "empty_pick",
                "框选区域",
                Some(Icon::Region),
                Style::Border,
                116.,
            )
            .clicked()
            {
                self.begin_region();
            }
        });
    }

    fn editor(&mut self, ui: &mut Ui, h: f32) {
        use egui::text::{CCursor, CCursorRange, LayoutJob, TextFormat};
        let id = ui.make_persistent_id(("read-text", ui.ctx().viewport_id()));
        if std::mem::take(&mut self.reset_editor) {
            egui::TextEdit::store_state(ui.ctx(), id, Default::default());
        }
        let p = app_theme::palette(ui.ctx());
        let focus = ui.memory(|m| m.has_focus(id));
        let mirror = std::mem::take(&mut self.sync_cursor);
        if mirror {
            let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            let range = self
                .selection
                .as_ref()
                .map(|r| CCursorRange::two(CCursor::new(r.start), CCursor::new(r.end)));
            state.cursor.set_char_range(range);
            egui::TextEdit::store_state(ui.ctx(), id, state);
        }
        let mark = if !focus { self.selection.clone() } else { None };
        let mut layout = |ui: &Ui, buf: &dyn egui::TextBuffer, width: f32| {
            let mut job = LayoutJob::default();
            job.wrap.max_width = width;
            let text = buf.as_str();
            let font = TextFormat {
                font_id: FontId::proportional(15.5),
                line_height: Some(25.),
                color: p.text,
                ..Default::default()
            };
            if let Some(r) = &mark {
                let boundary = |n| text.char_indices().nth(n).map_or(text.len(), |(i, _)| i);
                let (lo, hi) = (boundary(r.start), boundary(r.end));
                job.append(&text[..lo], 0., font.clone());
                job.append(
                    &text[lo..hi],
                    0.,
                    TextFormat {
                        background: p.selected,
                        color: p.accent,
                        ..font.clone()
                    },
                );
                job.append(&text[hi..], 0., font);
            } else {
                job.append(text, 0., font);
            }
            ui.fonts_mut(|f| f.layout_job(job))
        };
        let inner = (h - 24.).max(16.);
        Frame::new()
            .fill(p.input)
            .corner_radius(9)
            .stroke(Stroke::new(1., if focus { p.accent } else { p.border }))
            .inner_margin(11)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("reader-lines")
                    .max_height(inner)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let edit = egui::TextEdit::multiline(&mut self.edited)
                            .id(id)
                            .char_limit(SelectionText::MAX_CHARS)
                            .desired_width(ui.available_width())
                            .desired_rows(1)
                            .min_size(Vec2::new(ui.available_width(), inner))
                            .frame(Frame::NONE)
                            .margin(0.)
                            .layouter(&mut layout)
                            .hint_text("可在此校正文字")
                            .show(ui);
                        #[cfg(windows)]
                        probe_ui::record(
                            ui.ctx(),
                            "reader_editor".into(),
                            "识别文字",
                            &edit.response,
                            false,
                            true,
                        );
                        if edit.response.changed() {
                            self.flow.correct(&self.edited);
                        }
                        if edit.response.has_focus() {
                            self.selection = edit
                                .cursor_range
                                .map(|r| {
                                    let r = r.as_sorted_char_range();
                                    r.start.0..r.end.0
                                })
                                .filter(|r| !r.is_empty());
                            self.floating = false;
                        }
                        if mirror && let Some(r) = &self.selection {
                            let caret = edit
                                .galley
                                .pos_from_cursor(CCursor::new(r.start))
                                .translate(edit.galley_pos.to_vec2());
                            ui.scroll_to_rect(caret, None);
                        }
                    });
            });
    }

    fn text_controls(&mut self, ui: &mut Ui, tight: bool, short: bool) {
        let w = ui.available_width();
        let changed = self.changed();
        let p = app_theme::palette(ui.ctx());
        if !short {
            ui.spacing_mut().interact_size.y = if tight { 30. } else { 34. };
            let types = [Layout::Lines, Layout::Single, Layout::Paragraphs];
            let selected = types.iter().position(|k| self.layout == *k).unwrap_or(0);
            let names = if tight {
                ["保留换行", "去换行", "智能分段"]
            } else {
                ["保留换行", "去除换行", "智能分段"]
            };
            let segments = dialog_ui::segments(ui, w, names, selected, [!changed; 3]);
            for (i, r) in segments.into_iter().enumerate() {
                if r.on_disabled_hover_text("恢复识别原文后可切换排版")
                    .clicked()
                {
                    self.layout = types[i];
                    self.format();
                }
            }
            ui.spacing_mut().interact_size.y = 28.;
            ui.horizontal(|ui| {
                if changed {
                    if button(ui, "reset", "恢复原文", Some(Icon::Undo), Style::Quiet, 98.)
                        .on_hover_text("撤销本次手动校正")
                        .clicked()
                    {
                        self.format();
                    }
                } else {
                    let name = match self.punctuation {
                        Punctuation::Original => "原始标点",
                        Punctuation::English => "英文标点",
                        Punctuation::Chinese => "中文标点",
                    };
                    let choice = button(ui, "punct", name, None, Style::Quiet, 84.);
                    let pos = choice.rect.right_center() - Vec2::new(6., 0.);
                    ui.painter().add(egui::Shape::line(
                        vec![
                            pos - Vec2::new(3., 1.5),
                            pos + Vec2::new(0., 1.5),
                            pos + Vec2::new(3., -1.5),
                        ],
                        Stroke::new(1.4, p.muted),
                    ));
                    egui::Popup::menu(&choice)
                        .align(egui::RectAlign::TOP_START)
                        .width(118.)
                        .show(|ui| {
                            for (kind, label) in [
                                (Punctuation::Original, "原始标点"),
                                (Punctuation::Chinese, "中文标点"),
                                (Punctuation::English, "英文标点"),
                            ] {
                                if ui
                                    .selectable_label(self.punctuation == kind, label)
                                    .clicked()
                                {
                                    self.punctuation = kind;
                                    self.format();
                                    ui.close();
                                }
                            }
                        });
                }
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::selectable(
                                self.reveal,
                                RichText::new("显示文字框").size(13.),
                            )
                            .corner_radius(6),
                        )
                        .clicked()
                    {
                        self.reveal = !self.reveal;
                    }
                });
            });
        }
        ui.spacing_mut().interact_size.y = if tight || short { 32. } else { 38. };
        ui.horizontal(|ui| {
            let export_w = if tight { 42. } else { 94. };
            ui.add_enabled_ui(!self.edited.is_empty(), |ui| {
                let export = button(
                    ui,
                    "export",
                    if tight { "" } else { "导出" },
                    Some(Icon::Export),
                    Style::Border,
                    export_w,
                )
                .on_hover_text("导出为 TXT 或 Markdown");
                egui::Popup::menu(&export)
                    .align(egui::RectAlign::TOP_START)
                    .width(160.)
                    .show(|ui| {
                        for (label, ext) in [("纯文本  .txt", "txt"), ("Markdown  .md", "md")] {
                            if ui.button(label).clicked() {
                                ui.close();
                                self.export(ext);
                            }
                        }
                    });
                if short {
                    let more = button(ui, "format", "", Some(Icon::More), Style::Border, 36.)
                        .on_hover_text("排版和标点");
                    egui::Popup::menu(&more)
                        .align(egui::RectAlign::TOP_START)
                        .width(140.)
                        .show(|ui| {
                            ui.spacing_mut().interact_size.y = 22.;
                            if self.changed() {
                                if ui.button("恢复识别原文").clicked() {
                                    self.format();
                                    ui.close();
                                }
                            } else {
                                for (value, name) in [
                                    (Layout::Lines, "保留换行"),
                                    (Layout::Single, "去除换行"),
                                    (Layout::Paragraphs, "智能分段"),
                                ] {
                                    if ui.selectable_label(self.layout == value, name).clicked() {
                                        self.layout = value;
                                        self.format();
                                        ui.close();
                                    }
                                }
                                ui.separator();
                                for (value, name) in [
                                    (Punctuation::Original, "原始标点"),
                                    (Punctuation::Chinese, "中文标点"),
                                    (Punctuation::English, "英文标点"),
                                ] {
                                    if ui
                                        .selectable_label(self.punctuation == value, name)
                                        .clicked()
                                    {
                                        self.punctuation = value;
                                        self.format();
                                        ui.close();
                                    }
                                }
                            }
                        });
                }
                let selected = self.selection.is_some();
                let title = if selected {
                    "复制选中"
                } else {
                    "复制全部"
                };
                if button(
                    ui,
                    "copy",
                    title,
                    Some(Icon::Copy),
                    Style::Main,
                    ui.available_width(),
                )
                .on_hover_text("复制文字 · Ctrl+C")
                .clicked()
                {
                    self.copy();
                }
            });
        });
    }

    fn code_list(&mut self, ui: &mut Ui, h: f32) {
        let p = app_theme::palette(ui.ctx());
        let Some(doc) = &self.report else {
            return;
        };
        let mut copy = None;
        egui::ScrollArea::vertical()
            .id_salt("reader-codes")
            .max_height(h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (index, item) in doc.codes.iter().enumerate() {
                    let selected = self.code_index == index;
                    let card = Frame::new()
                        .fill(p.input)
                        .inner_margin(12)
                        .corner_radius(9)
                        .stroke(Stroke::new(1., if selected { p.accent } else { p.border }))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(&item.format)
                                        .font(app_theme::emphasis(ui.ctx(), 15.))
                                        .color(p.text),
                                );
                                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                    if button(
                                        ui,
                                        &format!("copy_code_{index}"),
                                        "复制",
                                        Some(Icon::Copy),
                                        Style::Active,
                                        72.,
                                    )
                                    .clicked()
                                    {
                                        copy = Some(item.value.clone());
                                        self.code_index = index;
                                    }
                                });
                            });
                            ui.add(
                                egui::Label::new(RichText::new(&item.value).size(14.5))
                                    .wrap()
                                    .selectable(true),
                            );
                        });
                    if ui.input(|i| {
                        i.pointer.primary_clicked()
                            && i.pointer.interact_pos().is_some_and(|pos| {
                                card.response.rect.intersect(ui.clip_rect()).contains(pos)
                            })
                    }) {
                        self.code_index = index;
                    }
                }
            });
        if let Some(text) = copy {
            self.copy_text(text);
        }
    }
}
