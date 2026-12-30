//! Settle at native screen resolution without delaying pan or wheel events.
use super::*;
use light_image_tool::{
    memory::{Pixels, PreparedDisplay},
    recognition::{Source, Zone},
};
use std::{sync::Weak, time::Duration};

#[derive(Default)]
pub(super) struct Screen {
    display: Weak<PreparedDisplay>,
    target: [u32; 2],
    changed: Option<Instant>,
    pending: Option<(Instant, tasks::Task<Arc<Pixels>>)>,
    ready: Option<Vec<Tile>>,
}

fn output_size(rect: Rect, ppp: f32, [w, h]: [u32; 2]) -> Option<[u32; 2]> {
    let [x, y] = [rect.width(), rect.height()].map(|v| (v * ppp).round() as u32);
    (x > 0
        && y > 0
        && x <= w
        && y <= h
        && (x < w || y < h)
        && u64::from(w) * u64::from(h) <= 24_000_000
        && u64::from(x) * u64::from(y) <= 9_000_000)
        .then_some([x, y])
}
impl Screen {
    pub(super) fn ready_size(&self) -> Option<[u32; 2]> {
        self.ready.as_ref().map(|_| self.target)
    }

    pub(super) fn clear(&mut self) {
        if let Some((_, job)) = &self.pending {
            job.cancel();
            if job.finished() {
                self.pending = None;
            }
        }
        self.ready = None;
        self.display = Weak::new();
        self.changed = None;
    }

    pub(super) fn for_view<'a>(
        &'a mut self,
        ctx: &egui::Context,
        source: &Source,
        rect: Rect,
        original: &'a [Tile],
    ) -> &'a [Tile] {
        let Some(size) = output_size(rect, ctx.pixels_per_point(), source.dimensions()) else {
            self.clear();
            return original;
        };
        let Some(first) = original.first() else {
            return original;
        };
        let id = Arc::downgrade(&first._display);
        if !self.display.ptr_eq(&id) || self.target != size {
            self.clear();
            self.display = id;
            self.target = size;
            self.changed = Some(Instant::now());
        }
        if let Some((started, job)) = &self.pending {
            if !job.finished() {
                // Fast initial feedback; don't keep a static window rendering
                // at animation speed while a large resize is still in flight.
                let delay = (started.elapsed() / 2)
                    .clamp(Duration::from_millis(46), Duration::from_millis(300));
                ctx.request_repaint_after(delay);
                return original;
            }
            let Some(result) = job.poll(ctx) else {
                return original;
            };
            self.pending = None;
            // A changed key invalidates even a worker which finished just
            // before cancellation. No stale pixels may be presented.
            if self.changed.is_none() {
                self.ready = result.and_then(|preview| tasks::tiles(ctx, &preview)).ok();
            }
        }
        if let Some(start) = self.changed {
            if let Some(wait) = Duration::from_millis(105).checked_sub(start.elapsed()) {
                ctx.request_repaint_after(wait);
            } else {
                self.changed = None;
                let image = source.clone();
                let task = tasks::Task::spawn(ctx, move |cancel| {
                    cancel.check()?;
                    let [w, h] = image.dimensions();
                    let pixels = match image {
                        Source::Image(pixels) => pixels,
                        frozen => Arc::new(frozen.copy(Zone::new(0, 0, w, h))?),
                    };
                    let [width, height] = size;
                    let preview =
                        edit::apply(&pixels, &EditOp::ResizeText { width, height }, cancel)?;
                    preview.prepare_display(cancel)?;
                    Ok(Arc::new(preview))
                });
                self.pending = Some((Instant::now(), task));
            }
        }
        self.ready.as_deref().unwrap_or(original)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_is_budgeted_and_respects_physical_resolution() {
        let rect = |w, h| Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
        assert_eq!(
            output_size(rect(511.2, 319.9), 1.5, [1440, 920]),
            Some([767, 480])
        );
        assert_eq!(output_size(rect(720., 460.), 2., [1440, 920]), None);
        assert_eq!(output_size(rect(1000., 1200.), 1., [600, 720]), None);
        assert_eq!(output_size(rect(4500., 4000.), 1., [5000, 4200]), None);
        assert_eq!(output_size(rect(400., 300.), 1., [9000, 5000]), None);
    }
}
