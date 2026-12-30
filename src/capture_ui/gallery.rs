//! Keep a small, session-only thumbnail cache for visible history rows.
use super::*;
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct Gallery {
    pub(super) editing: Option<i64>,
    items: VecDeque<(i64, Option<egui::TextureHandle>)>,
    loading: Option<(i64, Task<image::RgbaImage>)>,
}
pub(super) enum Action {
    Edit(bool),
    Delete,
    Confirm,
    Cancel,
    Use(Finish),
}

impl Gallery {
    pub(super) fn ready(&self) -> usize {
        self.items
            .iter()
            .filter(|(_, texture)| texture.is_some())
            .count()
    }

    pub(super) fn busy(&self) -> bool {
        self.loading.is_some()
    }

    pub(super) fn retain(&mut self, entries: &[history::Entry]) {
        let keep = |id: i64| entries.iter().any(|e| e.id == id);
        self.editing = self.editing.filter(|id| keep(*id));
        self.items.retain(|(id, _)| keep(*id));
        if self.loading.as_ref().is_some_and(|(id, _)| !keep(*id)) {
            self.loading = None;
        }
    }

    pub(super) fn poll(&mut self, ctx: &egui::Context) {
        if let Some((id, task)) = &self.loading
            && let Some(reply) = task.poll(ctx)
        {
            let texture = reply.ok().map(|img| {
                ctx.load_texture(
                    "capture-thumbnail",
                    egui::ColorImage::from_rgba_unmultiplied(
                        [img.width() as usize, img.height() as usize],
                        img.as_raw(),
                    ),
                    egui::TextureOptions::LINEAR,
                )
            });
            self.items.push_front((*id, texture));
            self.items.truncate(20);
            self.loading = None;
            ctx.request_repaint();
        }
    }

    fn image(&mut self, ui: &mut Ui, path: &std::path::Path, id: i64, size: Vec2) -> bool {
        let (tile, response) = ui.allocate_exact_size(size, egui::Sense::click());
        if !ui.is_rect_visible(tile) {
            return false;
        }
        let p = app_theme::palette(ui.ctx());
        ui.painter().rect_filled(tile, 7., p.canvas);
        if let Some((_, item)) = self.items.iter().find(|(key, _)| *key == id) {
            if let Some(tex) = item {
                let ratio = tile.shrink(3.).size() / tex.size_vec2();
                let rect =
                    Rect::from_center_size(tile.center(), tex.size_vec2() * ratio.min_elem());
                ui.painter().image(
                    tex.id(),
                    rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
                    Color32::WHITE,
                );
            } else {
                ui.painter().text(
                    tile.center(),
                    egui::Align2::CENTER_CENTER,
                    "无预览",
                    egui::FontId::proportional(12.),
                    p.muted,
                );
            }
        } else if self.loading.is_none() {
            let source = path.to_owned();
            self.loading = Some((
                id,
                Task::spawn(ui.ctx(), move |t| history::thumbnail(&source, id, t)),
            ));
        }
        ui.painter().rect_stroke(
            tile,
            7.,
            egui::Stroke::new(
                1.,
                if response.hovered() {
                    p.accent
                } else {
                    p.border
                },
            ),
            egui::StrokeKind::Inside,
        );
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("打开这张截图")
            .clicked()
    }

    pub(super) fn row(
        &mut self,
        ui: &mut Ui,
        db: &std::path::Path,
        entry: &mut history::Entry,
        removing: bool,
    ) -> Option<Action> {
        let mut choice = None;
        let compact = ui.available_width() < 397.;
        let info = format!("{}    ·    {}", entry.time, file_size(entry.bytes));
        ui.push_id(entry.id, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8., 5.);
            ui.spacing_mut().interact_size.y = 29.;
            ui.horizontal(|ui| {
                if self.image(
                    ui,
                    db,
                    entry.id,
                    Vec2::new(if compact { 72. } else { 104. }, 64.),
                ) {
                    choice = Some(Action::Use(Finish::Open));
                }
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        let width = (ui.available_width() - 70.).max(72.);
                        let name = ui
                            .add_sized(
                                [width, 29.],
                                egui::TextEdit::singleline(&mut entry.name)
                                    .font(egui::FontId::proportional(14.))
                                    .char_limit(120)
                                    .hint_text("截图名称")
                                    .frame(egui::Frame::NONE)
                                    .clip_text(true),
                            )
                            .on_hover_text("点击修改名称，按 Enter 保存");
                        if name.has_focus() {
                            self.editing = Some(entry.id);
                        } else if name.lost_focus() {
                            self.editing = None;
                            if choice.is_none() {
                                choice = Some(Action::Edit(entry.favorite));
                            }
                        }
                        if button(
                            ui,
                            "favorite",
                            if entry.favorite {
                                "已收藏"
                            } else {
                                "收藏"
                            },
                            None,
                            if entry.favorite {
                                Style::Active
                            } else {
                                Style::Quiet
                            },
                            62.,
                        )
                        .clicked()
                        {
                            choice = Some(Action::Edit(!entry.favorite));
                        }
                    });
                    if removing {
                        ui.horizontal_wrapped(|ui| {
                            if action(ui, Tone::Danger, "确认删除", true).clicked() {
                                choice = Some(Action::Confirm);
                            }
                            if action(ui, Tone::Secondary, "取消", true).clicked() {
                                choice = Some(Action::Cancel);
                            }
                        });
                        return;
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.;
                        let width = (ui.available_width() - 122.).max(28.);
                        let short = entry.time.get(5..16).unwrap_or(&entry.time);
                        let caption = if width > 202. { info.as_str() } else { short };
                        let muted = app_theme::palette(ui.ctx()).muted;
                        ui.allocate_ui_with_layout(
                            Vec2::new(width, 29.),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(caption).size(12.5).color(muted),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(&info);
                                ui.allocate_space(Vec2::new(ui.available_width(), 0.));
                            },
                        );
                        for (id, icon, hint) in [
                            ("copy", Icon::Copy, "复制截图"),
                            ("pin", Icon::Pin, "贴到桌面"),
                            ("save", Icon::Export, "另存图片副本"),
                            ("remove", Icon::Close, "从历史中移除"),
                        ] {
                            if button(ui, id, "", Some(icon), Style::Quiet, 28.)
                                .on_hover_text(hint)
                                .clicked()
                            {
                                choice = match id {
                                    "copy" => Some(Action::Use(Finish::Copy)),
                                    "pin" => Some(Action::Use(Finish::Pin(None))),
                                    "save" => tasks::capture_destination("截图", true)
                                        .map(|p| Action::Use(Finish::Save(p))),
                                    _ => Some(Action::Delete),
                                };
                            }
                        }
                    });
                });
            });
        });
        choice
    }
}
fn file_size(bytes: usize) -> String {
    if bytes < 1024 * 1024 {
        format!("{} KiB", bytes.div_ceil(1024))
    } else {
        format!("{:.1} MiB", bytes as f64 / 1048576.)
    }
}
