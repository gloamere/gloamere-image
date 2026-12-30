//! Vertical reading follows the existing browser order or the current
//! container's page order. Only the window around the reading position is
//! decoded. Leaving this view does not replace the open image.
use super::*;
use egui::{Key, Ui};
use light_image_tool::{
    Result,
    library::{Bookmark, Store},
    memory::Pixels,
    pipeline,
};
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
enum Part {
    Image,
    Pdf(u32),
    Tiff(usize),
}
#[derive(Clone)]
struct Page {
    path: PathBuf,
    part: Part,
}
impl Page {
    fn number(&self) -> usize {
        match self.part {
            Part::Pdf(page) => page as usize,
            Part::Tiff(index) => index + 1,
            Part::Image => 0,
        }
    }
    fn intent(&self) -> PendingIntent {
        match self.part {
            Part::Image => PendingIntent::Open(self.path.clone()),
            Part::Pdf(page) => PendingIntent::OpenPdfPage(self.path.clone(), page, false),
            Part::Tiff(index) => PendingIntent::OpenTiffPage(self.path.clone(), index),
        }
    }
    fn load(&self, cancel: &Cancellation) -> Result<Arc<Pixels>> {
        let loaded = match self.part {
            Part::Image => pipeline::load(&self.path, cancel)?,
            Part::Pdf(n) => pipeline::load_pdf_page(&self.path, n, false, cancel)?,
            Part::Tiff(n) => pipeline::load_tiff_page(&self.path, n, cancel)?,
        };
        let (w, h) = loaded.pixels.dimensions();
        let scale = (2_800_000. / (w as f64 * h as f64))
            .sqrt()
            .min(2048. / w as f64);
        let image = if scale < 1. {
            let size = |x: u32| (x as f64 * scale).round().max(1.) as u32;
            Arc::new(edit::apply(
                &loaded.pixels,
                &EditOp::Resize {
                    width: size(w),
                    height: size(h),
                },
                cancel,
            )?)
        } else {
            loaded.pixels
        };
        image.prepare_display(cancel)?;
        Ok(image)
    }
}
struct Sheet {
    aspect: f32,
    tiles: Vec<Tile>,
    error: Option<String>,
}
pub(super) struct Strip {
    group: PathBuf,
    db: Option<PathBuf>,
    mark: Option<Bookmark>,
    pages: Vec<Page>,
    cache: BTreeMap<usize, Sheet>,
    task: Option<(usize, tasks::Task<Arc<Pixels>>)>,
    current: usize,
    // Relative offset within the first visible page, invariant to DPI and
    // window changes. Heights above it never displace the reading position.
    fraction: f32,
    width: f32,
    message: String,
    go: bool,
}
const GAP: f32 = 12.;

impl ImageApp {
    pub(super) fn start_strip(&mut self, ctx: &egui::Context) {
        if self.dialog_open() || self.loading || self.work.is_some() {
            return;
        }
        let Some(image) = &self.loaded else {
            self.toast(ctx, "请先打开本地图片、PDF 或 TIFF");
            return;
        };
        let path = image.path.clone();
        let (pages, group, current): (Vec<Page>, _, _) = if let Some(pdf) = image.pdf {
            (
                (1..=pdf.pages)
                    .map(|n| Page {
                        path: path.clone(),
                        part: Part::Pdf(n),
                    })
                    .collect(),
                path,
                (pdf.page - 1) as usize,
            )
        } else if let Some(tiff) = &image.tiff
            && tiff.entries.len() > 1
        {
            (
                (0..tiff.entries.len())
                    .map(|n| Page {
                        path: path.clone(),
                        part: Part::Tiff(n),
                    })
                    .collect(),
                path,
                tiff.selected_index,
            )
        } else {
            let mut pages: Vec<_> = self
                .ai_visible_indices()
                .into_iter()
                .filter_map(|i| self.siblings.get(i).cloned())
                .map(|path| Page {
                    path,
                    part: Part::Image,
                })
                .collect();
            let current = pages
                .iter()
                .position(|p| p.path == path)
                .unwrap_or_else(|| {
                    pages.insert(
                        0,
                        Page {
                            path: path.clone(),
                            part: Part::Image,
                        },
                    );
                    0
                });
            (pages, browsing::directory(&path), current)
        };
        if current >= pages.len() {
            return;
        }
        let db = self
            .settings_path
            .as_ref()
            .map(|path| path.with_file_name("library.sqlite"));
        let group = std::path::absolute(&group).unwrap_or(group);
        let mark = db
            .as_ref()
            .filter(|p| p.exists())
            .and_then(|p| Store::open(p).and_then(|s| s.bookmark(&group)).ok())
            .flatten();
        self.browse.running = false;
        self.loader.cancel_prefetch();
        let mut cache = BTreeMap::new();
        if !self.edited && !self.tiles.is_empty() && self.playback.is_none() {
            let (w, h) = image.pixels.dimensions();
            cache.insert(
                current,
                Sheet {
                    aspect: h as f32 / w as f32,
                    tiles: self.tiles.clone(),
                    error: None,
                },
            );
        }
        self.strip = Some(Strip {
            group,
            db,
            mark,
            pages,
            cache,
            task: None,
            current,
            fraction: 0.,
            width: 88.,
            message: if self.edited {
                "阅读原文件，退出后编辑内容会保留".into()
            } else {
                String::new()
            },
            go: false,
        });
        self.more_open = false;
        egui::Popup::close_all(ctx);
        ctx.request_repaint();
    }
    pub(super) fn strip_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut view) = self.strip.take() else {
            return;
        };
        view.poll(ctx);
        let title = if matches!(view.pages[view.current].part, Part::Image) {
            "连续阅读 · 同目录图片"
        } else {
            "连续阅读 · 文档"
        };
        let outcome = dialog_ui::Dialog::new("vertical-reader", Icon::FitWidth, title, 1260.).show(
            ctx,
            |ui, metrics| {
                view.paint(ui, metrics.body_limit);
                metrics.footer(ui);
                view.controls(ui)
            },
        );
        if view.go {
            self.request_intent(view.pages[view.current].intent(), ctx);
        } else if !outcome.inner && !outcome.dismissed && !outcome.cancel_requested {
            self.strip = Some(view);
        }
    }
}

