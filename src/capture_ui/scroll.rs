use super::*;
use crate::app::controls::{Style, button};

struct Sample {
    roll: Roll,
    movement: Match,
    preview: Option<egui::ColorImage>,
}

fn thumbnail(source: &Pixels) -> egui::ColorImage {
    let ratio = (420. / source.width() as f32)
        .min(310. / source.height() as f32)
        .min(1.);
    let fit = |n: u32| (n as f32 * ratio).round().max(1.) as u32;
    let img = image::imageops::thumbnail(&**source, fit(source.width()), fit(source.height()));
    egui::ColorImage::from_rgba_unmultiplied(
        [img.width() as usize, img.height() as usize],
        img.as_raw(),
    )
}

fn align(
    last: Option<Roll>,
    next: Arc<Pixels>,
    horizontal: bool,
    token: &Cancellation,
) -> Result<Sample> {
    let (roll, movement) = match last {
        Some(mut roll) => {
            let movement = roll.add(next, token)?;
            (roll, movement)
        }
        None => (Roll::new(next, horizontal), Match::Advance(0)),
    };
    token.check()?;
    let preview = matches!(movement, Match::Advance(_)).then(|| thumbnail(&roll.output));
    token.check()?;
    Ok(Sample {
        roll,
        movement,
        preview,
    })
}

use light_image_tool::capture::stitch::{Match, Roll};

