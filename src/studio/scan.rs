//! Document geometry. Corner order is clockwise starting at the top left.
//! Deskew maps the output back into the unmodified input, also used by OCR.
use super::*;
pub type Quad = [[f32; 2]; 4];
pub const FULL: Quad = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]];

fn sample(src: &RgbaImage, x: f32, y: f32) -> Rgba<u8> {
    let (w, h) = src.dimensions();
    if x < -0.5 || x > w as f32 - 0.5 || y < -0.5 || y > h as f32 - 0.5 {
        return Rgba([255; 4]);
    }
    let x = x.max(0.);
    let y = y.max(0.);
    let (i, j) = (x as u32, y as u32);
    let (u, v) = ((i + 1).min(w - 1), (j + 1).min(h - 1));
    let (fx, fy) = (x - i as f32, y - j as f32);
    let mut rgba = [0f32; 4];
    for (sx, sy, weight) in [
        (i, j, (1. - fx) * (1. - fy)),
        (u, j, fx * (1. - fy)),
        (i, v, (1. - fx) * fy),
        (u, v, fx * fy),
    ] {
        let p = src.get_pixel(sx, sy);
        let a = p[3] as f32 * weight;
        for c in 0..3 {
            rgba[c] += p[c] as f32 * a;
        }
        rgba[3] += a;
    }
    let mut out = Rgba([0; 4]);
    if rgba[3] > 0. {
        for c in 0..3 {
            out[c] = (rgba[c] / rgba[3]).round() as u8;
        }
        out[3] = rgba[3].round() as u8;
    }
    out
}
fn transform(q: Quad) -> Result<[f32; 8]> {
    for i in 0..4 {
        let ([x, y], [u, v], [m, n]) = (q[i], q[(i + 1) % 4], q[(i + 2) % 4]);
        if !(0.0..=1.).contains(&x)
            || !(0.0..=1.).contains(&y)
            || (u - x) * (n - v) - (v - y) * (m - u) < 0.0001
        {
            return Err(invalid("四角不能交叉或重合，请按顺时针调整边界"));
        }
    }
    let [[x0, y0], [x1, y1], [x2, y2], [x3, y3]] = q;
    let (a, b, c) = (x1 - x2, x3 - x2, x0 - x1 + x2 - x3);
    let (d, e, f) = (y1 - y2, y3 - y2, y0 - y1 + y2 - y3);
    let det = a * e - b * d;
    if det.abs() < 1e-6 {
        return Err(invalid("请扩大校正范围"));
    }
    let (g, h) = ((c * e - b * f) / det, (a * f - c * d) / det);
    Ok([
        x1 - x0 + g * x1,
        x3 - x0 + h * x3,
        x0,
        y1 - y0 + g * y1,
        y3 - y0 + h * y3,
        y0,
        g,
        h,
    ])
}
pub fn straighten(src: &RgbaImage, quad: Quad, cancel: &Cancellation) -> Result<Pixels> {
    cancel.check()?;
    let [a, b, c, d, e, f, g, h] = transform(quad)?;
    let (iw, ih) = ((src.width() - 1) as f32, (src.height() - 1) as f32);
    let distance = |i: usize, j: usize| {
        (((quad[i][0] - quad[j][0]) * iw).hypot((quad[i][1] - quad[j][1]) * ih)).round() as u32 + 1
    };
    let width = distance(0, 1).max(distance(3, 2));
    let height = distance(0, 3).max(distance(1, 2));
    crate::pipeline::validate_dimensions(width, height)?;
    let mut budget = memory::reserve(memory::rgba_bytes(width, height))?;
    let mut out = RgbaImage::new(width, height);
    for (y, row) in out.rows_mut().enumerate() {
        cancel.check()?;
        let v = y as f32 / (height - 1).max(1) as f32;
        for (x, p) in row.enumerate() {
            let u = x as f32 / (width - 1).max(1) as f32;
            let denom = g * u + h * v + 1.;
            *p = sample(
                src,
                iw * (a * u + b * v + c) / denom,
                ih * (d * u + e * v + f) / denom,
            );
        }
    }
    Pixels::from_reserved(out, &mut budget)
}

#[derive(Clone, Copy)]
pub struct Rotation {
    cx: f32,
    cy: f32,
    c: f32,
    s: f32,
}
impl Rotation {
    pub fn new(src: &RgbaImage, degrees: f32) -> Self {
        let (s, c) = degrees.to_radians().sin_cos();
        Self {
            cx: (src.width() - 1) as f32 * 0.5,
            cy: (src.height() - 1) as f32 * 0.5,
            c,
            s,
        }
    }
    pub fn to_source(self, x: f32, y: f32) -> (f32, f32) {
        let (x, y) = (x - self.cx, y - self.cy);
        (
            self.cx + self.c * x - self.s * y,
            self.cy + self.s * x + self.c * y,
        )
    }
    pub fn apply(self, src: &RgbaImage, cancel: &Cancellation) -> Result<Pixels> {
        let (w, h) = src.dimensions();
        let mut budget = memory::reserve(memory::rgba_bytes(w, h))?;
        let mut img = RgbaImage::new(w, h);
        for (y, row) in img.rows_mut().enumerate() {
            cancel.check()?;
            for (x, p) in row.enumerate() {
                let (u, v) = self.to_source(x as f32, y as f32);
                *p = sample(src, u, v);
            }
        }
        Pixels::from_reserved(img, &mut budget)
    }
}
/// Maximize projection of luminance edges along prospective text rows.
/// Require multiple bands and clear improvement over zero before rotating.
pub fn estimate(src: &RgbaImage) -> f32 {
    let (w, h) = src.dimensions();
    if w < 56 || h < 20 {
        return 0.;
    }
    let step = w.max(h).div_ceil(920);
    let mut points = Vec::new();
    for y in (step..h).step_by(step as usize) {
        for x in (step..w).step_by(step as usize) {
            let v = luma(src.get_pixel(x, y));
            if v.abs_diff(luma(src.get_pixel(x, y - step))) >= 42 {
                points.push((x as f32 / step as f32, y as f32 / step as f32));
            }
        }
    }
    if points.len() < 80 || points.len() > 250_000 {
        return 0.;
    }
    let score = |angle: f32| {
        let slope = angle.to_radians().tan();
        let mut bins = vec![0usize; 1230];
        for &(x, y) in points.iter().step_by(points.len().div_ceil(30000)) {
            let at = (y + 150. - x * slope).round() as usize;
            bins[at] += 1;
        }
        let max = *bins.iter().max().unwrap_or(&0);
        bins.into_iter().map(|v| (v * v) as f64).sum::<f64>() - (max * max) as f64
    };
    let baseline = score(0.);
    let (mut best, mut angle) = (baseline, 0.);
    for k in -32..=32 {
        let candidate = k as f32 * 0.25;
        let s = score(candidate);
        if s > best {
            angle = candidate;
            best = s;
        }
    }
    if best > baseline * 1.18 && angle.abs() >= 0.5 {
        angle
    } else {
        0.
    }
}

