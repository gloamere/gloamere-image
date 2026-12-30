//! The frozen source is independent of the open document and window scale.
//! Copy, save and editing therefore use the original straight-alpha pixels.
use super::*;
use light_image_tool::recognition::{Source, Zone};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Action {
    Copy,
    Save,
    Edit,
}
enum Outcome {
    Notice(String),
    Document(Arc<memory::Pixels>),
}
#[derive(Default)]
pub(super) struct Actions {
    job: Option<tasks::Task<Outcome>>,
    notice: Option<(String, Instant)>,
    pub editor: Option<Arc<memory::Pixels>>,
}
impl Actions {
    pub fn show(&mut self, ctx: &egui::Context, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now() + Duration::from_millis(1850)));
        ctx.request_repaint();
    }
    pub fn start(
        &mut self,
        ctx: &egui::Context,
        action: Action,
        source: Source,
        path: Option<PathBuf>,
    ) {
        if self.job.is_some() {
            return;
        }
        self.job = Some(tasks::Task::spawn(ctx, move |t| {
            let [w, h] = source.dimensions();
            t.check()?;
            let image = source.copy(Zone::new(0, 0, w, h))?;
            t.check()?;
            match action {
                Action::Copy => {
                    tasks::copy(&image, t)?;
                    Ok(Outcome::Notice("已复制贴图".into()))
                }
                Action::Save => {
                    tasks::save(&image, path.ok_or(ToolError::Cancelled)?, t)?;
                    Ok(Outcome::Notice("已保存贴图副本".into()))
                }
                Action::Edit => {
                    image.prepare_display(t)?;
                    Ok(Outcome::Document(Arc::new(image)))
                }
            }
        }));
    }
    pub fn poll(&mut self, ui: &egui::Ui, rect: Rect) {
        let ctx = ui.ctx();
        if let Some(reply) = self.job.as_ref().and_then(|task| task.poll(ctx)) {
            self.job = None;
            match reply {
                Ok(Outcome::Notice(text)) => self.show(ctx, text),
                Ok(Outcome::Document(image)) => {
                    self.editor = Some(image);
                    self.show(ctx, "已发送至主窗口");
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                }
                Err(ToolError::Cancelled) => self.notice = None,
                Err(e) => self.show(ctx, e.to_string()),
            }
        }
        let label = if self.job.is_some() {
            "正在处理…"
        } else if let Some((text, until)) = &self.notice {
            if let Some(time) = until.checked_duration_since(Instant::now()) {
                ctx.request_repaint_after(time);
                text.as_str()
            } else {
                self.notice = None;
                return;
            }
        } else {
            return;
        };
        if rect.width() < 78. || rect.height() < 32. {
            return;
        }
        let p = ui.painter_at(rect);
        let galley = p.layout(
            label.to_owned(),
            egui::FontId::proportional(13.),
            Color32::WHITE,
            rect.width().min(350.) - 28.,
        );
        let from = Pos2::new(
            rect.center().x - galley.size().x * 0.5,
            rect.bottom() - galley.size().y - 14.,
        );
        p.rect_filled(
            Rect::from_min_size(from, galley.size()).expand2(Vec2::new(9., 6.)),
            7.,
            Color32::from_black_alpha(202),
        );
        p.galley(from, galley, Color32::WHITE);
    }
}
pub(super) fn copy_requested(ctx: &egui::Context) -> bool {
    ctx.input(|i| {
        i.events.iter().any(|e| match e {
            egui::Event::Copy => true,
            egui::Event::Key {
                key: egui::Key::C,
                modifiers,
                pressed: true,
                repeat: false,
                ..
            } => modifiers.command_only(),
            _ => false,
        })
    })
}
pub(super) fn shortcut(ctx: &egui::Context, reading: bool) -> Option<Action> {
    let copy = !reading && copy_requested(ctx);
    ctx.input(|i| {
        if copy {
            Some(Action::Copy)
        } else if i.modifiers.command && i.key_pressed(egui::Key::S) {
            Some(Action::Save)
        } else if i.modifiers.command && i.key_pressed(egui::Key::E) {
            Some(Action::Edit)
        } else {
            None
        }
    })
}
pub(super) fn menu(ui: &mut egui::Ui) -> Option<Action> {
    let mut choice = None;
    let width = (ui.available_width() - 2. * ui.spacing().item_spacing.x) / 3.;
    ui.horizontal(|ui| {
        for (id, icon, name, hint, cmd) in [
            (
                "copy-pin",
                Icon::Copy,
                "复制",
                "复制原尺寸图片 · Ctrl+C",
                Action::Copy,
            ),
            (
                "save-pin",
                Icon::Export,
                "保存",
                "另存为副本 · Ctrl+S",
                Action::Save,
            ),
            (
                "edit-pin",
                Icon::Crop,
                "编辑",
                "在主窗口编辑副本 · Ctrl+E",
                Action::Edit,
            ),
        ] {
            if controls::button(ui, id, name, Some(icon), controls::Style::Border, width)
                .on_hover_text(hint)
                .clicked()
            {
                choice = Some(cmd);
                ui.close();
            }
        }
    });
    choice
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copy_reaches_the_picture_only_when_text_does_not_own_it() {
        let ctx = egui::Context::default();
        for event in [
            egui::Event::Copy,
            egui::Event::Key {
                key: egui::Key::C,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            },
        ] {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events: vec![event],
                    ..Default::default()
                },
                |_| {
                    assert!(copy_requested(&ctx));
                    assert!(shortcut(&ctx, false) == Some(Action::Copy));
                    assert!(shortcut(&ctx, true).is_none());
                },
            );
            output.textures_delta.clear();
        }
    }

    #[test]
    fn save_ignores_zoom_and_keeps_unassociated_alpha_bytes() {
        let ctx = egui::Context::default();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("贴图.png");
        let src = memory::Pixels::from_image(image::RgbaImage::from_fn(23, 56, |x, y| {
            image::Rgba([x as u8, 42, 18, y as u8])
        }))
        .unwrap();
        let frozen = Source::frozen(
            &src,
            src.prepare_display(&Cancellation::default())
                .unwrap()
                .clone(),
        )
        .unwrap();
        let mut actions = Actions::default();
        actions.start(&ctx, Action::Save, frozen, Some(file.clone()));
        let then = Instant::now();
        while actions.job.is_some() {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                actions.poll(ui, ui.max_rect())
            });
            output.textures_delta.clear();
            assert!(then.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            image::open(&file).unwrap().to_rgba8().as_raw(),
            src.as_raw()
        );
    }
}
