//! Keep the single captured result in memory when a native pin cannot open.
use super::*;
use dialog_ui::{Dialog, Tone, action, note};

pub(super) struct Held {
    pixels: Arc<Pixels>,
    position: Option<Bounds>,
    reason: String,
    job: Option<Task<Done>>,
    discard: bool,
}

enum Next {
    Retry,
    Save,
    Copy,
    Open,
    ShowPins,
    Discard,
}

impl Capture {
    pub(in crate::app) fn request_close(&mut self) {
        if let Some(item) = &mut self.held {
            if let Some(job) = &item.job {
                job.cancel();
            } else {
                item.discard = true;
            }
        } else if self.panel.is_some() {
            self.escape();
        }
    }
}

impl ImageApp {
    pub(super) fn keep_capture(
        &mut self,
        ctx: &egui::Context,
        pixels: Arc<Pixels>,
        position: Option<Bounds>,
        reason: String,
    ) {
        if self.capture.tray_minimized {
            self.restore_viewer(ctx);
        }
        self.capture.held = Some(Held {
            pixels,
            position,
            reason,
            job: None,
            discard: false,
        });
        ctx.request_repaint();
    }

    pub(in crate::app) fn preview_pin_limit(&mut self, ctx: &egui::Context) {
        if let Some(image) = self.pixels.clone() {
            self.keep_capture(
                ctx,
                image,
                None,
                "最多同时保留 3 张贴图，请关闭一张后重试".into(),
            );
        }
    }

    pub(super) fn held_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut item) = self.capture.held.take() else {
            return;
        };
        if let Some(reply) = item.job.as_ref().and_then(|job| job.poll(ctx)) {
            item.job = None;
            match reply {
                Ok(done) => {
                    if let Err(e) = self.receive(ctx, done) {
                        self.error = Some(e.to_string());
                    }
                    return;
                }
                Err(ToolError::Cancelled) => item.reason = "操作已取消，仍可重新处理".into(),
                Err(e) => item.reason = e.to_string(),
            }
        }
        let (w, h) = item.pixels.dimensions();
        let large = tasks::large_capture(w, h);
        let mut choice = None;
        let title = if item.discard {
            "放弃这张截图？"
        } else {
            "暂时无法贴图"
        };
        let out = Dialog::new("unplaced-pin", Icon::Pin, title, 456.)
            .busy(item.job.is_some())
            .show(ctx, |ui, layout| {
                layout.body(ui, "capture-recovery", |ui| {
                    if item.discard {
                        note(
                            ui,
                            "关闭后将丢弃当前临时副本。已保存的文件和历史记录不受影响。",
                        );
                        return;
                    }
                    ui.label(&item.reason);
                    note(
                        ui,
                        format!("已保留 {w} × {h} 像素的临时副本，可重试或另存。"),
                    );
                    if self.stickers.count() > 0
                        && item.job.is_none()
                        && ui.link("显示已有贴图，解除锁定和鼠标穿透").clicked()
                    {
                        choice = Some(Next::ShowPins);
                    }
                });
                layout.footer(ui);
                dialog_ui::right(ui, |ui| {
                    if let Some(job) = &item.job {
                        if action(ui, Tone::Secondary, "取消操作", true).clicked()
                            || ctx.input(|i| i.key_pressed(egui::Key::Escape))
                        {
                            job.cancel();
                        }
                        ui.spinner();
                    } else if item.discard {
                        if action(ui, Tone::Danger, "确认放弃", true).clicked() {
                            choice = Some(Next::Discard);
                        }
                        if action(ui, Tone::Secondary, "返回", true).clicked() {
                            item.discard = false;
                        }
                    } else {
                        if action(ui, Tone::Primary, "重试贴图", true).clicked() {
                            choice = Some(Next::Retry);
                        }
                        if action(ui, Tone::Secondary, "另存为", true).clicked() {
                            choice = Some(Next::Save);
                        }
                        if action(ui, Tone::Secondary, "打开", true).clicked() {
                            choice = Some(Next::Open);
                        }
                        if !large
                            && ui.available_width() > 72.
                            && action(ui, Tone::Secondary, "复制", true).clicked()
                        {
                            choice = Some(Next::Copy);
                        }
                    }
                });
            });
        if out.dismissed || out.cancel_requested {
            item.discard = !item.discard;
        }
        match choice {
            Some(Next::Retry) => {
                if let Err(e) = self.receive(ctx, Done::Pin(item.pixels, item.position)) {
                    self.error = Some(e.to_string());
                }
                return;
            }
            Some(Next::Open) => {
                self.open_result("截图".into(), item.pixels, ctx);
                return;
            }
            Some(Next::Discard) => return,
            Some(Next::ShowPins) => self.stickers.recover(),
            Some(command @ (Next::Save | Next::Copy)) => {
                let kind = match command {
                    Next::Save => tasks::capture_destination("截图", large).map(Finish::Save),
                    _ => Some(Finish::Copy),
                };
                if let Some(kind) = kind {
                    let pixels = item.pixels.clone();
                    // The first attempt has already handled opt-in history.
                    item.job = Some(Task::spawn(ctx, move |t| finish(pixels, kind, None, t)));
                }
            }
            None => (),
        }
        self.capture.held = Some(item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusing_a_native_pin_retains_the_original_for_retry_even_from_the_tray() {
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(true);
        let mut app = ImageApp::from_context(ctx.clone(), "test-pin-retry".into(), None, None);
        app.capture.tray_minimized = true;
        let pixels = Arc::new(Pixels::from_image(image::RgbaImage::new(38, 41)).unwrap());
        let position = Some(Bounds {
            x: -1024,
            y: 50,
            w: 38,
            h: 41,
        });
        app.receive(&ctx, Done::Pin(pixels.clone(), position))
            .unwrap();
        let held = app.capture.held.as_ref().unwrap();
        assert!(Arc::ptr_eq(&held.pixels, &pixels));
        assert_eq!(held.position, position);
        assert!(!app.capture.tray_minimized);
        assert!(app.capture.modal());
        assert!(app.stickers.spawn_at.is_none());
        assert_eq!(app.stickers.count(), 0);
        assert!(app.pixels.is_none());
    }
}