/// Brighten uneven paper using a coarse local white reference and smooth
/// interpolation. Dark text stays dark. Transparent pixels are left alone.
pub fn clean(img: &mut RgbaImage, cancel: &Cancellation) -> Result<()> {
    let (w, h) = img.dimensions();
    let span = w.min(h).div_ceil(22).clamp(32, 120);
    let cols = w.div_ceil(span) as usize;
    let rows = h.div_ceil(span) as usize;
    let mut white = vec![255f32; cols * rows];
    for y in 0..rows {
        cancel.check()?;
        for x in 0..cols {
            let mut hist = [0u32; 256];
            let mut count = 0;
            for j in y as u32 * span..((y as u32 + 1) * span).min(h) {
                for i in x as u32 * span..((x as u32 + 1) * span).min(w) {
                    hist[luma(img.get_pixel(i, j)) as usize] += 1;
                    count += 1;
                }
            }
            let mut n = 0;
            for (value, &freq) in hist.iter().enumerate().rev() {
                n += freq;
                if n * 10 >= count {
                    white[y * cols + x] = value.max(72) as f32;
                    break;
                }
            }
        }
    }
    let axis = |v: usize, max: usize| {
        let a = ((v as f32 + 0.5) / span as f32 - 0.5).max(0.);
        let i = a as usize;
        (i, (i + 1).min(max - 1), a.fract())
    };
    for (y, line) in img.rows_mut().enumerate() {
        cancel.check()?;
        let (j, v, fy) = axis(y, rows);
        for (x, p) in line.enumerate() {
            if p[3] == 0 {
                continue;
            }
            let (i, u, fx) = axis(x, cols);
            let row = |r: usize| white[r * cols + i] * (1. - fx) + white[r * cols + u] * fx;
            let background = row(j) * (1. - fy) + row(v) * fy;
            for c in &mut p.0[..3] {
                *c = ((*c as f32 / background * 1.36 - 0.30) * 255.)
                    .round()
                    .clamp(0., 255.) as u8;
            }
        }
    }
    Ok(())
}
pub fn correct(
    src: &RgbaImage,
    quad: Quad,
    automatic: bool,
    degrees: f32,
    paper: bool,
    cancel: &Cancellation,
) -> Result<Pixels> {
    if !degrees.is_finite() || degrees.abs() > 25. {
        return Err(invalid("校正角度需在 ±25° 以内"));
    }
    let doc = straighten(src, quad, cancel)?;
    let angle = if automatic { estimate(&doc) } else { degrees };
    let doc = if angle.abs() >= 0.05 {
        Rotation::new(&doc, angle).apply(&doc, cancel)?
    } else {
        doc
    };
    if !paper {
        return Ok(doc);
    }
    let mut budget = memory::reserve(memory::rgba_bytes(doc.width(), doc.height()))?;
    let mut pixels = (*doc).clone();
    drop(doc);
    clean(&mut pixels, cancel)?;
    Pixels::from_reserved(pixels, &mut budget)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn warp_keeps_corners_and_refuses_a_bowtie() {
        let t = Cancellation::default();
        let im = RgbaImage::from_fn(80, 60, |x, y| Rgba([x as u8, y as u8, 130, 255]));
        assert_eq!(*straighten(&im, FULL, &t).unwrap(), im);
        let q = [[0.2, 0.1], [0.85, 0.1], [1., 1.], [0., 1.]];
        let out = straighten(&im, q, &t).unwrap();
        assert_eq!(out.get_pixel(0, 0), im.get_pixel(16, 6));
        assert_eq!(
            out.get_pixel(out.width() - 1, out.height() - 1),
            im.get_pixel(79, 59)
        );
        assert!(straighten(&im, [FULL[0], FULL[2], FULL[1], FULL[3]], &t).is_err());
    }
    #[test]
    fn corrects_text_rotation_without_flattening_ink() {
        let mut im = RgbaImage::from_fn(450, 160, |x, y| {
            let v = if (y + 200 - x / 20) % 24 <= 3 && x % 15 > 4 {
                36
            } else {
                172
            };
            Rgba([v, v, v, 255])
        });
        assert!((estimate(&im) - 2.86).abs() < 0.5);
        clean(&mut im, &Cancellation::default()).unwrap();
        assert!(im.pixels().all(|p| p[0] < 25 || p[0] == 255));
        assert_eq!(estimate(&RgbaImage::new(200, 160)), 0.);
    }
}