impl Strip {
    fn poll(&mut self, ctx: &egui::Context) {
        if let Some((index, job)) = &self.task
            && let Some(res) = job.poll(ctx)
        {
            let sheet = match res.and_then(|pix| {
                Ok((
                    pix.height() as f32 / pix.width() as f32,
                    tasks::tiles(ctx, &pix)?,
                ))
            }) {
                Ok((aspect, tiles)) => Sheet {
                    aspect,
                    tiles,
                    error: None,
                },
                Err(e) => Sheet {
                    aspect: 0.55,
                    tiles: vec![],
                    error: Some(e.to_string()),
                },
            };
            self.cache.insert(*index, sheet);
            self.task = None;
        }
        self.cache.retain(|i, _| i.abs_diff(self.current) <= 3);
        if let Some((i, job)) = &self.task {
            if i.abs_diff(self.current) > 3 {
                job.cancel();
            }
            return;
        }
        for delta in [0, 1, -1, 2, 3] {
            let Some(i) = self.current.checked_add_signed(delta) else {
                continue;
            };
            if i >= self.pages.len() || self.cache.contains_key(&i) {
                continue;
            }
            let page = self.pages[i].clone();
            self.task = Some((i, tasks::Task::spawn(ctx, move |t| page.load(t))));
            break;
        }
    }
    fn height(&self, i: usize, width: f32) -> f32 {
        self.cache
            .get(&i)
            .map_or(0.88, |s| s.aspect)
            .mul_add(width, GAP)
            .max(32.)
    }
    fn jump(&mut self, index: usize, fraction: f32) {
        self.current = index.min(self.pages.len() - 1);
        self.fraction = fraction.clamp(0., 1.);
        self.message.clear();
    }
    fn scroll(&mut self, by: f32, width: f32, visible: f32) {
        let mut y = self.fraction * self.height(self.current, width) + by;
        while y < 0. && self.current > 0 {
            self.current -= 1;
            y += self.height(self.current, width);
        }
        while self.current + 1 < self.pages.len() && y >= self.height(self.current, width) {
            y -= self.height(self.current, width);
            self.current += 1;
        }
        let h = self.height(self.current, width);
        let max = if self.current + 1 == self.pages.len() {
            (h - visible).max(0.)
        } else {
            h
        };
        self.fraction = y.clamp(0., max) / h;
    }
    fn save(&mut self, erase: bool) {
        let Some(db) = &self.db else {
            self.message = "当前会话不保留书签".into();
            return;
        };
        let page = &self.pages[self.current];
        let mark = (!erase).then(|| Bookmark {
            path: std::path::absolute(&page.path).unwrap_or(page.path.clone()),
            page: page.number(),
            offset: (self.fraction * 10000.).round() as u16,
        });
        match Store::open(db).and_then(|mut s| s.save_bookmark(&self.group, mark.as_ref())) {
            Ok(()) => {
                self.mark = mark;
                self.message = if erase {
                    "已移除书签"
                } else {
                    "已在本机保存当前位置"
                }
                .into();
            }
            Err(e) => self.message = e.to_string(),
        }
    }
    fn restore(&mut self) {
        let Some(mark) = self.mark.clone() else {
            return;
        };
        if let Some(index) = self.pages.iter().position(|p| {
            p.number() == mark.page
                && std::path::absolute(&p.path).ok().as_ref() == Some(&mark.path)
        }) {
            self.jump(index, mark.offset as f32 / 10000.);
        } else {
            self.message = "书签所指图片已移动，或不在当前列表中".into();
        }
    }
    fn paint(&mut self, ui: &mut Ui, height: f32) {
        let (area, res) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), height),
            egui::Sense::click_and_drag(),
        );
        let before = self.current;
        let mut by = 0.;
        let popup = egui::Popup::is_any_open(ui.ctx());
        if !popup && !ui.ctx().text_edit_focused() {
            ui.input(|i| {
                if i.key_pressed(Key::ArrowLeft) {
                    self.jump(self.current.saturating_sub(1), 0.);
                }
                if i.key_pressed(Key::ArrowRight) {
                    self.jump(self.current + 1, 0.);
                }
                if i.key_pressed(Key::Home) {
                    self.jump(0, 0.);
                }
                if i.key_pressed(Key::End) {
                    self.jump(self.pages.len() - 1, 1.);
                }
                if i.key_pressed(Key::PageUp) {
                    by -= height * 0.88;
                }
                if i.key_pressed(Key::PageDown) || i.key_pressed(Key::Space) {
                    by += height * 0.88;
                }
                if i.key_pressed(Key::ArrowUp) {
                    by -= 68.;
                }
                if i.key_pressed(Key::ArrowDown) {
                    by += 68.;
                }
                if res.hovered() {
                    if i.modifiers.ctrl {
                        self.width = (self.width * i.zoom_delta()).clamp(40., 100.);
                    } else {
                        by -= i.smooth_scroll_delta.y;
                    }
                }
                if res.dragged() {
                    by -= i.pointer.delta().y;
                }
            });
        }
        let width = (area.width() - 26.).max(42.) * self.width / 100.;
        self.scroll(by, width, height);
        if by.abs() > 0.1 {
            self.message.clear();
        }
        if self.current != before {
            ui.ctx().request_repaint();
        }
        let palette = app_theme::palette(ui.ctx());
        let p = ui.painter_at(area);
        p.rect_filled(area, 8., palette.canvas);
        let mut y = area.top() + 6. - self.fraction * self.height(self.current, width);
        for i in self.current..self.pages.len() {
            if y >= area.bottom() {
                break;
            }
            let advance = self.height(i, width);
            let h = advance - GAP;
            let to = Rect::from_min_size(
                Pos2::new(area.center().x - width / 2., y),
                Vec2::new(width, h),
            );
            if let Some(page) = self.cache.get(&i)
                && page.error.is_none()
            {
                let actual_h = page.aspect * width;
                let image = Rect::from_center_size(
                    to.center(),
                    Vec2::new(width, actual_h.min(to.height())),
                );
                for tile in &page.tiles {
                    let rect = tile.destination(image);
                    if rect.intersects(area) {
                        p.image(
                            tile.texture.id(),
                            rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
                            Color32::WHITE,
                        );
                    }
                }
                if res.double_clicked()
                    && res.interact_pointer_pos().is_some_and(|p| to.contains(p))
                {
                    self.current = i;
                    self.go = true;
                }
            } else {
                p.rect_filled(to, 4., palette.panel);
                let text = self
                    .cache
                    .get(&i)
                    .and_then(|p| p.error.as_deref())
                    .unwrap_or("正在读取…");
                let galley = p.layout(
                    text.to_owned(),
                    egui::FontId::proportional(14.),
                    palette.muted,
                    (width - 24.).max(20.),
                );
                p.galley(
                    to.intersect(area).center() - galley.size() / 2.,
                    galley,
                    palette.muted,
                );
            }
            y += advance;
        }
        let track = Rect::from_min_max(
            area.right_top() + Vec2::new(-7., 5.),
            area.right_bottom() - Vec2::new(3., 5.),
        );
        let percent = (self.current as f32 + self.fraction) / self.pages.len() as f32;
        p.rect_filled(track, 2., palette.border);
        let interaction = ui.interact(
            track.expand(4.),
            ui.id().with("reading-scroll"),
            egui::Sense::click_and_drag(),
        );
        let thumb = (track.height() / self.pages.len() as f32).clamp(12., track.height().max(12.));
        p.rect_filled(
            Rect::from_min_size(
                track.min + Vec2::new(0., (track.height() - thumb) * percent),
                Vec2::new(track.width(), thumb),
            ),
            3.,
            palette.accent,
        );
        if (interaction.clicked() || interaction.dragged())
            && let Some(pos) = interaction.interact_pointer_pos()
        {
            let item =
                ((pos.y - track.top()) / track.height()).clamp(0., 1.) * self.pages.len() as f32;
            self.jump(item.floor() as usize, item.fract());
            ui.ctx().request_repaint();
        }
        if !self.message.is_empty() {
            let galley = p.layout(
                self.message.clone(),
                egui::FontId::proportional(13.),
                palette.text,
                (area.width() - 32.).max(40.),
            );
            let start = area.left_top() + Vec2::splat(15.);
            p.rect_filled(
                Rect::from_min_size(start, galley.size()).expand(7.),
                6.,
                palette.popover,
            );
            p.galley(start, galley, palette.text);
        }
    }
    fn controls(&mut self, ui: &mut Ui) -> bool {
        let narrow = ui.available_width() < 576.;
        let mut close = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = if narrow { 4. } else { 9. };
            if ui
                .add_enabled(
                    self.current > 0,
                    CompactAction::new(Icon::Previous, "上一页"),
                )
                .clicked()
            {
                self.jump(self.current.saturating_sub(1), 0.);
            }
            let mut page = self.current + 1;
            if ui
                .add(egui::DragValue::new(&mut page).range(1..=self.pages.len()))
                .changed()
            {
                self.jump(page - 1, 0.);
            }
            if !narrow {
                dialog_ui::note(ui, format!("/ {}", self.pages.len()));
            }
            if ui
                .add_enabled(
                    self.current + 1 < self.pages.len(),
                    CompactAction::new(Icon::Next, "下一页"),
                )
                .clicked()
            {
                self.jump(self.current + 1, 0.);
            }
            if !narrow {
                ui.spacing_mut().slider_width = 100.;
                controls::slider(
                    ui,
                    egui::Slider::new(&mut self.width, 40.0..=100.)
                        .integer()
                        .suffix("%"),
                )
                .on_hover_text("页面宽度");
            }
            ui.menu_button("书签", |ui| {
                if ui.button("记住当前位置").clicked() {
                    self.save(false);
                    ui.close();
                }
                if ui
                    .add_enabled(self.mark.is_some(), egui::Button::new("回到书签"))
                    .clicked()
                {
                    self.restore();
                    ui.close();
                }
                if ui
                    .add_enabled(self.mark.is_some(), egui::Button::new("移除书签"))
                    .clicked()
                {
                    self.save(true);
                    ui.close();
                }
            });
            if ui.available_width() > 390. {
                let name = self.pages[self.current]
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                dialog_ui::note(
                    ui,
                    dialog_ui::short_path(ui, &name, ui.available_width() - 255.),
                );
            }
            dialog_ui::right(ui, |ui| {
                if dialog_ui::action(
                    ui,
                    dialog_ui::Tone::Primary,
                    if narrow { "打开" } else { "打开当前页" },
                    true,
                )
                .clicked()
                {
                    self.go = true;
                }
                if !narrow {
                    close =
                        dialog_ui::action(ui, dialog_ui::Tone::Secondary, "返回", true).clicked();
                }
            });
        });
        close
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn variable_heights_round_trip_across_page_boundaries_and_bookmark() {
        let root = tempfile::tempdir().unwrap();
        let mut strip = Strip {
            group: root.path().to_owned(),
            db: Some(root.path().join("reader.sqlite")),
            mark: None,
            pages: (0..6)
                .map(|n| Page {
                    path: root.path().join(format!("{n}.jpg")),
                    part: Part::Image,
                })
                .collect(),
            cache: (0..6)
                .map(|i| {
                    (
                        i,
                        Sheet {
                            aspect: 1. + i as f32,
                            tiles: Vec::new(),
                            error: None,
                        },
                    )
                })
                .collect(),
            task: None,
            current: 0,
            fraction: 0.,
            width: 100.,
            message: String::new(),
            go: false,
        };
        strip.scroll(318., 100., 90.);
        assert_eq!(strip.current, 1);
        strip.save(false);
        assert!(strip.mark.is_some());
        strip.scroll(622., 100., 90.);
        assert_eq!(strip.current, 3);
        strip.restore();
        assert_eq!(strip.current, 1);
        strip.scroll(-318., 100., 90.);
        assert_eq!(strip.current, 0);
        assert!(strip.fraction < 0.0002);
        strip.scroll(8000., 100., 90.);
        assert_eq!(strip.current, 5);
        strip.save(true);
        assert!(strip.mark.is_none());
    }
}
