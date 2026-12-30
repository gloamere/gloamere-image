//! Marks are applied to a copy in image coordinates. The editor and exporters use
//! the resulting pixels, so a saved copy has no dependence on the UI or font files.
use crate::{Cancellation, Result, ToolError};
use image::{Rgba, RgbaImage};
use std::sync::Arc;

mod brush;
pub use brush::BrushKind;

pub type Point = [u32; 2];
pub const MAX_POINTS: usize = 8192;

#[derive(Clone, Debug)]
pub enum Shape {
    Arrow(Point, Point),
    Rectangle([u32; 4]),
    Pen(Vec<Point>),
    Brush {
        points: Vec<Point>,
        kind: BrushKind,
        opacity: u8,
    },
    Highlight([u32; 4]),
    Cover([u32; 4]),
    Blur([u32; 4]),
    Mosaic([u32; 4]),
    Text {
        at: Point,
        stride: usize,
        coverage: Arc<[u8]>,
    },
}
#[derive(Clone, Debug)]
pub struct Mark {
    pub shape: Shape,
    pub color: [u8; 3],
    pub width: u32,
}

fn invalid() -> ToolError {
    ToolError::Invalid("标注范围、笔宽或文字数据无效".into())
}

fn blend(dst: &mut Rgba<u8>, rgb: [u8; 3], alpha: u8) {
    if alpha == 0 {
        return;
    }
    if alpha == 255 {
        *dst = Rgba([rgb[0], rgb[1], rgb[2], 255]);
        return;
    }
    let foreground = u32::from(alpha) * 255;
    let background = u32::from(dst[3]) * (255 - u32::from(alpha));
    let total = foreground + background;
    for i in 0..3 {
        dst[i] = ((u32::from(rgb[i]) * foreground + u32::from(dst[i]) * background + total / 2)
            / total) as u8;
    }
    dst[3] = ((total + 127) / 255) as u8;
}

pub fn arrow_wings(a: Point, b: Point, width: u32) -> [[f32; 2]; 2] {
    let dx = b[0] as f32 - a[0] as f32;
    let dy = b[1] as f32 - a[1] as f32;
    let len = dx.hypot(dy).max(1.);
    let scale = (width as f32 * 4.0).max(10.).min(len * 0.45) / len;
    [-0.52, 0.52].map(|sign| {
        [
            b[0] as f32 - (dx + dy * sign) * scale,
            b[1] as f32 - (dy - dx * sign) * scale,
        ]
    })
}

impl Mark {
    pub fn render(&self, image: &mut RgbaImage, cancel: &Cancellation) -> Result<()> {
        self.render_over(image, None, cancel)
    }
    pub fn render_over(
        &self,
        image: &mut RgbaImage,
        backdrop: Option<(&RgbaImage, Point)>,
        cancel: &Cancellation,
    ) -> Result<()> {
        cancel.check()?;
        let (w, h) = image.dimensions();
        let inside = |p: &Point| p[0] < w && p[1] < h;
        if !(1..=128).contains(&self.width) {
            return Err(invalid());
        }
        let point = |p: Point| p.map(|v| v as f32);
        match &self.shape {
            Shape::Brush {
                points,
                kind,
                opacity,
            } => self.brush(image, points, *kind, *opacity, backdrop, cancel)?,
            Shape::Pen(points) => {
                if points.is_empty() || points.len() > MAX_POINTS || !points.iter().all(inside) {
                    return Err(invalid());
                }
                if points.len() == 1 {
                    self.segment(image, point(points[0]), point(points[0]), cancel)?;
                }
                for pair in points.windows(2) {
                    self.segment(image, point(pair[0]), point(pair[1]), cancel)?;
                }
            }
            Shape::Arrow(a, b) => {
                if !inside(a) || !inside(b) || a == b {
                    return Err(invalid());
                }
                self.segment(image, point(*a), point(*b), cancel)?;
                for wing in arrow_wings(*a, *b, self.width) {
                    self.segment(image, point(*b), wing, cancel)?;
                }
            }
            Shape::Text {
                at: [x, y],
                stride,
                coverage,
            } => {
                if *stride == 0
                    || *stride > 8192
                    || coverage.is_empty()
                    || coverage.len() > *stride * 512
                    || !coverage.len().is_multiple_of(*stride)
                    || !inside(&[*x, *y])
                {
                    return Err(invalid());
                }
                let mut ink = false;
                for (j, row) in coverage
                    .chunks_exact(*stride)
                    .take((h - y) as usize)
                    .enumerate()
                {
                    cancel.check()?;
                    for (i, &a) in row.iter().take((w - x) as usize).enumerate() {
                        ink |= a > 0;
                        blend(
                            image.get_pixel_mut(x + i as u32, y + j as u32),
                            self.color,
                            a,
                        );
                    }
                }
                if !ink {
                    return Err(ToolError::Invalid(
                        "文字超出画布，请将落点向左上方移动".into(),
                    ));
                }
            }
            Shape::Rectangle(bounds)
            | Shape::Mosaic(bounds)
            | Shape::Highlight(bounds)
            | Shape::Cover(bounds)
            | Shape::Blur(bounds) => {
                let [x, y, width, height] = *bounds;
                let right = x
                    .checked_add(width)
                    .filter(|&r| r <= w && r > x)
                    .ok_or_else(invalid)?;
                let bottom = y
                    .checked_add(height)
                    .filter(|&b| b <= h && b > y)
                    .ok_or_else(invalid)?;
                match self.shape {
                    Shape::Rectangle(_) => {
                        let corners = [
                            [x, y],
                            [right - 1, y],
                            [right - 1, bottom - 1],
                            [x, bottom - 1],
                            [x, y],
                        ];
                        for pair in corners.windows(2) {
                            self.segment(image, point(pair[0]), point(pair[1]), cancel)?;
                        }
                    }
                    Shape::Blur(_) => {
                        let _scratch =
                            crate::memory::reserve(crate::memory::rgba_bytes(width, height) * 6)?;
                        let mut part =
                            image::imageops::crop_imm(image, x, y, width, height).to_image();
                        // The blur kernel expects premultiplied alpha. Transparent
                        // RGB must never tint text, cutouts or pasted screenshots.
                        let alpha = part.pixels().any(|p| p[3] != 255);
                        if alpha {
                            scale_alpha(&mut part, true, cancel)?;
                        }
                        let mut blurred =
                            image::imageops::fast_blur(&part, self.width.clamp(2, 48) as f32);
                        if alpha {
                            scale_alpha(&mut blurred, false, cancel)?;
                        }
                        cancel.check()?;
                        image::imageops::replace(image, &blurred, x as i64, y as i64);
                    }
                    Shape::Cover(_) | Shape::Highlight(_) => {
                        for j in y..bottom {
                            cancel.check()?;
                            for i in x..right {
                                blend(
                                    image.get_pixel_mut(i, j),
                                    self.color,
                                    if matches!(self.shape, Shape::Cover(_)) {
                                        255
                                    } else {
                                        96
                                    },
                                );
                            }
                        }
                    }
                    _ => {
                        let step = self.width.max(2);
                        for j in (y..bottom).step_by(step as usize) {
                            cancel.check()?;
                            for i in (x..right).step_by(step as usize) {
                                mosaic(image, i, j, (i + step).min(right), (j + step).min(bottom));
                            }
                        }
                    }
                }
            }
        }
        cancel.check()
    }

