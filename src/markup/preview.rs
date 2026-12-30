//! A filter preview uses the exact composited pixels, including earlier layers.
//! While awaiting a new result, draw an opaque placeholder over the edited area.
use super::*;
use light_image_tool::recognition::Zone;
use std::sync::Weak;

#[derive(Default)]
pub(super) struct Preview {
    source: Weak<Pixels>,
    zone: Option<Zone>,
    dirty: bool,
    screen: screen_ui::Screen,
    pending: Option<tasks::Task<Arc<Pixels>>>,
    ready: Option<(Arc<Pixels>, Vec<Tile>)>,
}

pub(in crate::app) fn region(
    src: &Pixels,
    zone: Zone,
    commands: &[Mark],
    cancel: &Cancellation,
) -> Result<Pixels> {
    cancel.check()?;
    if zone.clipped(src.dimensions().into()) != Some(zone) {
        return Err(ToolError::Invalid("标注范围超出原图".into()));
    }
    let mut permit = memory::reserve(memory::rgba_bytes(zone.w, zone.h))?;
    let mut data = image::imageops::crop_imm(&**src, zone.x, zone.y, zone.w, zone.h).to_image();
    for command in commands {
        command.render_over(&mut data, Some((src, [zone.x, zone.y])), cancel)?;
    }
    cancel.check()?;
    Pixels::from_reserved(data, &mut permit)
}

impl Preview {
    pub(super) fn invalidate(&mut self) {
        self.screen.clear();
        self.ready = None;
        self.dirty = true;
        if let Some(job) = &self.pending {
            job.cancel();
        }
    }
    fn same(&self, source: &Arc<Pixels>, zone: Zone) -> bool {
        self.zone == Some(zone) && self.source.ptr_eq(&Arc::downgrade(source))
    }
}

impl Board {
    pub(in crate::app) fn rendered(&self, source: &Arc<Pixels>, zone: Zone) -> Option<Arc<Pixels>> {
        self.filter
            .ready
            .as_ref()
            .filter(|_| self.filter.same(source, zone) && !self.active_drag())
            .map(|f| f.0.clone())
    }

    pub(super) fn update_preview(&mut self, ctx: &egui::Context, source: &Arc<Pixels>, zone: Zone) {
        if !self.filter.same(source, zone) {
            self.filter.invalidate();
            self.filter.zone = Some(zone);
            self.filter.source = Arc::downgrade(source);
        }
        if let Some(job) = &self.filter.pending {
            let Some(result) = job.poll(ctx) else { return };
            self.filter.pending = None;
            if !self.filter.dirty {
                match result.and_then(|image| Ok((image.clone(), tasks::tiles(ctx, &image)?))) {
                    Ok(pair) => self.filter.ready = Some(pair),
                    Err(e) => self.error = Some(format!("暂时无法预览 · {e}")),
                }
            }
        }
        if !self.filter.dirty || self.active_drag() {
            return;
        }
        self.filter.dirty = false;
        if !self
            .layers
            .iter()
            .any(|l| matches!(l.tool, Tool::Block | Tool::Blur | Tool::Pen))
        {
            return;
        }
        let commands = match self.commands(ctx) {
            Ok(commands) => commands,
            Err(e) => {
                self.error = Some(e.to_string());
                return;
            }
        };
        let image = source.clone();
        self.filter.pending = Some(tasks::Task::spawn(ctx, move |token| {
            let pixels = region(&image, zone, &commands, token)?;
            pixels.prepare_display(token)?;
            Ok(Arc::new(pixels))
        }));
    }

    pub(super) fn paint_preview(&mut self, ui: &egui::Ui, rect: Rect) -> bool {
        let Some((image, tiles)) = &self.filter.ready else {
            return false;
        };
        if tiles.first().is_some_and(|t| t._display.has_alpha) {
            let p = app_theme::palette(ui.ctx());
            let rgb = |c: Color32| [c.r(), c.g(), c.b()];
            viewer_ui::paint_checker(&ui.painter_at(rect), rect, (rgb(p.panel), rgb(p.border)));
        }
        let resolved = self.filter.screen.for_view(
            ui.ctx(),
            &light_image_tool::recognition::Source::Image(image.clone()),
            rect,
            tiles,
        );
        tasks::paint(ui, resolved, rect);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};
    #[test]
    fn erasing_a_mark_in_a_selection_restores_the_original_offset_and_alpha() {
        let ctx = egui::Context::default();
        let source = Pixels::from_image(RgbaImage::from_fn(115, 83, |x, y| {
            Rgba([x as u8, y as u8, 91, (x + y) as u8])
        }))
        .unwrap();
        let zone = Zone::new(19, 23, 68, 49);
        let mut board = Board::default();
        for (kind, points) in [
            (BrushKind::Marker, vec![[2, 22], [61, 22]]),
            (BrushKind::Eraser, vec![[32, 10], [32, 38]]),
        ] {
            let mut brush = brush_ui::Pen::default();
            brush.kind = kind;
            board.checkpoint();
            board.layers.push(Layer {
                brush,
                tool: Tool::Pen,
                color: brush.color,
                width: 7,
                text: String::new(),
                points,
            });
        }
        let render = |board: &Board| {
            region(
                &source,
                zone,
                &board.commands(&ctx).unwrap(),
                &Cancellation::default(),
            )
            .unwrap()
        };
        let edited = render(&board);
        assert_eq!(edited.get_pixel(32, 22), source.get_pixel(51, 45));
        assert_ne!(edited.get_pixel(10, 22), source.get_pixel(29, 45));
        board.undo(false);
        assert_ne!(render(&board).get_pixel(32, 22), source.get_pixel(51, 45));
        board.undo(true);
        assert_eq!(render(&board).as_raw(), edited.as_raw());
    }

    #[test]
    fn previews_include_all_prior_layers_and_never_follow_an_undo_or_new_source() {
        let ctx = egui::Context::default();
        let zone = Zone::new(5, 8, 180, 90);
        let src = Arc::new(
            Pixels::from_image(RgbaImage::from_pixel(200, 120, Rgba([0, 23, 59, 255]))).unwrap(),
        );
        let mut board = Board::default();
        let mut mark = Layer {
            brush: Default::default(),
            tool: Tool::Cover,
            color: [255, 72, 0],
            width: 8,
            text: String::new(),
            points: vec![[0, 0], [52, 24]],
        };
        board.layers.push(mark.clone());
        board.checkpoint();
        mark.tool = Tool::Block;
        mark.points = vec![[40, 0], [89, 50]];
        board.layers.push(mark);
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while board.rendered(&src, zone).is_none() {
            board.update_preview(&ctx, &src, zone);
            assert!(Instant::now() < deadline, "{:?}", board.error);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let preview = board.rendered(&src, zone).unwrap();
        assert_ne!(preview.get_pixel(52, 3)[0], 0);
        assert!(preview.get_pixel(52, 3)[0] < 255);
        let actual = flatten(
            &zone.copy(&src).unwrap(),
            &board.commands(&ctx).unwrap(),
            &Cancellation::default(),
        )
        .unwrap();
        assert_eq!(preview.as_raw(), actual.as_raw());
        assert!(board.rendered(&src, Zone::new(6, 8, 180, 90)).is_none());
        assert!(
            board
                .rendered(&Arc::new(zone.copy(&src).unwrap()), zone)
                .is_none()
        );
        board.undo(false);
        assert!(board.rendered(&src, zone).is_none());
        assert_eq!(src.get_pixel(8, 9)[0], 0);
    }
}
