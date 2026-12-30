use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Tone {
    pub brightness: i32,
    pub contrast: i32,
    pub saturation: i32,
    pub warmth: i32,
    pub sharpness: u32,
    pub monochrome: bool,
}
impl Tone {
    fn pixel(self, p: Rgba<u8>, mean: f32) -> Rgba<u8> {
        let value = luma(&p) as f32;
        let brightness = self.brightness.clamp(-100, 100) as f32 * 1.6;
        let contrast = (self.contrast.clamp(-100, 100) as f32 / 70.).exp2();
        let saturation = if self.monochrome {
            0.
        } else {
            1. + self.saturation.clamp(-100, 100) as f32 / 100.
        };
        let warmth = if self.monochrome {
            0.
        } else {
            self.warmth.clamp(-100, 100) as f32 * 0.48
        };
        let sharpen = (value - mean) * self.sharpness.min(100) as f32 / 42.;
        let mut target = p;
        for c in 0..3 {
            let x = value + (p[c] as f32 - value) * saturation;
            let x =
                (x - 127.5) * contrast + 127.5 + brightness + sharpen + warmth * [1., 0., -1.][c];
            target[c] = x.round().clamp(0., 255.) as u8;
        }
        target
    }
    pub fn apply(self, img: &RgbaImage, cancel: &Cancellation) -> Result<Pixels> {
        cancel.check()?;
        let (w, h) = img.dimensions();
        let mut budget = memory::reserve(memory::rgba_bytes(w, h))?;
        let mut dst = img.clone();
        for (y, row) in dst.rows_mut().enumerate() {
            cancel.check()?;
            let y = y as u32;
            for (x, p) in row.enumerate() {
                if p[3] == 0 {
                    continue;
                }
                let x = x as u32;
                let mean = if self.sharpness > 0 {
                    let (mut sum, mut weight) = (0u32, 0u32);
                    for sy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                        for sx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                            let q = img.get_pixel(sx, sy);
                            let kernel = u32::from(q[3])
                                * (1 + u32::from(sx == x))
                                * (1 + u32::from(sy == y));
                            sum += kernel * u32::from(luma(q));
                            weight += kernel;
                        }
                    }
                    sum as f32 / weight.max(1) as f32
                } else {
                    0.
                };
                *p = self.pixel(*p, mean);
            }
        }
        Pixels::from_reserved(dst, &mut budget)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn neutral_is_exact_and_transparency_survives() {
        let image = RgbaImage::from_fn(10, 11, |x, y| {
            Rgba([x as u8 * 22, y as u8 * 18, 77, (x + y) as u8])
        });
        let t = Cancellation::default();
        assert_eq!(*Tone::default().apply(&image, &t).unwrap(), image);
        let mono = Tone {
            monochrome: true,
            sharpness: 30,
            warmth: 80,
            ..Default::default()
        }
        .apply(&image, &t)
        .unwrap();
        assert!(mono.pixels().skip(1).all(|p| p[0] == p[1] && p[1] == p[2]));
        assert_eq!(image.get_pixel(0, 0), mono.get_pixel(0, 0));
        t.cancel();
        assert!(Tone::default().apply(&image, &t).is_err());
    }
}