    fn segment(
        &self,
        image: &mut RgbaImage,
        start: [f32; 2],
        end: [f32; 2],
        cancel: &Cancellation,
    ) -> Result<()> {
        self.coverage(
            [image.width(), image.height()],
            start,
            end,
            cancel,
            |x, y, alpha| {
                blend(image.get_pixel_mut(x, y), self.color, alpha);
            },
        )
    }

    fn coverage(
        &self,
        size: Point,
        start: [f32; 2],
        end: [f32; 2],
        cancel: &Cancellation,
        mut plot: impl FnMut(u32, u32, u8),
    ) -> Result<()> {
        cancel.check()?;
        // Walk the dominant axis. Even a diagonal across a very large image only
        // touches a narrow band of pixels on either side of the segment.
        let flip = (end[1] - start[1]).abs() > (end[0] - start[0]).abs();
        let axes = |v: [f32; 2]| if flip { [v[1], v[0]] } else { v };
        let [a, b] = axes(start);
        let [u, v] = axes(end);
        let [w, h] = axes(size.map(|v| v as f32));
        let (dx, dy) = (u - a, v - b);
        let den = (dx * dx + dy * dy).max(f32::EPSILON);
        let radius = (self.width as f32 + 1.) * 0.5;
        let slope = if dx == 0. { 0. } else { dy / dx };
        for x in ((a.min(u) - radius).floor().max(0.) as u32)
            ..=((a.max(u) + radius).ceil().min(w - 1.) as u32)
        {
            if x % 512 == 0 {
                cancel.check()?;
            }
            let center = b + (x as f32 - a).clamp(dx.min(0.), dx.max(0.)) * slope;
            for y in ((center - 2. * radius).floor().max(0.) as u32)
                ..=((center + 2. * radius).ceil().min(h - 1.) as u32)
            {
                let (px, py) = (x as f32 - a, y as f32 - b);
                let t = ((px * dx + py * dy) / den).clamp(0., 1.);
                let dist = (px - t * dx).hypot(py - t * dy);
                if dist < radius {
                    let (i, j) = if flip { (y, x) } else { (x, y) };
                    plot(i, j, ((radius - dist).min(1.) * 255.).round() as u8);
                }
            }
        }
        Ok(())
    }
}

fn scale_alpha(image: &mut RgbaImage, multiply: bool, cancel: &Cancellation) -> Result<()> {
    for row in image.rows_mut() {
        cancel.check()?;
        for p in row {
            let a = u32::from(p[3]);
            if a == 255 {
                continue;
            }
            for c in &mut p.0[..3] {
                let n = u32::from(*c);
                *c = if a == 0 {
                    0
                } else if multiply {
                    ((n * a + 127) / 255) as u8
                } else {
                    ((n * 255 + a / 2) / a).min(255) as u8
                };
            }
        }
    }
    Ok(())
}