pub(super) struct Scroll {
    bounds: Bounds,
    monitor: Bounds,
    title: String,
    excluded: Option<bool>,
    sampling: Option<Task<Sample>>,
    discard: bool,
    previous: Option<(Roll, egui::TextureHandle)>,
    next: Instant,
    data: Option<Roll>,
    preview: Option<egui::TextureHandle>,
    horizontal: bool,
    automatic: bool,
    paused: bool,
    idle: u8,
    target: Option<usize>,
    note: String,
    task: Option<Task<Done>>,
    history: Option<(PathBuf, u32)>,
}
impl Scroll {
    pub(super) fn new(bounds: Bounds, monitor: Bounds, history: Option<(PathBuf, u32)>) -> Self {
        Self {
            bounds,
            monitor,
            title: format!("长截图 · gloamere-image · {}", std::process::id()),
            excluded: None,
            sampling: None,
            discard: false,
            previous: None,
            next: Instant::now() + Duration::from_millis(430),
            data: None,
            preview: None,
            horizontal: false,
            automatic: false,
            paused: false,
            idle: 0,
            target: None,
            note: "请在框选范围内缓慢滚动".into(),
            task: None,
            history,
        }
    }
    pub(super) fn builder(&self, ppp: f32) -> egui::ViewportBuilder {
        let m = self.monitor;
        let w = 292.;
        let h = (m.h as f32 / ppp - 60.).clamp(245., 477.);
        let x = if self.bounds.x - m.x > ((w + 20.) * ppp) as i32 {
            m.x as f32 / ppp + 10.
        } else {
            (m.x + m.w as i32) as f32 / ppp - w - 10.
        };
        egui::ViewportBuilder::default()
            .with_title(&self.title)
            .with_inner_size(Vec2::new(w, h))
            .with_position(Pos2::new(x, m.y as f32 / ppp + 12.))
            .with_window_level(egui::WindowLevel::AlwaysOnTop)
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_active(false)
    }
    fn cancel_sample(&mut self) {
        if let Some(job) = &self.sampling {
            job.cancel();
            self.discard = true;
        }
    }
    fn pause(&mut self) {
        self.paused = true;
        self.automatic = false;
        self.target = None;
        self.cancel_sample();
    }
    fn undo(&mut self) {
        if let Some((roll, texture)) = self.previous.take() {
            self.pause();
            self.data = Some(roll);
            self.preview = Some(texture);
            self.note = "已退回上一屏，可调整页面再继续".into();
        }
    }
    fn accept(&mut self, ctx: &egui::Context, sample: Sample) {
        match sample.movement {
            Match::Advance(_) => {
                self.idle = 0;
                if let Some(img) = sample.preview {
                    self.previous = self.data.take().zip(self.preview.take());
                    self.data = Some(sample.roll);
                    self.preview =
                        Some(ctx.load_texture("roll", img, egui::TextureOptions::LINEAR));
                }
                self.note = if self.horizontal {
                    "向右滚动，保持内容重叠"
                } else {
                    "向下滚动，保持内容重叠"
                }
                .into();
            }
            Match::Stationary => {}
            Match::Lost => {
                self.automatic = false;
                self.target = None;
                self.note = "未对齐，请缓慢回滚到上一屏".into();
            }
        }
    }
    fn sample(&mut self, ctx: &egui::Context) {
        if let Some(job) = &self.sampling {
            let Some(result) = job.poll(ctx) else { return };
            self.sampling = None;
            if std::mem::take(&mut self.discard) {
                ctx.request_repaint();
                return;
            }
            let sample = match result {
                Ok(sample) => sample,
                Err(e) => {
                    self.pause();
                    self.note = e.to_string();
                    return;
                }
            };
            let stationary = sample.movement == Match::Stationary;
            self.accept(ctx, sample);
            if self.automatic {
                match capture::scroll(self.bounds, &mut self.target, self.horizontal, &self.title) {
                    Ok(false) => {
                        self.note = "移入目标区域后继续滚动".into();
                        self.idle = 0;
                    }
                    Ok(true) => {
                        if stationary {
                            self.idle += 1;
                        }
                        if self.idle >= 4 {
                            self.pause();
                            self.note = "画面不再变化，已暂停".into();
                        } else {
                            self.note = "自动滚动中，移出选区可暂停".into();
                        }
                    }
                    Err(e) => {
                        self.pause();
                        self.note = e.to_string();
                    }
                }
            }
            self.next =
                Instant::now() + Duration::from_millis(if self.automatic { 445 } else { 165 });
        }
        if self.paused || self.task.is_some() {
            return;
        }
        let excluded = *self
            .excluded
            .get_or_insert_with(|| capture::exclude_scroll_controls(&self.title));
        let obstructed = !excluded
            && ctx.input(|i| i.viewport().outer_rect).is_none_or(|r| {
                let scale = ctx.pixels_per_point();
                self.bounds
                    .local(Bounds {
                        x: (r.min.x * scale).round() as i32,
                        y: (r.min.y * scale).round() as i32,
                        w: (r.width() * scale).ceil() as u32,
                        h: (r.height() * scale).ceil() as u32,
                    })
                    .is_some()
            });
        if obstructed {
            self.note = "请把预览窗移出选区，或缩小选区".into();
            self.automatic = false;
            self.next = Instant::now() + Duration::from_millis(260);
        } else if Instant::now() >= self.next {
            // Snapshot and align off the UI thread. The displayed roll stays
            // usable if the next frame is cancelled, ambiguous or too large.
            let last = self.data.clone();
            let horizontal = self.horizontal;
            let bounds = self.bounds;
            self.sampling = Some(Task::spawn(ctx, move |token| {
                let next = Arc::new(capture::grab(bounds)?);
                align(last, next, horizontal, token)
            }));
            return;
        }
        ctx.request_repaint_after(self.next.saturating_duration_since(Instant::now()));
    }
    pub(super) fn frame(&mut self, ui: &mut egui::Ui) -> Result<Option<Done>> {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested() || i.key_pressed(egui::Key::Escape)) {
            if let Some(job) = &self.task {
                job.cancel();
                self.note = "正在取消操作".into();
            } else {
                return Ok(Some(Done::Cancel));
            }
        }
        if let Some(t) = &self.task {
            if let Some(result) = t.poll(&ctx) {
                self.task = None;
                match result {
                    Ok(done) => return Ok(Some(done)),
                    Err(e) => self.note = e.to_string(),
                }
            }
        } else {
            self.sample(&ctx);
        }
        if self.controls(ui, false) {
            if let Some(job) = &self.task {
                job.cancel();
                self.note = "正在取消操作".into();
            } else {
                return Ok(Some(Done::Cancel));
            }
        }
        Ok(None)
    }

    fn controls(&mut self, ui: &mut egui::Ui, preview_only: bool) -> bool {
        let ctx = ui.ctx().clone();
        let p = app_theme::palette(&ctx);
        let mut action = None;
        let mut close = false;
        let can_save = self.data.is_some() && self.task.is_none();
        let large = self
            .data
            .as_ref()
            .is_some_and(|r| tasks::large_capture(r.output.width(), r.output.height()));
        let key =
            |k| !preview_only && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, k));
        if self.task.is_none() && key(egui::Key::Z) {
            self.undo();
        }
        egui::Frame::new()
            .fill(p.panel)
            .inner_margin(12)
            .stroke(egui::Stroke::new(1., p.border))
            .corner_radius(12)
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                ui.spacing_mut().item_spacing = Vec2::new(6., 7.);
                ui.spacing_mut().interact_size.y = 31.;
                let header = ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("滚动拼接").font(app_theme::emphasis(&ctx, 16.)));
                    dialog_ui::right(ui, |ui| {
                        close = button(ui, "roll-close", "", Some(Icon::Close), Style::Quiet, 30.)
                            .on_hover_text("结束长截图 · Esc")
                            .clicked();
                        let text = if self.paused {
                            "已暂停"
                        } else if self.automatic {
                            "自动"
                        } else {
                            "手动"
                        };
                        ui.label(egui::RichText::new(text).size(13.).color(if self.paused {
                            p.muted
                        } else {
                            p.accent
                        }));
                    });
                });
                let mut handle = header.response.rect;
                handle.max.x -= 38.;
                let drag = ui
                    .interact(handle, ui.id().with("roll-drag"), egui::Sense::drag())
                    .on_hover_cursor(egui::CursorIcon::Grab)
                    .on_hover_text("拖动预览窗");
                if !preview_only && drag.drag_started() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                let height = ui.available_height();
                ui.add_enabled_ui(self.task.is_none(), |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("roll-settings")
                        .max_height((height - 88.).max(42.))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let width = ui.available_width();
                            ui.horizontal(|ui| {
                                let can_change = self.data.as_ref().is_none_or(|r| r.frames == 1);
                                let segments = dialog_ui::segments(
                                    ui,
                                    width - 82.,
                                    ["向下", "向右"],
                                    usize::from(self.horizontal),
                                    [can_change; 2],
                                );
                                for (i, s) in segments.into_iter().enumerate() {
                                    if s.clicked() && self.horizontal != (i == 1) {
                                        self.cancel_sample();
                                        self.horizontal = i == 1;
                                        self.data = None;
                                        self.preview = None;
                                        self.target = None;
                                        self.idle = 0;
                                        self.note = if self.horizontal {
                                            "在选区内向右滚动"
                                        } else {
                                            "在选区内向下滚动"
                                        }
                                        .into();
                                    }
                                }
                                if button(
                                    ui,
                                    "roll-pause",
                                    if self.paused { "继续" } else { "暂停" },
                                    Some(if self.paused { Icon::Play } else { Icon::Pause }),
                                    Style::Border,
                                    72.,
                                )
                                .clicked()
                                {
                                    if self.paused {
                                        self.paused = false;
                                        self.next = Instant::now() + Duration::from_millis(300);
                                    } else {
                                        self.pause();
                                        self.note = "可调整页面后继续".into();
                                    }
                                }
                            });
                            let preview_h = (height - 262.).clamp(76., 171.);
                            let (rect, _) = ui.allocate_exact_size(
                                Vec2::new(width, preview_h),
                                egui::Sense::hover(),
                            );
                            ui.painter().rect_filled(rect, 8., p.canvas);
                            if let Some(tex) = &self.preview {
                                let size = tex.size_vec2();
                                let fit = rect.shrink(6.).size() / size;
                                ui.painter().image(
                                    tex.id(),
                                    Rect::from_center_size(rect.center(), size * fit.x.min(fit.y)),
                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
                                    Color32::WHITE,
                                );
                            } else {
                                ui.painter().text(
                                    rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    "等待第一屏",
                                    egui::FontId::proportional(13.),
                                    p.muted,
                                );
                            }
                            ui.horizontal(|ui| {
                                if let Some(roll) = &self.data {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{} × {}  ·  {} 屏",
                                            roll.output.width(),
                                            roll.output.height(),
                                            roll.frames
                                        ))
                                        .size(13.),
                                    );
                                }
                                dialog_ui::right(ui, |ui| {
                                    ui.add_enabled_ui(self.previous.is_some(), |ui| {
                                        if button(
                                            ui,
                                            "roll-undo",
                                            "退一屏",
                                            Some(Icon::Undo),
                                            Style::Quiet,
                                            80.,
                                        )
                                        .on_hover_text("撤销最后一屏 · Ctrl+Z")
                                        .clicked()
                                        {
                                            self.undo();
                                        }
                                    });
                                });
                            });
                            if ui.checkbox(&mut self.automatic, "自动滚动").changed() {
                                self.cancel_sample();
                                self.target = None;
                                self.paused = false;
                                self.idle = 0;
                                self.next = Instant::now() + Duration::from_millis(850);
                                self.note = if self.automatic {
                                    "移动鼠标至需要滚动的内容上"
                                } else {
                                    "请在框选范围内缓慢滚动"
                                }
                                .into();
                            }
                            dialog_ui::note(ui, &self.note);
                        });
                });
                ui.separator();
                ui.add_enabled_ui(can_save, |ui| {
                    let w = if large {
                        (ui.available_width() - 6.) / 2.
                    } else {
                        (ui.available_width() - 12.) / 3.
                    };
                    let mut save = can_save && key(egui::Key::S);
                    ui.horizontal(|ui| {
                        if button(ui, "roll-edit", "编辑", Some(Icon::Crop), Style::Border, w)
                            .clicked()
                        {
                            action = Some(Finish::Open);
                        }
                        if button(ui, "roll-pin", "贴图", Some(Icon::Pin), Style::Border, w)
                            .clicked()
                            || can_save && key(egui::Key::T)
                        {
                            action = Some(Finish::Pin(None));
                        }
                        if !large
                            && button(
                                ui,
                                "roll-save",
                                "保存",
                                Some(Icon::Export),
                                Style::Border,
                                w,
                            )
                            .on_hover_text("另存副本 · Ctrl+S")
                            .clicked()
                        {
                            save = true;
                        }
                    });
                    if button(
                        ui,
                        "roll-copy",
                        if self.task.is_some() {
                            "正在处理…"
                        } else if large {
                            "保存完整 PNG"
                        } else {
                            "复制并关闭"
                        },
                        Some(if large { Icon::Export } else { Icon::Copy }),
                        Style::Main,
                        ui.available_width(),
                    )
                    .on_hover_text(if large {
                        "超过剪贴板上限，按原尺寸另存为 PNG"
                    } else {
                        "复制并关闭 · Ctrl+C 或 Enter"
                    })
                    .clicked()
                        || (can_save
                            && !preview_only
                            && ctx.input(|i| {
                                i.key_pressed(egui::Key::Enter)
                                    || (!large
                                        && (i.modifiers.command && i.key_pressed(egui::Key::C)
                                            || i.events
                                                .iter()
                                                .any(|e| matches!(e, egui::Event::Copy))))
                            }))
                    {
                        if large {
                            save = true;
                        } else {
                            action = Some(Finish::Copy);
                        }
                    }
                    if save && !preview_only && !close {
                        self.pause();
                        action = tasks::capture_destination("长截图", large).map(Finish::Save);
                    }
                });
            });
        if !preview_only
            && !close
            && let Some(action) = action
        {
            self.pause();
            if let Some(data) = &self.data {
                let output = data.output.clone();
                let history = self.history.clone();
                self.task = Some(Task::spawn(&ctx, move |t| {
                    finish(output, action, history, t)
                }));
            }
        }
        close
    }
}

