use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    New,
    Move,
    Resize(i8, i8),
}
#[derive(Clone, Copy)]
struct Drag {
    kind: Hit,
    at: Pos2,
    initial: Zone,
    moved: bool,
}
#[derive(Default)]
pub(super) struct Selection {
    pub zone: Option<Zone>,
    drag: Option<Drag>,
}
fn hit(rect: Rect, pos: Pos2) -> Hit {
    if !rect.expand(6.).contains(pos) {
        return Hit::New;
    }
    let side = |v: f32, a: f32, b: f32| {
        if (v - a).abs().min((v - b).abs()) > 6. {
            0
        } else if v < (a + b) / 2. {
            -1
        } else {
            1
        }
    };
    match (
        side(pos.x, rect.left(), rect.right()),
        side(pos.y, rect.top(), rect.bottom()),
    ) {
        (0, 0) => Hit::Move,
        (x, y) => Hit::Resize(x, y),
    }
}
fn adjusted(r: Zone, size: [u32; 2], kind: Hit, delta: Vec2) -> Zone {
    let axis = |p: u32, n: u32, limit: u32, d: f32, side: i8| {
        let d = d.round() as i32;
        if kind == Hit::Move {
            return (p.saturating_add_signed(d).min(limit - n), n);
        }
        if side < 0 {
            let a = p.saturating_add_signed(d).min(p + n - 1);
            (a, p + n - a)
        } else if side > 0 {
            (p, n.saturating_add_signed(d).clamp(1, limit - p))
        } else {
            (p, n)
        }
    };
    let (i, j) = if let Hit::Resize(i, j) = kind {
        (i, j)
    } else {
        (0, 0)
    };
    let (x, w) = axis(r.x, r.w, size[0], delta.x, i);
    let (y, h) = axis(r.y, r.h, size[1], delta.y, j);
    Zone::new(x, y, w, h)
}
impl Selection {
    pub fn set(&mut self, r: Option<Zone>) {
        self.zone = r;
        self.drag = None;
    }
    pub fn active(&self) -> bool {
        self.drag.is_some()
    }
    pub fn inside(&self, map: Map, pos: Pos2) -> bool {
        self.zone
            .is_some_and(|z| hit(map.project(z), pos) == Hit::Move)
    }
    pub fn key(&mut self, ctx: &egui::Context, size: [u32; 2]) {
        let Some(r) = self.zone else { return };
        ctx.input(|i| {
            let delta = Vec2::new(
                i.key_pressed(egui::Key::ArrowRight) as i32 as f32
                    - i.key_pressed(egui::Key::ArrowLeft) as i32 as f32,
                i.key_pressed(egui::Key::ArrowDown) as i32 as f32
                    - i.key_pressed(egui::Key::ArrowUp) as i32 as f32,
            );
            let mode = if i.modifiers.shift {
                Hit::Resize(1, 1)
            } else {
                Hit::Move
            };
            self.zone = Some(adjusted(
                r,
                size,
                mode,
                delta * if i.modifiers.ctrl { 10. } else { 1. },
            ));
        });
    }
    pub fn interact(
        &mut self,
        ui: &egui::Ui,
        r: &egui::Response,
        map: Map,
        hover: Option<Zone>,
        outside_tools: bool,
        buttons: PrimaryButtons,
    ) {
        let ctx = ui.ctx();
        let Some(pos) = buttons
            .release
            .or_else(|| ctx.input(|i| i.pointer.latest_pos()))
        else {
            return;
        };
        let kind = |p| {
            self.zone
                .map(|z| hit(map.project(z), p))
                .unwrap_or(Hit::New)
        };
        if outside_tools && r.hovered() {
            ctx.set_cursor_icon(match kind(pos) {
                Hit::Move => egui::CursorIcon::Move,
                Hit::Resize(0, _) => egui::CursorIcon::ResizeVertical,
                Hit::Resize(_, 0) => egui::CursorIcon::ResizeHorizontal,
                Hit::Resize(a, b) if a == b => egui::CursorIcon::ResizeNwSe,
                Hit::Resize(..) => egui::CursorIcon::ResizeNeSw,
                _ => egui::CursorIcon::Crosshair,
            });
        }
        let down = ctx.input(|i| i.pointer.primary_down());
        let shift = buttons.modifiers.shift;
        if let Some(origin) = buttons
            .press
            .filter(|p| outside_tools && map.rect.contains(*p))
        {
            self.drag = Some(Drag {
                kind: kind(origin),
                at: map.point(origin),
                initial: self.zone.unwrap_or(Zone::new(0, 0, 1, 1)),
                moved: false,
            });
        }
        if let Some(d) = &mut self.drag {
            let mut delta = map.point(buttons.release.unwrap_or(pos)) - d.at;
            d.moved |= delta.abs().max_elem() >= 2.;
            if d.moved {
                if shift && d.kind == Hit::Move {
                    if delta.x.abs() >= delta.y.abs() {
                        delta.y = 0.;
                    } else {
                        delta.x = 0.;
                    }
                }
                let mut start = d.at;
                if shift && d.kind == Hit::New {
                    let max = Vec2::new(map.size[0] as f32, map.size[1] as f32);
                    start =
                        Pos2::new(d.at.x.round(), d.at.y.round()).clamp(Pos2::ZERO, max.to_pos2());
                    let room = |i| {
                        if delta[i] < 0. {
                            start[i]
                        } else {
                            max[i] - start[i]
                        }
                    };
                    let side = delta.abs().max_elem().round().min(room(0)).min(room(1));
                    delta = Vec2::new(side.copysign(delta.x), side.copysign(delta.y));
                }
                self.zone = if d.kind == Hit::New {
                    map.region(start, start + delta)
                } else {
                    Some(adjusted(d.initial, map.size, d.kind, delta))
                };
            } else if buttons.release.is_some() && d.kind == Hit::New {
                self.zone = hover;
            }
        }
        if !down {
            self.drag = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drag_handles_never_invert_or_shrink_during_a_move() {
        let r = Zone::new(11, 27, 50, 20);
        assert_eq!(
            adjusted(r, [200, 70], Hit::Move, Vec2::new(-80., 990.)),
            Zone::new(0, 50, 50, 20)
        );
        assert_eq!(
            adjusted(r, [200, 70], Hit::Resize(-1, 1), Vec2::new(88., 5.)),
            Zone::new(60, 27, 1, 25)
        );
        assert_eq!(
            adjusted(r, [200, 70], Hit::Resize(0, -1), Vec2::new(-88., -6.)),
            Zone::new(11, 21, 50, 26)
        );
    }
}
