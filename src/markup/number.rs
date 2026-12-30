//! Numbered stamps share the same glyph coverage as text annotations.
//! Pixel positions below refer to the output image, independently of DPI.
use super::*;

fn foreground([r, g, b]: [u8; 3]) -> [u8; 3] {
    if 299 * r as u32 + 587 * g as u32 + 114 * b as u32 > 154_000 {
        [21, 34, 47]
    } else {
        [255; 3]
    }
}

fn font_size(diameter: u32, text: &str) -> u32 {
    (diameter * if text.len() < 3 { 62 } else { 43 } / 100).max(6)
}

pub(super) fn origin(center: Point, diameter: u32, size: Point) -> Point {
    std::array::from_fn(|i| {
        center[i]
            .saturating_sub(diameter / 2)
            .min(size[i].saturating_sub(diameter))
    })
}

pub(super) fn draw(p: &egui::Painter, rect: Rect, layer: &Layer) {
    let fg = foreground(layer.color);
    let rgb = |c: [u8; 3]| Color32::from_rgb(c[0], c[1], c[2]);
    let d = rect.size().min_elem();
    let edge = (d * 0.045).max(0.5);
    p.circle(
        rect.center(),
        (d - edge).max(0.) * 0.5,
        rgb(layer.color),
        Stroke::new(edge, rgb(fg)),
    );
    let size = d * font_size(layer.width, &layer.text) as f32 / layer.width as f32;
    p.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        &layer.text,
        egui::FontId::proportional(size.max(2.)),
        rgb(fg),
    );
}

pub(super) fn marks(ctx: &egui::Context, layer: &Layer) -> Result<Vec<Mark>> {
    let diameter = layer.width;
    let side = diameter as usize;
    let mid = side as f32 / 2.;
    let mut face = vec![0u8; side * side];
    let mut ink = face.clone();
    let edge = (side as f32 * 0.045).max(1.);
    for y in 0..side {
        for x in 0..side {
            let dist = (x as f32 + 0.5 - mid).hypot(y as f32 + 0.5 - mid);
            let alpha = (mid + 0.5 - dist).clamp(0., 1.);
            face[y * side + x] = (alpha * 255.).round() as u8;
            ink[y * side + x] =
                (alpha * (dist - mid + edge + 0.5).clamp(0., 1.) * 255.).round() as u8;
        }
    }
    let Shape::Text {
        stride, coverage, ..
    } = annotation_ui::text_shape(ctx, &layer.text, [0, 0], font_size(diameter, &layer.text))?
    else {
        unreachable!()
    };
    // Center the actual digit ink, including the side bearings of "1".
    let mut first = [stride, coverage.len() / stride];
    let mut last = [0, 0];
    for (idx, alpha) in coverage.iter().enumerate() {
        if *alpha != 0 {
            first[0] = first[0].min(idx % stride);
            first[1] = first[1].min(idx / stride);
            last[0] = last[0].max(idx % stride);
            last[1] = last[1].max(idx / stride);
        }
    }
    if first[0] > last[0] {
        return Err(ToolError::Invalid("无法显示序号，请增大直径".into()));
    }
    let w = (last[0] + 1 - first[0]).min(side);
    let h = (last[1] + 1 - first[1]).min(side);
    for y in 0..h {
        for x in 0..w {
            let src = coverage[(y + first[1]) * stride + x + first[0]];
            let dest = (y + (side - h) / 2) * side + x + (side - w) / 2;
            ink[dest] = ink[dest].max(src);
        }
    }
    let mask = |data: Vec<u8>, color| Mark {
        color,
        width: 1,
        shape: Shape::Text {
            at: layer.points[0],
            stride: side,
            coverage: data.into(),
        },
    };
    Ok(vec![
        mask(face, layer.color),
        mask(ink, foreground(layer.color)),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamp_is_round_and_readable_on_both_light_and_dark_fills() {
        assert_eq!(origin([5, 40], 32, [88, 45]), [0, 13]);
        let ctx = egui::Context::default();
        let mut frame = ctx.run_ui(Default::default(), |ui| {
            for (text, bg) in [("1", [235, 70, 54]), ("21", [255; 3]), ("128", [20; 3])] {
                let layer = Layer {
                    brush: Default::default(),
                    tool: Tool::Number,
                    color: bg,
                    width: 40,
                    text: text.into(),
                    points: vec![[3, 4]],
                };
                assert_eq!(layer.rect(), [3, 4, 40, 40]);
                let mut pixels = image::RgbaImage::new(45, 47);
                for command in marks(ui.ctx(), &layer).unwrap() {
                    command
                        .render(&mut pixels, &Cancellation::default())
                        .unwrap();
                }
                assert_eq!(pixels.get_pixel(3, 4)[3], 0);
                assert_eq!(pixels.get_pixel(23, 9).0[..3], bg);
                let fg = foreground(bg);
                assert!((15..31).any(|x| (15..31).any(|y| pixels.get_pixel(x, y).0[..3] == fg)));
            }
        });
        frame.textures_delta.clear();
    }

    #[test]
    fn removing_a_number_renumbers_the_remaining_steps_and_is_undoable() {
        let mut board = Board::default();
        for n in 1..=3 {
            board.layers.push(Layer {
                brush: Default::default(),
                tool: Tool::Number,
                color: [20; 3],
                width: 32,
                text: n.to_string(),
                points: vec![[n, 0]],
            });
        }
        board.selected = Some(1);
        board.remove();
        assert_eq!(board.layers[1].text, "2");
        assert_eq!(board.layers[1].points[0], [3, 0]);
        board.undo(false);
        assert_eq!(board.layers[2].text, "3");
        assert_eq!(board.layers[1].points[0], [2, 0]);
    }
}