impl ImageApp {
    pub(in crate::app) fn scroll_smoke(&mut self, ctx: &egui::Context) {
        if !self.smoke.as_ref().is_some_and(|s| {
            s.isolated_input && matches!(s.tool.as_deref(), Some("roll" | "roll-x"))
        }) {
            return;
        }
        let Some(image) = self.pixels.clone() else {
            return;
        };
        let horizontal = self.smoke.as_ref().and_then(|s| s.tool.as_deref()) == Some("roll-x");
        if self.capture.roll_preview.is_none() && self.error.is_none() {
            match scroll_fixture(ctx, &image, horizontal) {
                Ok(view) => self.capture.roll_preview = Some(view),
                Err(e) => self.error = Some(e.to_string()),
            }
        }
        let Some(scene) = &mut self.capture.roll_preview else {
            return;
        };
        let size = Vec2::new(292., 477_f32.min(ctx.viewport_rect().height() - 32.));
        egui::Area::new(egui::Id::new("roll-smoke"))
            .order(egui::Order::Foreground)
            .fade_in(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .default_size(size)
            .movable(false)
            .show(ctx, |ui| {
                ui.set_min_size(size);
                ui.set_max_size(size);
                scene.controls(ui, true);
            });
    }
}

// Feed three overlapping views of the supplied fixture to the real matcher.
// This path uses no native window handle, input injection or desktop capture.
fn scroll_fixture(ctx: &egui::Context, image: &Pixels, horizontal: bool) -> Result<Scroll> {
    let (w, h) = image.dimensions();
    let area = Bounds { x: 0, y: 0, w, h };
    let (dx, dy) = if horizontal { (w / 5, 0) } else { (0, h / 5) };
    let bounds = Bounds {
        w: w - dx * 2,
        h: h - dy * 2,
        ..area
    };
    let mut view = Scroll::new(bounds, area, None);
    view.horizontal = horizontal;
    let token = Cancellation::default();
    for n in 0..3 {
        let region = light_image_tool::recognition::Zone::new(n * dx, n * dy, bounds.w, bounds.h);
        let frame = Arc::new(markup::region(image, region, &[], &token)?);
        let sample = align(view.data.clone(), frame, horizontal, &token)?;
        if sample.movement != Match::Advance(if n == 0 { 0 } else { dx + dy }) {
            return Err(ToolError::Invalid(format!(
                "QA stitching frame {n}: {:?}",
                sample.movement
            )));
        }
        view.accept(ctx, sample);
    }
    if view.data.as_ref().is_none_or(|r| {
        r.frames != 3 || r.output.dimensions() != (w, h) || r.output.as_raw() != image.as_raw()
    }) {
        return Err(ToolError::Invalid(
            "QA stitched pixels differ from the source".into(),
        ));
    }
    Ok(view)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ambiguous_frames_keep_the_last_preview_and_undo_restores_exact_content() {
        let ctx = egui::Context::default();
        let bounds = Bounds {
            x: 0,
            y: 0,
            w: 130,
            h: 83,
        };
        let token = Cancellation::default();
        let frame = |n: u32| {
            Arc::new(
                Pixels::from_image(image::RgbaImage::from_fn(130, 83, |x, y| {
                    image::Rgba([x as u8, ((y + n) * 11) as u8, ((y + n) * x) as u8, 255])
                }))
                .unwrap(),
            )
        };
        let mut s = Scroll::new(bounds, bounds, None);
        let first = frame(0);
        s.accept(&ctx, align(None, first.clone(), false, &token).unwrap());
        s.accept(
            &ctx,
            align(s.data.clone(), frame(31), false, &token).unwrap(),
        );
        assert_eq!(s.data.as_ref().unwrap().frames, 2);
        let old = s.preview.as_ref().unwrap().id();
        let wrong = Arc::new(Pixels::from_image(image::RgbaImage::new(130, 83)).unwrap());
        s.automatic = true;
        s.accept(&ctx, align(s.data.clone(), wrong, false, &token).unwrap());
        assert!(!s.automatic);
        assert_eq!(s.preview.as_ref().unwrap().id(), old);
        s.undo();
        assert!(s.paused && s.previous.is_none());
        assert!(Arc::ptr_eq(&s.data.unwrap().output, &first));
    }
}