fn mosaic(image: &mut RgbaImage, x: u32, y: u32, right: u32, bottom: u32) {
    let mut sum = [0_u32; 4];
    for j in y..bottom {
        for i in x..right {
            let p = image.get_pixel(i, j);
            let a = u32::from(p[3]);
            for k in 0..3 {
                sum[k] += u32::from(p[k]) * a;
            }
            sum[3] += a;
        }
    }
    let count = (right - x) * (bottom - y);
    let channel = |k: usize| ((sum[k] + sum[3] / 2) / sum[3].max(1)) as u8;
    let color = Rgba([
        channel(0),
        channel(1),
        channel(2),
        ((sum[3] + count / 2) / count) as u8,
    ]);
    for j in y..bottom {
        for i in x..right {
            image.put_pixel(i, j, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::{EditOp, apply};

    fn draw(image: &RgbaImage, shape: Shape) -> crate::memory::Pixels {
        apply(
            image,
            &EditOp::Annotate(Mark {
                shape,
                width: 2,
                color: [255, 30, 10],
            }),
            &Cancellation::default(),
        )
        .unwrap()
    }
    #[test]
    fn pen_arrow_and_box_keep_the_source_and_do_not_fill_the_box_interior() {
        let original = RgbaImage::from_pixel(40, 40, Rgba([255; 4]));
        let arrow = draw(&original, Shape::Arrow([3, 16], [30, 16]));
        let line = draw(&original, Shape::Pen(vec![[3, 16], [30, 16], [30, 28]]));
        assert_eq!(line.get_pixel(30, 24).0, [255, 30, 10, 255]);
        assert_eq!(arrow.get_pixel(19, 16).0, [255, 30, 10, 255]);
        assert!(arrow.pixels().filter(|p| p[1] < 120).count() > 50);
        let rect = draw(&original, Shape::Rectangle([8, 7, 16, 14]));
        assert_eq!(rect.get_pixel(8, 7).0, [255, 30, 10, 255]);
        assert_eq!(rect.get_pixel(16, 12).0, [255; 4]);
        assert!(original.pixels().all(|p| p.0 == [255; 4]));
    }
    #[test]
    fn transparent_text_does_not_tint_a_blur_or_reappear_in_its_alpha() {
        let mut src = RgbaImage::from_pixel(32, 20, Rgba([240, 0, 0, 0]));
        for x in 14..18 {
            for y in 5..15 {
                src.put_pixel(x, y, Rgba([0, 0, 255, 255]));
            }
        }
        let out = draw(&src, Shape::Blur([2, 1, 28, 18]));
        assert_eq!(out.get_pixel(0, 0), src.get_pixel(0, 0));
        assert_eq!(out.get_pixel(2, 1).0, [0; 4]);
        assert!(out.get_pixel(14, 10)[3] > 0);
        for x in 2..30 {
            for y in 1..19 {
                assert_eq!(out.get_pixel(x, y)[0], 0);
            }
        }
    }
    #[test]
    fn mosaic_averages_only_its_region_and_never_leaks_hidden_rgb() {
        let mut image = RgbaImage::from_pixel(12, 9, Rgba([240, 0, 0, 0]));
        image.put_pixel(3, 3, Rgba([0, 255, 0, 255]));
        let out = draw(&image, Shape::Mosaic([3, 3, 3, 3]));
        assert_eq!(out.get_pixel(3, 3).0, [0, 255, 0, 64]);
        assert_eq!(out.get_pixel(4, 4), out.get_pixel(3, 3));
        assert_eq!(out.get_pixel(2, 3), image.get_pixel(2, 3));
        assert_eq!(out.get_pixel(5, 5).0, [0, 0, 0, 0]);
    }
    #[test]
    fn highlight_and_text_blend_coverage_and_clip_at_edges() {
        let image = RgbaImage::from_pixel(10, 10, Rgba([0, 0, 0, 255]));
        let highlighted = draw(&image, Shape::Highlight([3, 4, 5, 2]));
        assert!(matches!(highlighted.get_pixel(4, 4)[0], 80..=130));
        assert_eq!(highlighted.get_pixel(3, 6), image.get_pixel(3, 6));
        let out = draw(
            &image,
            Shape::Text {
                at: [8, 9],
                stride: 3,
                coverage: vec![255, 100, 255, 255, 0, 255].into(),
            },
        );
        assert_eq!(out.get_pixel(8, 9).0, [255, 30, 10, 255]);
        assert_eq!(out.get_pixel(9, 9)[0], 100);
        assert_eq!(out.get_pixel(0, 9), image.get_pixel(0, 9));
    }
    #[test]
    fn invalid_and_cancelled_marks_do_not_publish() {
        let mut image = RgbaImage::new(20, 20);
        let op = Mark {
            shape: Shape::Mosaic([u32::MAX, 0, 8, 9]),
            color: [1; 3],
            width: 0,
        };
        assert!(op.render(&mut image, &Cancellation::default()).is_err());
        let cancel = Cancellation::default();
        cancel.cancel();
        assert!(matches!(
            op.render(&mut image, &cancel),
            Err(ToolError::Cancelled)
        ));
    }
}
