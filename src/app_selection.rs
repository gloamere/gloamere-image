//! Physical source pixels and logical viewport geometry shared by OCR and screen capture.
use super::*;
use light_image_tool::recognition::Zone;

/// The cursor may already be elsewhere when a complete press / move /
/// release sequence first reaches the UI thread.
#[derive(Clone, Copy, Default)]
pub(super) struct PrimaryButtons {
    pub press: Option<Pos2>,
    pub release: Option<Pos2>,
    pub modifiers: egui::Modifiers,
}
impl PrimaryButtons {
    pub fn read(input: &egui::InputState) -> Self {
        let mut buttons = Self {
            modifiers: input.modifiers,
            ..Self::default()
        };
        for event in &input.events {
            if let egui::Event::PointerButton {
                button: egui::PointerButton::Primary,
                pos,
                pressed,
                modifiers,
            } = event
            {
                if *pressed {
                    buttons.press = Some(*pos);
                    buttons.release = None;
                } else {
                    buttons.release = Some(*pos);
                }
                buttons.modifiers = *modifiers;
            }
        }
        buttons
    }
}

#[derive(Clone, Copy)]
pub(super) struct Map {
    pub(super) rect: Rect,
    pub(super) size: [u32; 2],
}

impl Map {
    pub(super) fn point(self, pos: Pos2) -> Pos2 {
        Pos2::new(
            (pos.x - self.rect.left()) * self.size[0] as f32 / self.rect.width(),
            (pos.y - self.rect.top()) * self.size[1] as f32 / self.rect.height(),
        )
    }
    pub(super) fn project(self, area: Zone) -> Rect {
        let pixel = self.rect.size() / Vec2::new(self.size[0] as f32, self.size[1] as f32);
        Rect::from_min_max(
            self.rect.min + pixel * Vec2::new(area.x as f32, area.y as f32),
            self.rect.min + pixel * Vec2::new(area.right() as f32, area.bottom() as f32),
        )
    }
    pub(super) fn region(self, start: Pos2, end: Pos2) -> Option<Zone> {
        let a = start.min(end);
        let b = start.max(end);
        let (x, y) = (a.x.floor() as u32, a.y.floor() as u32);
        Zone::new(
            x,
            y,
            (b.x.ceil() as u32).saturating_sub(x),
            (b.y.ceil() as u32).saturating_sub(y),
        )
        .clipped(self.size)
    }
}

pub(super) fn shade(p: &egui::Painter, outside: Rect, hole: Rect) {
    let r = outside.intersect(hole);
    let dim = Color32::from_black_alpha(85);
    if !r.is_positive() {
        return;
    }
    for rect in [
        Rect::from_min_max(
            outside.min,
            outside.right_top() + Vec2::new(0., r.top() - outside.top()),
        ),
        Rect::from_min_max(Pos2::new(outside.left(), r.bottom()), outside.max),
        Rect::from_min_max(Pos2::new(outside.left(), r.top()), r.left_bottom()),
        Rect::from_min_max(r.right_top(), Pos2::new(outside.right(), r.bottom())),
    ] {
        p.rect_filled(rect, 0., dim);
    }
}

pub(super) fn popup_rect(area: Rect, anchor: Rect, width: f32, height: f32) -> Rect {
    let margin = 6.;
    let w = width.min((area.width() - 2. * margin).max(1.));
    let x = (anchor.center().x - w * 0.5)
        .min(area.right() - margin - w)
        .max(area.left() + margin);
    let y = if anchor.bottom() + height + 16. <= area.bottom() {
        anchor.bottom() + 9.
    } else if anchor.top() - height - 9. >= area.top() + margin {
        anchor.top() - height - 9.
    } else {
        area.bottom() - height - margin
    };
    Rect::from_min_size(
        Pos2::new(x, y.max(area.top() + margin)),
        Vec2::new(w, height),
    )
}
