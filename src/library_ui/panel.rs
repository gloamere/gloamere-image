use super::*;
use egui::{RichText, Sense, Stroke};
use std::collections::{HashSet, VecDeque};

#[derive(Default)]
pub(super) struct Thumbnails {
    textures: VecDeque<(PathBuf, Option<egui::TextureHandle>)>,
    loading: Option<(PathBuf, Task<image::RgbaImage>)>,
}
impl Thumbnails {
    fn paint(&mut self, ui: &mut Ui, path: &Path) {
        let p = app_theme::palette(ui.ctx());
        let (area, _) = ui.allocate_exact_size(Vec2::splat(42.), Sense::hover());
        if !ui.is_rect_visible(area) {
            return;
        }
        ui.painter().rect_filled(area, 6., p.hover);
        if let Some((path, task)) = &self.loading
            && let Some(reply) = task.poll(ui.ctx())
        {
            let texture = reply.ok().map(|img| {
                ui.ctx().load_texture(
                    "library-thumbnail",
                    egui::ColorImage::from_rgba_unmultiplied(
                        [img.width() as usize, img.height() as usize],
                        img.as_raw(),
                    ),
                    egui::TextureOptions::LINEAR,
                )
            });
            self.textures.push_front((path.clone(), texture));
            self.textures.truncate(36);
            self.loading = None;
            ui.ctx().request_repaint();
        }
        if let Some((_, item)) = self.textures.iter().find(|(k, _)| k == path) {
            if let Some(tex) = item {
                let size = tex.size_vec2();
                let rect =
                    Rect::from_center_size(area.center(), size * (40. / size.max_elem().max(1.)));
                ui.painter().image(
                    tex.id(),
                    rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
                    Color32::WHITE,
                );
            }
        } else if self.loading.is_none() {
            let src = path.to_owned();
            self.loading = Some((
                src.clone(),
                Task::spawn(ui.ctx(), move |t| browsing::thumbnail(&src, t)),
            ));
        }
    }
}
const COLORS: [(&str, Color32); 7] = [
    ("无色", Color32::TRANSPARENT),
    ("红色", Color32::from_rgb(211, 74, 80)),
    ("橙色", Color32::from_rgb(223, 138, 48)),
    ("黄色", Color32::from_rgb(215, 181, 47)),
    ("绿色", Color32::from_rgb(43, 148, 109)),
    ("蓝色", Color32::from_rgb(72, 126, 209)),
    ("紫色", Color32::from_rgb(147, 96, 196)),
];
fn caption(ui: &mut Ui, path: &Path, w: f32, highlight: bool) -> egui::Response {
    let p = app_theme::palette(ui.ctx());
    let name = file_name(path);
    let width = w.max(36.);
    let text = dialog_ui::short_path(ui, &name, width);
    ui.add_sized(
        [width, 30.],
        egui::Button::new(RichText::new(text).color(if highlight { p.accent } else { p.text }))
            .frame(false)
            .truncate(),
    )
    .on_hover_text(path.display().to_string())
}
fn compact_path(ui: &mut Ui, path: &Path) {
    let line = path.display().to_string();
    note(ui, dialog_ui::short_path(ui, &line, ui.available_width())).on_hover_text(line);
}
fn color_row(ui: &mut Ui, value: &mut u8, allow_all: bool) {
    ui.allocate_ui_with_layout(
        Vec2::new(169., 28.),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 3.;
            filter_color(ui, value, allow_all);
        },
    );
}
fn filter_color(ui: &mut Ui, value: &mut u8, allow_all: bool) {
    for (i, (name, swatch)) in COLORS.iter().copied().enumerate() {
        let selected = *value as usize == i;
        let p = app_theme::palette(ui.ctx());
        let (rect, res) = ui.allocate_exact_size(Vec2::new(21., 26.), Sense::click());
        let point = rect.center();
        if i > 0 {
            ui.painter().circle_filled(point, 6.5, swatch);
        } else {
            ui.painter()
                .circle_stroke(point, 6.5, Stroke::new(1., p.muted));
            ui.painter().line_segment(
                [point + Vec2::new(-4., 4.), point + Vec2::new(4., -4.)],
                Stroke::new(1., p.muted),
            );
        }
        if res.hovered() || selected || res.has_focus() {
            ui.painter().circle_stroke(
                point,
                9.,
                Stroke::new(1.5, if selected { p.accent } else { p.icon }),
            );
        }
        let name = if allow_all && i == 0 {
            "所有颜色"
        } else {
            name
        };
        res.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::RadioButton,
                ui.is_enabled(),
                selected,
                name,
            )
        });
        if res
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(name)
            .clicked()
        {
            *value = i as u8;
        }
    }
}
fn rating(ui: &mut Ui, r: &mut u8) {
    let palette = app_theme::palette(ui.ctx());
    for i in 1..=5 {
        let (rect, res) = ui.allocate_exact_size(Vec2::new(22., 27.), Sense::click());
        let color = if res.hovered() || res.has_focus() || *r >= i {
            palette.accent
        } else {
            palette.muted
        };
        let points: Vec<_> = (0..10)
            .map(|j| {
                rect.center()
                    + Vec2::angled((j as f32 / 5. - 0.5) * std::f32::consts::PI)
                        * if j % 2 == 0 { 9. } else { 4.7 }
            })
            .collect();
        if *r >= i {
            for idx in 0..10 {
                ui.painter().add(egui::Shape::convex_polygon(
                    vec![rect.center(), points[idx], points[(idx + 1) % 10]],
                    color,
                    Stroke::new(0.5, color),
                ));
            }
        }
        ui.painter()
            .add(egui::Shape::closed_line(points, Stroke::new(1.2, color)));
        let label = if *r == i {
            "取消评分".into()
        } else {
            format!("{i} 星")
        };
        res.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::RadioButton,
                ui.is_enabled(),
                *r == i,
                &label,
            )
        });
        if res
            .on_hover_text(label)
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            *r = if *r == i { 0 } else { i };
        }
    }
}
fn choose_folder(current: Option<&Path>) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new();
    if let Some(folder) = current {
        dialog = dialog.set_directory(folder);
    }
    dialog.pick_folder()
}
fn empty(ui: &mut Ui, text: &str) {
    ui.add_space(if ui.ctx().viewport_rect().height() < 425. {
        2.
    } else {
        24.
    });
    ui.vertical_centered(|ui| {
        note(ui, text);
    });
    ui.add_space(if ui.ctx().viewport_rect().height() < 425. {
        2.
    } else {
        24.
    });
}
fn filter_records<'a>(items: &'a [Record], state: &Panel) -> Vec<&'a Record> {
    let recent = state.section == 1;
    let mut parents = HashSet::new();
    let query = state.filter.trim().to_lowercase();
    items
        .iter()
        .filter(|item| {
            let label = item.label;
            let include = if recent {
                item.recent
            } else {
                label.marked()
                    && (!state.starred || label.favorite)
                    && label.rating >= state.min_rating
                    && (state.color == 0 || label.color == state.color)
            };
            include
                && item.path.to_string_lossy().to_lowercase().contains(&query)
                && (!recent || !state.folders || parents.insert(item.path.parent()))
        })
        .collect()
}

