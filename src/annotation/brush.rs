//! Brush coverage is accumulated once per stroke. Closely sampled points and
//! self-intersections therefore do not make a translucent stroke darker.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BrushKind {
    #[default]
    Ink,
    Marker,
    Line,
    Eraser,
}

impl Mark {
    pub(super) fn brush(
        &self,
        image: &mut RgbaImage,
        points: &[Point],
        kind: BrushKind,
        opacity: u8,
        backdrop: Option<(&RgbaImage, Point)>,
        cancel: &Cancellation,
    ) -> Result<()> {
        let (w, h) = image.dimensions();
        if points.is_empty()
            || points.len() > MAX_POINTS
            || opacity == 0
            || points.iter().any(|&[x, y]| x >= w || y >= h)
        {
            return Err(invalid());
        }
        let original = if kind == BrushKind::Eraser {
            let (base, [x, y]) =
                backdrop.ok_or_else(|| ToolError::Invalid("没有可擦除的标注".into()))?;
            if w > base.width().saturating_sub(x) || h > base.height().saturating_sub(y) {
                return Err(invalid());
            }
            Some((base, x, y))
        } else {
            None
        };
        let pad = self.width.div_ceil(2) + 1;
        let [mut x, mut y] = points[0];
        let (mut end_x, mut end_y) = (x, y);
        for &[a, b] in points {
            x = x.min(a);
            y = y.min(b);
            end_x = end_x.max(a);
            end_y = end_y.max(b);
        }
        x = x.saturating_sub(pad);
        y = y.saturating_sub(pad);
        let width = end_x.saturating_add(pad + 1).min(w) - x;
        let height = end_y.saturating_add(pad + 1).min(h) - y;
        let len = u64::from(width) * u64::from(height);
        let _budget = crate::memory::reserve(len)?;
        let mut coverage = vec![0u8; len as usize];
        let mut last = points[0];
        for &point in points.iter().skip(usize::from(points.len() > 1)) {
            self.coverage(
                [w, h],
                last.map(|v| v as f32),
                point.map(|v| v as f32),
                cancel,
                |i, j, a| {
                    let pixel = &mut coverage[((j - y) * width + i - x) as usize];
                    *pixel = (*pixel).max(a);
                },
            )?;
            last = point;
        }
        for (j, row) in coverage.chunks_exact(width as usize).enumerate() {
            cancel.check()?;
            for (i, &alpha) in row.iter().enumerate() {
                if alpha == 0 {
                    continue;
                }
                let (i, j) = (x + i as u32, y + j as u32);
                let dst = image.get_pixel_mut(i, j);
                if let Some((base, ox, oy)) = original {
                    restore(dst, *base.get_pixel(ox + i, oy + j), alpha);
                } else {
                    let color = if kind == BrushKind::Marker {
                        // Multiply keeps black text legible on a highlighted line.
                        std::array::from_fn(|k| {
                            let background = u32::from(dst[k]) * u32::from(dst[3]) / 255 + 255
                                - u32::from(dst[3]);
                            ((background * u32::from(self.color[k]) + 127) / 255) as u8
                        })
                    } else {
                        self.color
                    };
                    blend(
                        dst,
                        color,
                        ((u16::from(alpha) * u16::from(opacity) + 127) / 255) as u8,
                    );
                }
            }
        }
        cancel.check()
    }
}

fn restore(dst: &mut Rgba<u8>, original: Rgba<u8>, coverage: u8) {
    if coverage == 255 {
        *dst = original;
        return;
    }
    let keep = (255 - u32::from(coverage)) * u32::from(dst[3]);
    let back = u32::from(coverage) * u32::from(original[3]);
    let total = keep + back;
    if total == 0 {
        *dst = original;
        return;
    }
    for i in 0..3 {
        dst[i] =
            ((u32::from(dst[i]) * keep + u32::from(original[i]) * back + total / 2) / total) as u8;
    }
    dst[3] = ((total + 127) / 255) as u8;
}

#[cfg(test)]
mod tests {
    use super::*;
    fn stroke(kind: BrushKind, points: Vec<Point>) -> Mark {
        Mark {
            shape: Shape::Brush {
                kind,
                points,
                opacity: 128,
            },
            width: 5,
            color: [255, 200, 0],
        }
    }
    #[test]
    fn marker_is_one_coat_per_stroke_and_keeps_black_ink() {
        let mut src = RgbaImage::from_pixel(60, 24, Rgba([255; 4]));
        src.put_pixel(20, 10, Rgba([0, 0, 0, 255]));
        let q = Cancellation::default();
        stroke(
            BrushKind::Marker,
            vec![[5, 10], [45, 10], [30, 10], [35, 10]],
        )
        .render(&mut src, &q)
        .unwrap();
        assert_eq!(src.get_pixel(10, 10), src.get_pixel(32, 10));
        assert_eq!(src.get_pixel(20, 10).0, [0, 0, 0, 255]);
        assert_eq!(src.get_pixel(10, 10)[2], 127);
        assert_eq!(src.get_pixel(10, 14).0, [255; 4]);
    }
    #[test]
    fn eraser_only_restores_the_aligned_backdrop_including_alpha() {
        let orig = RgbaImage::from_fn(48, 48, |x, y| {
            Rgba([x as u8, y as u8, 76, if x == 14 { 0 } else { 131 }])
        });
        let mut copy = RgbaImage::from_pixel(25, 20, Rgba([49; 4]));
        let q = Cancellation::default();
        let erase = stroke(BrushKind::Eraser, vec![[0, 0], [24, 0]]);
        assert!(erase.render(&mut copy, &q).is_err());
        erase
            .render_over(&mut copy, Some((&orig, [8, 10])), &q)
            .unwrap();
        assert_eq!(copy.get_pixel(6, 0), orig.get_pixel(14, 10));
        assert_eq!(copy.get_pixel(0, 0), orig.get_pixel(8, 10));
        assert_eq!(copy.get_pixel(24, 0), orig.get_pixel(32, 10));
        assert_eq!(copy.get_pixel(0, 8).0, [49; 4]);
        assert!(
            erase
                .render_over(&mut copy, Some((&orig, [36, 10])), &q)
                .is_err()
        );
    }
    #[test]
    fn brush_dots_edges_and_long_segments_remain_in_bounds() {
        let mut img = RgbaImage::from_pixel(72, 90, Rgba([0; 4]));
        let q = Cancellation::default();
        for path in [
            vec![[0, 0]],
            vec![[71, 89], [34, 12], [68, 89], [32, 23]],
            vec![[3, 89], [67, 48]],
        ] {
            stroke(BrushKind::Ink, path).render(&mut img, &q).unwrap();
        }
        assert_eq!(img.get_pixel(0, 0).0, [255, 200, 0, 128]);
        assert_eq!(img.get_pixel(3, 89)[3], 128);
        assert!(
            stroke(BrushKind::Ink, vec![[72, 89]])
                .render(&mut img, &q)
                .is_err()
        );
        q.cancel();
        assert!(
            stroke(BrushKind::Ink, vec![[1, 1]])
                .render(&mut img, &q)
                .is_err()
        );
    }
}
