use super::*;
use image::{Pixel, imageops};
use std::sync::Arc;

#[derive(Clone)]
pub struct Stamp {
    pub graphic: Arc<Pixels>,
    pub width_percent: u32,
    pub opacity: u8,
    /// 0..8 in reading order, or 9 for a repeated watermark.
    pub anchor: u8,
    pub tilt: i32,
    pub spacing: u32,
}
impl PartialEq for Stamp {
    fn eq(&self, b: &Self) -> bool {
        Arc::ptr_eq(&self.graphic, &b.graphic)
            && self.width_percent == b.width_percent
            && self.opacity == b.opacity
            && self.anchor == b.anchor
            && self.tilt == b.tilt
            && self.spacing == b.spacing
    }
}
impl Stamp {
    pub fn text(alpha: &[u8], stride: usize, rgb: [u8; 3]) -> Result<Arc<Pixels>> {
        if stride == 0
            || !alpha.len().is_multiple_of(stride)
            || alpha.is_empty()
            || alpha.len() > 4_194_304
            || alpha.iter().all(|a| *a == 0)
        {
            return Err(invalid("文字水印内容无效"));
        }
        let mut budget = memory::reserve(alpha.len() as u64 * 4)?;
        let im = RgbaImage::from_fn(stride as u32, (alpha.len() / stride) as u32, |x, y| {
            Rgba([
                rgb[0],
                rgb[1],
                rgb[2],
                alpha[y as usize * stride + x as usize],
            ])
        });
        Pixels::from_reserved(im, &mut budget).map(Arc::new)
    }
    pub fn apply(&self, src: &RgbaImage, t: &Cancellation) -> Result<Pixels> {
        t.check()?;
        let (w, h) = src.dimensions();
        let (gw, gh) = self.graphic.dimensions();
        if w == 0
            || h == 0
            || gw == 0
            || gh == 0
            || self.anchor > 9
            || !(1..=100).contains(&self.opacity)
            || !(2..=100).contains(&self.width_percent)
        {
            return Err(invalid("请检查水印的尺寸、位置和透明度"));
        }
        let (sin, cos) = (self.tilt.clamp(-90, 90) as f32).to_radians().sin_cos();
        let (sw, sh) = (
            gw as f32 * cos.abs() + gh as f32 * sin.abs(),
            gw as f32 * sin.abs() + gh as f32 * cos.abs(),
        );
        let ratio = (w as f32 * (self.width_percent as f32 / 100.) / sw).min(h as f32 / sh);
        let side = |v: f32| ((v * ratio).round() as u32).max(1);
        let (tw, th) = (side(sw), side(sh));
        let (mw, mh) = (side(gw as f32), side(gh as f32));
        let mut budget = memory::reserve(
            memory::rgba_bytes(w, h)
                + memory::resize_extra(gw, gh, mw, mh)
                + memory::rgba_bytes(tw, th),
        )?;
        let scaled = imageops::resize(&**self.graphic, mw, mh, imageops::FilterType::Triangle);
        let mut mask = RgbaImage::new(tw, th);
        for (row, y) in mask.rows_mut().zip(0u32..) {
            t.check()?;
            for (dst, x) in row.zip(0u32..) {
                let (x, y) = (
                    x as f32 + 0.5 - tw as f32 / 2.,
                    y as f32 + 0.5 - th as f32 / 2.,
                );
                let (i, j) = (
                    x * cos + y * sin + mw as f32 / 2.,
                    y * cos - x * sin + mh as f32 / 2.,
                );
                if (0.0..mw as f32).contains(&i) && (0.0..mh as f32).contains(&j) {
                    let mut p = *scaled.get_pixel(i as u32, j as u32);
                    p[3] = ((u16::from(p[3]) * u16::from(self.opacity) + 50) / 100) as u8;
                    *dst = p;
                }
            }
        }
        let mut result = src.clone();
        let mut place = |dx: i32, dy: i32| -> Result<()> {
            for (y, line) in mask.rows().enumerate() {
                t.check()?;
                let target = dy + y as i32;
                if !(0..h as i32).contains(&target) {
                    continue;
                }
                for (x, p) in line.enumerate() {
                    let left = dx + x as i32;
                    if p[3] != 0 && (0..w as i32).contains(&left) {
                        result.get_pixel_mut(left as u32, target as u32).blend(p);
                    }
                }
            }
            Ok(())
        };
        let gap = (w.min(h) * self.spacing.min(40) / 100).max(1);
        if self.anchor == 9 {
            let (sx, sy) = (tw + gap, th + gap);
            for row in 0..h.div_ceil(sy) {
                let shift = if row % 2 == 1 { sx / 2 } else { 0 };
                for col in 0..=w.div_ceil(sx) {
                    place((sx * col) as i32 - shift as i32, (row * sy) as i32)?;
                }
            }
        } else {
            let axis = |i: u8, left: u32| match i {
                0 => gap.min(left / 2),
                1 => left / 2,
                _ => left - gap.min(left / 2),
            };
            place(
                axis(self.anchor % 3, w.saturating_sub(tw)) as i32,
                axis(self.anchor / 3, h.saturating_sub(th)) as i32,
            )?;
        }
        Pixels::from_reserved(result, &mut budget)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_and_corner_marks_use_straight_alpha() {
        let src = RgbaImage::from_pixel(100, 90, Rgba([0, 0, 0, 0]));
        let logo = Stamp::text(&[255; 8], 4, [80, 120, 200]).unwrap();
        let mut stamp = Stamp {
            graphic: logo,
            width_percent: 20,
            opacity: 50,
            anchor: 8,
            tilt: 0,
            spacing: 5,
        };
        let t = Cancellation::default();
        let p = stamp.apply(&src, &t).unwrap();
        assert_eq!(p.get_pixel(85, 80).0, [80, 120, 200, 128]);
        assert_eq!(p.get_pixel(0, 0)[3], 0);
        stamp.anchor = 9;
        stamp.tilt = 30;
        let tiled = stamp.apply(&src, &t).unwrap();
        assert!(tiled.pixels().filter(|p| p[3] > 0).count() > 500);
        assert!(src.pixels().all(|p| p[3] == 0));
        t.cancel();
        assert!(stamp.apply(&src, &t).is_err());
    }
}
