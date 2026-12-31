//! Render the selection UI on a supplied image with OS input and clipboard
//! access disabled. Keep one overlay alive across frames for real OCR jobs.
use super::*;

pub(in crate::app) struct Preview {
    overlay: Overlay,
    button: Option<&'static str>,
    step: u8,
    finished: bool,
}

impl Preview {
    fn new(ctx: &egui::Context, mut image: Arc<Pixels>, name: &str) -> Result<Self> {
        let (w, h) = image.dimensions();
        let base = Bounds { x: 0, y: 0, w, h };
        let target = match name {
            "overlay-text" | "overlay-copy" | "overlay-no-code" => Bounds {
                x: 232,
                y: 98,
                w: 316,
                h: 104,
            },
            "overlay-codes" => {
                let qr = light_image_tool::recognition::office::qr("Gloamere-选区-2026", 288)?;
                let mut canvas = (**image).clone();
                image::imageops::replace(&mut canvas, &*qr, 240, 260);
                image = Arc::new(Pixels::from_image(canvas)?);
                Bounds {
                    x: 230,
                    y: 250,
                    w: 308,
                    h: 308,
                }
            }
            _ => Bounds {
                x: (w / 10) as i32,
                y: (h * 11 / 50) as i32,
                w: (w * 4 / 5).max(1),
                h: (h * 54 / 100).max(1),
            },
        };
        let desktop = capture::Desktop {
            all: base,
            screens: vec![base],
            windows: vec![target],
            cursor: [(w / 4) as i32, (h / 6) as i32],
        };
        let still = Still {
            desktop,
            base,
            image,
            mode: Scope::Pick,
        };
        let mut overlay = Overlay::new(ctx, still, &Options::default(), None, 0)?;
        overlay.placed = true;
        overlay.isolated = true;
        overlay.auto_text = name == "overlay-text";
        if name != "lens" {
            overlay.pick.zone = base.local(target);
        }
        if name == "overlay" {
            overlay.recent.push(Zone::new(0, 0, w, h));
        }
        overlay.annotate = matches!(name, "overlay-mark" | "overlay-brush");
        if overlay.annotate {
            overlay.board.demo_annotations([target.w, target.h]);
            if name == "overlay-brush" {
                overlay.board.choose(Tool::Pen);
            }
        }
        let button = match name {
            "overlay-copy" => Some("复制文字"),
            "overlay-codes" | "overlay-no-code" => Some("二维码"),
            _ => None,
        };
        Ok(Self {
            overlay,
            button,
            step: 0,
            finished: false,
        })
    }

    pub(in crate::app) fn input(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        use gloamere_ui_probe::Command;
        if input.viewport_id != egui::ViewportId::ROOT {
            return;
        }
        let reader = &self.overlay.reader;
        let action = if self.overlay.auto_text && reader.has_text() && self.step < 6 {
            recognition_ui::selection_gesture(ctx.viewport_rect(), reader.popup, self.step)
        } else if self.button == Some("二维码")
            && (2..4).contains(&self.step)
            && !reader.pending()
            && let Some(popup) = reader.popup
            && popup.height() > 50.
        {
            let p = popup.right_top() + Vec2::new(-76., 21.);
            Some(if self.step == 2 {
                Command::MoveTo(p.x, p.y)
            } else {
                Command::ClickAt(p.x, p.y)
            })
        } else if let Some(button) = self.button
            && self.step < 2
        {
            let id = egui::Id::new(("snip", input.viewport_id, button));
            // The first Area pass only measures the controls. Require a hit
            // on the displayed button before sending the single click.
            ctx.read_response(id).and_then(|r| {
                let p = r.rect.center();
                if !r.enabled() || !r.interact_rect.contains(p) {
                    None
                } else if self.step == 0 {
                    Some(Command::MoveTo(p.x, p.y))
                } else if r.hovered() {
                    Some(Command::ClickAt(p.x, p.y))
                } else {
                    input.events.push(egui::Event::PointerMoved(p));
                    ctx.request_repaint();
                    None
                }
            })
        } else {
            None
        };
        if let Some(action) = action
            && let Ok(events) = gloamere_ui_probe::input::events(&action, None)
        {
            self.step += 1;
            input.events.extend(events);
            ctx.request_repaint();
        }
    }

    pub(in crate::app) fn show(&mut self, ctx: &egui::Context) -> Result<()> {
        let rect = ctx.viewport_rect();
        let result = egui::Area::new(egui::Id::new("capture-smoke"))
            .order(egui::Order::Foreground)
            .fade_in(false)
            .fixed_pos(rect.min)
            .default_size(rect.size())
            .movable(false)
            .show(ctx, |ui| {
                ui.set_min_size(rect.size());
                self.overlay.frame(ui)
            })
            .inner?;
        if matches!(result, Some(Done::Message(_))) {
            self.finished = true;
        }
        Ok(())
    }

    pub(in crate::app) fn settled(&self) -> bool {
        let reader = &self.overlay.reader;
        self.overlay.task.is_none()
            && !reader.pending()
            && match self.button {
                Some(_) => self.step >= 2 && (self.finished || reader.active()),
                None => !self.overlay.auto_text || reader.active(),
            }
    }

    pub(in crate::app) fn report(&self) -> serde_json::Value {
        serde_json::json!({
            "reader": self.overlay.reader.diagnostics(), "finished": self.finished,
            "steps": self.step, "area": self.overlay.pick.zone,
        })
    }
}

impl ImageApp {
    pub(in crate::app) fn preview_overlay(&mut self, ctx: &egui::Context, name: &str) {
        if self.smoke.as_ref().is_some_and(|s| s.isolated_input)
            && let Some(image) = self.pixels.clone()
        {
            match Preview::new(ctx, image, name) {
                Ok(preview) => self.capture.overlay_preview = Some(Box::new(preview)),
                Err(error) => self.error = Some(error.to_string()),
            }
        }
    }
}