impl Panel {
    pub(super) fn content(&mut self, ui: &mut Ui, metrics: dialog_ui::Metrics) {
        let small = ui.available_width() < 485.;
        let selected = dialog_ui::segments(
            ui,
            ui.available_width(),
            if small {
                ["标记", "最近", "查重", "恢复"]
            } else {
                ["收藏与标记", "最近浏览", "图片查重", "移动与恢复"]
            },
            self.section,
            [true; 4],
        );
        for (i, res) in selected.into_iter().enumerate() {
            if res.clicked() {
                self.section = i;
                self.info("");
                self.confirm = None;
                self.after_recycle = None;
            }
        }
        ui.add_space(if small { 4. } else { 10. });
        if self.confirm.is_some() {
            self.confirmation(ui);
            return;
        }
        let list_height = (metrics.body_limit - if small { 246. } else { 202. }).clamp(122., 350.);
        match self.section {
            0 | 1 => self.records(ui, list_height),
            2 => self.pairs(ui, list_height),
            _ => self.moves(ui, list_height),
        }
    }
    pub(super) fn footer(&mut self, ui: &mut Ui) -> bool {
        let busy = self.job.is_some();
        let n = self.progress[1].load(Ordering::Relaxed);
        if self.failure {
            ui.colored_label(app_theme::palette(ui.ctx()).error, &self.message);
        } else if !self.message.is_empty() {
            let msg = if busy && self.section == 2 && n > 0 {
                format!(
                    "{}   {} / {n}",
                    self.message,
                    self.progress[0].load(Ordering::Relaxed)
                )
            } else {
                self.message.clone()
            };
            note(ui, msg);
        }
        dialog_ui::right(ui, |ui| {
            let label = if busy {
                "取消任务"
            } else if self.confirm.is_some() {
                "取消"
            } else {
                "完成"
            };
            action(
                ui,
                if busy || self.confirm.is_some() {
                    Tone::Secondary
                } else {
                    Tone::Primary
                },
                label,
                true,
            )
            .clicked()
        })
    }
    fn current_label(&mut self, ui: &mut Ui) {
        let Some(path) = self.current.clone() else {
            note(ui, "打开本地图片后，可收藏或添加评分和颜色标记。");
            return;
        };
        let initial = self
            .catalog
            .items
            .iter()
            .find(|x| x.path == path)
            .map(|x| x.label)
            .unwrap_or_default();
        let mut label = initial;
        let p = app_theme::palette(ui.ctx());
        egui::Frame::new()
            .fill(p.panel)
            .inner_margin(12)
            .corner_radius(10)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    self.thumbnails.paint(ui, &path);
                    ui.vertical(|ui| {
                        dialog_ui::field_label(ui, "当前图片");
                        compact_path(ui, &path);
                    });
                });
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.;
                    if action(
                        ui,
                        if label.favorite {
                            Tone::Primary
                        } else {
                            Tone::Secondary
                        },
                        if label.favorite {
                            "已收藏"
                        } else {
                            "收藏"
                        },
                        self.db.is_some(),
                    )
                    .on_hover_text("收藏或取消收藏")
                    .clicked()
                    {
                        label.favorite = !label.favorite;
                    }
                    ui.add_space(8.);
                    ui.allocate_ui_with_layout(
                        Vec2::new(130., 28.),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| rating(ui, &mut label.rating),
                    );
                    ui.add_space(8.);
                    color_row(ui, &mut label.color, false);
                    if label.marked() && ui.small_button("清除标记").clicked() {
                        label = Label::default();
                    }
                });
            });
        if label != initial {
            self.update("已保存标记", |s| s.set(&path, label));
        }
    }
    fn records(&mut self, ui: &mut Ui, height: f32) {
        let recent = self.section == 1;
        if !recent {
            self.current_label(ui);
        } else {
            let mut enabled = self.catalog.track;
            ui.horizontal_wrapped(|ui| {
                if ui
                    .checkbox(&mut enabled, "在本机保留最近 100 张图片")
                    .changed()
                {
                    self.update(
                        if enabled {
                            "将从下次打开图片开始记录"
                        } else {
                            "已停止记录，旧记录仍可清除"
                        },
                        |s| s.set_tracking(enabled),
                    );
                }
                if action(
                    ui,
                    Tone::Secondary,
                    "清除记录",
                    self.catalog.items.iter().any(|x| x.recent),
                )
                .clicked()
                {
                    self.confirm = Some(Confirm::Clear);
                }
                if action(
                    ui,
                    Tone::Secondary,
                    "清除阅读书签",
                    self.db.as_ref().is_some_and(|p| p.exists()),
                )
                .clicked()
                {
                    self.confirm = Some(Confirm::ClearMarks);
                }
            });
        }
        ui.add_space(5.);
        let narrow = ui.available_width() < 620.;
        ui.horizontal_wrapped(|ui| {
            let width = (ui.available_width() - 24.).clamp(110., if narrow { 154. } else { 208. });
            ui.add(
                dialog_ui::text_field(ui, &mut self.filter, width)
                    .hint_text("搜索文件名或路径")
                    .char_limit(180),
            );
            if recent {
                dialog_ui::choices(ui, 180., ["图片", "文件夹"], &mut self.folders);
            } else {
                ui.checkbox(&mut self.starred, "只看收藏");
                egui::ComboBox::from_id_salt("rating")
                    .width(100.)
                    .selected_text(if self.min_rating == 0 {
                        "全部评分".to_owned()
                    } else {
                        format!("至少 {} 星", self.min_rating)
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.min_rating, 0, "全部评分");
                        for v in 1..=5 {
                            ui.selectable_value(&mut self.min_rating, v, format!("至少 {v} 星"));
                        }
                    });
                if !narrow {
                    color_row(ui, &mut self.color, true);
                }
            }
        });
        if !recent && narrow {
            ui.horizontal(|ui| {
                note(ui, "筛选颜色");
                color_row(ui, &mut self.color, true);
            });
        }
        let items = filter_records(&self.catalog.items, self);
        if items.is_empty() {
            empty(
                ui,
                if recent {
                    "当前没有匹配的最近记录"
                } else if self.catalog.items.iter().any(|x| x.label.marked()) {
                    "没有匹配的图片"
                } else {
                    "先收藏当前图片，或点击星星评分"
                },
            );
            return;
        }
        ui.add_space(4.);
        let mut remove = None;
        egui::ScrollArea::vertical()
            .id_salt(("library-list", self.section))
            .max_height(height)
            .auto_shrink([false, true])
            .show_rows(ui, 46., items.len(), |ui, rows| {
                for i in rows {
                    let record = items[i];
                    ui.push_id(i, |ui| {
                        ui.horizontal(|ui| {
                            ui.set_height(46.);
                            self.thumbnails.paint(ui, &record.path);
                            let folder = recent && self.folders;
                            let path = if folder {
                                record.path.parent().unwrap_or(&record.path)
                            } else {
                                &record.path
                            };
                            let w = ui.available_width();
                            let small = w < 405.;
                            let clicked = caption(
                                ui,
                                path,
                                w - if small { 87. } else { 210. },
                                record.label.favorite,
                            )
                            .clicked();
                            if !small {
                                let label = record.label;
                                let text = if folder {
                                    "上次浏览".to_owned()
                                } else {
                                    format!(
                                        "{}  {}  {}",
                                        if label.favorite { "收藏" } else { "" },
                                        if label.rating == 0 {
                                            String::new()
                                        } else {
                                            format!("{} 星", label.rating)
                                        },
                                        COLORS[label.color as usize].0
                                    )
                                };
                                note(ui, text);
                            }
                            dialog_ui::right(ui, |ui| {
                                if !recent && !small && ui.small_button("取消标记").clicked() {
                                    remove = Some(record.path.clone());
                                }
                                if clicked
                                    || ui
                                        .button(if folder { "继续浏览" } else { "打开" })
                                        .clicked()
                                {
                                    self.open = Some(PendingIntent::Open(record.path.clone()));
                                }
                            });
                        })
                    });
                }
            });
        if let Some(path) = remove {
            self.update("已取消标记，图片仍在原处", |s| {
                s.set(&path, Label::default())
            });
        }
    }
    fn pairs(&mut self, ui: &mut Ui, height: f32) {
        if let Some(folder) = &self.folder {
            compact_path(ui, folder);
        }
        ui.horizontal_wrapped(|ui| {
            if action(ui, Tone::Secondary, "选择文件夹", true).clicked()
                && let Some(dir) = choose_folder(self.folder.as_deref())
            {
                self.folder = Some(dir);
                self.matches = None;
            }
            if ui.checkbox(&mut self.near, "包含视觉相似图").changed() {
                self.matches = None;
            }
            if action(ui, Tone::Primary, "开始查重", self.folder.is_some()).clicked() {
                self.scan(ui.ctx());
            }
        });
        note(
            ui,
            "仅扫描当前层级，最多 2000 张。视觉相似只供参考，可打开两张图核对细节。",
        );
        let Some(matches) = &self.matches else {
            return;
        };
        if matches.pairs.is_empty() {
            empty(ui, "未找到重复图片");
            return;
        }
        let mut compare = None;
        egui::ScrollArea::vertical()
            .id_salt("library-pairs")
            .max_height(height)
            .show_rows(ui, 46., matches.pairs.len(), |ui, rows| {
                for i in rows {
                    let pair = &matches.pairs[i];
                    ui.push_id(i, |ui| {
                        ui.horizontal(|ui| {
                            ui.set_height(46.);
                            let width = ui.available_width();
                            let small = width < 460.;
                            let w = (width - if small { 146. } else { 274. }) / 2.;
                            for path in [&pair.a, &pair.b] {
                                if !small {
                                    self.thumbnails.paint(ui, path);
                                }
                                if caption(ui, path, w, false).clicked() {
                                    self.open = Some(PendingIntent::Open(path.clone()));
                                }
                            }
                            note(
                                ui,
                                if pair.exact {
                                    "完全相同"
                                } else {
                                    "视觉相似"
                                },
                            );
                            if ui.button("对比").clicked() {
                                compare = Some((pair.a.clone(), pair.b.clone()));
                            }
                        })
                    });
                }
            });
        if let Some((a, b)) = compare {
            self.compare(ui.ctx(), a, b);
        }
    }
    fn moves(&mut self, ui: &mut Ui, height: f32) {
        let enabled = self.can_move && self.current.is_some() && self.db.is_some();
        if let Some(path) = &self.current {
            compact_path(ui, path);
        }
        ui.horizontal_wrapped(|ui| {
            if action(ui, Tone::Secondary, "移至文件夹…", enabled).clicked()
                && let Some(dir) = choose_folder(self.current.as_deref().and_then(Path::parent))
            {
                self.plan(Some(dir));
            }
            if action(ui, Tone::Secondary, "移入本地回收目录", enabled).clicked() {
                self.plan(None);
            }
        });
        note(
            ui,
            "只支持同一磁盘。回收目录位于原文件夹内，文件长期保留并占用磁盘空间。",
        );
        ui.add_space(8.);
        dialog_ui::field_label(ui, "最近移动");
        if self.catalog.moves.is_empty() {
            empty(ui, "移动原件后，可在这里撤销或恢复");
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("library-moves")
            .max_height(height)
            .show_rows(ui, 46., self.catalog.moves.len(), |ui, rows| {
                for i in rows {
                    let entry = &self.catalog.moves[i];
                    ui.push_id(i, |ui| {
                        ui.horizontal(|ui| {
                            ui.set_height(46.);
                            let text = entry.origin.display().to_string();
                            note(
                                ui,
                                dialog_ui::short_path(
                                    ui,
                                    &text,
                                    (ui.available_width() - 148.).max(66.),
                                ),
                            )
                            .on_hover_text(format!(
                                "{}\n→ {}",
                                entry.origin.display(),
                                entry.target.display()
                            ));
                            dialog_ui::right(ui, |ui| {
                                if ui.small_button("移除记录").clicked() {
                                    self.confirm = Some(Confirm::Forget(entry.clone()));
                                }
                                if ui
                                    .add_enabled(
                                        self.can_move,
                                        egui::Button::new(if entry.recycled {
                                            "恢复"
                                        } else {
                                            "撤销"
                                        }),
                                    )
                                    .clicked()
                                {
                                    self.confirm = Some(Confirm::Move(entry.clone(), true));
                                }
                            });
                        })
                    });
                }
            });
    }
    fn confirmation(&mut self, ui: &mut Ui) {
        let (title, description, label) = match self.confirm.as_ref().unwrap() {
            Confirm::ClearMarks => (
                "清除所有阅读书签？",
                "仅清除连续阅读中手工保存的位置。",
                "清除书签",
            ),
            Confirm::Clear => (
                "清除所有最近浏览记录？",
                "收藏、评分和磁盘文件均会保留。",
                "清除记录",
            ),
            Confirm::Forget(_) => (
                "移除这条移动记录？",
                "文件留在当前位置。移除后只能通过资源管理器手工恢复。",
                "移除记录",
            ),
            Confirm::Move(_, true) => (
                "恢复到原始位置？",
                "恢复前会核对文件内容。如果原位置有同名文件，操作将停止。",
                "确认恢复",
            ),
            Confirm::Move(e, false) if e.recycled => (
                "将原件移入本地回收目录？",
                "文件将移入原文件夹下的 .gloamere-recycle。可从图片库恢复，磁盘空间仍会占用。",
                "确认移入",
            ),
            Confirm::Move(_, false) => (
                "移动原文件？",
                "目标位置有同名文件时将停止，可在移动记录里撤销。",
                "确认移动",
            ),
        };
        ui.label(RichText::new(title).font(app_theme::emphasis(ui.ctx(), 17.)));
        note(ui, description);
        if let Some(next) = &self.after_recycle {
            note(ui, format!("完成后自动打开 {}", file_name(next)));
        }
        if let Some(Confirm::Move(item, _) | Confirm::Forget(item)) = &self.confirm {
            ui.add_space(6.);
            dialog_ui::field_label(ui, "原始路径");
            compact_path(ui, &item.origin);
            dialog_ui::field_label(ui, "移动位置");
            compact_path(ui, &item.target);
        }
        ui.add_space(8.);
        if action(
            ui,
            if matches!(self.confirm, Some(Confirm::Move(_, true))) {
                Tone::Primary
            } else {
                Tone::Danger
            },
            label,
            true,
        )
        .clicked()
        {
            self.execute(ui.ctx());
        }
    }
}
