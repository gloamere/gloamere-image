//! Exact scrolling offsets with sparse probes followed by a dense confirmation.
//! Ambiguous or moving content is never appended speculatively.
use crate::{
    Cancellation, Result, ToolError,
    memory::{self, Pixels},
};
use image::RgbaImage;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Match {
    Stationary,
    Advance(u32),
    Lost,
}

fn point(img: &RgbaImage, x: u32, y: u32, horizontal: bool) -> [u8; 4] {
    if horizontal {
        img.get_pixel(y, x).0
    } else {
        img.get_pixel(x, y).0
    }
}
fn close(a: [u8; 4], b: [u8; 4]) -> bool {
    a.iter().zip(b).take(3).all(|(v, w)| v.abs_diff(w) <= 6)
}

pub fn offset(prev: &RgbaImage, next: &RgbaImage, horizontal: bool) -> Match {
    alignment(prev, next, horizontal).0
}

// Preserve one copy of a stationary table header. Compare the moving
// interior separately and require the same unambiguous overlap as usual.
fn alignment(prev: &RgbaImage, next: &RgbaImage, horizontal: bool) -> (Match, u32) {
    if prev.dimensions() != next.dimensions() {
        return (Match::Lost, 0);
    }
    let (w, h) = if horizontal {
        (prev.height(), prev.width())
    } else {
        prev.dimensions()
    };
    if w < 12 || h < 32 {
        return (Match::Lost, 0);
    }
    let full = match_inside(prev, next, horizontal, 0, 0);
    if full == Match::Stationary {
        return (full, 0);
    }
    let edge = |bottom: bool| {
        let mut n = 0;
        let cols = w.min(97);
        for row in 0..h / 3 {
            let y = if bottom { h - 1 - row } else { row };
            if (0..cols).any(|i| {
                let x = w * (2 * i + 1) / (2 * cols);
                !close(point(prev, x, y, horizontal), point(next, x, y, horizontal))
            }) {
                break;
            }
            n += 1;
        }
        if n < 3 { 0 } else { n }
    };
    let top = edge(false);
    let bottom = edge(true);
    if top + bottom > 0 && top + bottom <= h / 2 && h - top - bottom >= 32 {
        let middle = match_inside(prev, next, horizontal, top, bottom);
        if let Match::Advance(d) = middle {
            if let Match::Advance(other) = full
                && d.abs_diff(other) > 1
            {
                return (Match::Lost, 0);
            }
            return (middle, top);
        }
    }
    (full, 0)
}
fn match_inside(
    prev: &RgbaImage,
    next: &RgbaImage,
    horizontal: bool,
    top: u32,
    bottom: u32,
) -> Match {
    let (w, h) = if horizontal {
        (prev.height(), prev.width())
    } else {
        prev.dimensions()
    };
    let h = h - top - bottom;
    // Ignore the far edges, which often contain borders and a scrollbar.
    let same = |delta: u32, rows: u32, cols: u32| -> (u32, u32) {
        let mut hits = 0;
        let mut detail = 0;
        for j in 0..rows {
            let y = top + (h - delta) * (2 * j + 1) / (rows * 2);
            for i in 0..cols {
                let x = w * (2 * i + 1) / (cols * 2);
                let b = point(next, x, y, horizontal);
                if close(point(prev, x, y + delta, horizontal), b) {
                    hits += 1;
                    if y > top && !close(b, point(next, x, y - 1, horizontal)) {
                        detail += 1;
                    }
                }
            }
        }
        (hits, detail)
    };
    if same(0, 53, 27).0 >= 53 * 27 * 999 / 1000 {
        return Match::Stationary;
    }
    let limit = h - (h / 6).max(16);
    let mut candidates = Vec::new();
    for dy in 1..=limit {
        let (hits, _) = same(dy, 17, 7);
        if hits >= 17 * 7 * 92 / 100 {
            candidates.push((hits, dy));
        }
    }
    candidates.sort_unstable_by_key(|&(hits, delta)| (std::cmp::Reverse(hits), delta));
    let mut matches = Vec::new();
    for &(_, dy) in candidates.iter().take(32) {
        let (hits, detail) = same(dy, 83.min(h - dy), 37.min(w));
        let total = 83.min(h - dy) * 37.min(w);
        if hits * 100 >= total * 97 && detail >= 3 {
            matches.push((hits * 10000 / total, dy));
        }
    }
    matches.sort_unstable_by_key(|&(score, dy)| (std::cmp::Reverse(score), dy));
    if let Some(&(score, dy)) = matches.first()
        && matches
            .iter()
            .skip(1)
            .all(|&(s, d)| s + 15 < score || d.abs_diff(dy) <= 1)
    {
        Match::Advance(dy)
    } else {
        Match::Lost
    }
}

#[derive(Clone)]
pub struct Roll {
    pub horizontal: bool,
    last: Arc<Pixels>,
    pub output: Arc<Pixels>,
    pub frames: usize,
}

impl Roll {
    pub fn new(first: Arc<Pixels>, horizontal: bool) -> Self {
        Self {
            horizontal,
            last: first.clone(),
            output: first,
            frames: 1,
        }
    }
    pub fn add(&mut self, next: Arc<Pixels>, token: &Cancellation) -> Result<Match> {
        token.check()?;
        let (movement, fixed) = alignment(&self.last, &next, self.horizontal);
        let Match::Advance(n) = movement else {
            return Ok(movement);
        };
        let (w, h) = self.output.dimensions();
        let (ow, oh) = if self.horizontal {
            (w + n, h)
        } else {
            (w, h + n)
        };
        if ow.max(oh) > 32768 || u64::from(ow) * u64::from(oh) > 32_000_000 || self.frames >= 256 {
            return Err(ToolError::Invalid("已到拼接上限，请先保存这一段".into()));
        }
        let mut permit = memory::reserve(memory::rgba_bytes(ow, oh))?;
        let mut out = RgbaImage::new(ow, oh);
        image::imageops::replace(&mut out, &**self.output, 0, 0);
        token.check()?;
        // Replace the overlapping pixels too. This keeps a changing scrollbar out of seams.
        let (x, y) = if self.horizontal {
            (fixed, 0)
        } else {
            (0, fixed)
        };
        let body = image::imageops::crop_imm(&**next, x, y, next.width() - x, next.height() - y);
        image::imageops::replace(
            &mut out,
            &*body,
            (ow - next.width() + x) as i64,
            (oh - next.height() + y) as i64,
        );
        let pixels = Arc::new(Pixels::from_reserved(out, &mut permit)?);
        token.check()?;
        self.last = next;
        self.output = pixels;
        self.frames += 1;
        Ok(movement)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn source() -> RgbaImage {
        RgbaImage::from_fn(510, 630, |x, y| {
            image::Rgba([
                (x * y + 3) as u8,
                (y * 7 + x * 13) as u8,
                (x + y * 5) as u8,
                255,
            ])
        })
    }
    #[test]
    fn manual_and_horizontal_scroll_match_without_seams() {
        for horizontal in [false, true] {
            let img = source();
            let crop = |n| {
                let (x, y) = if horizontal { (n, 0) } else { (0, n) };
                Arc::new(
                    Pixels::from_image(image::imageops::crop_imm(&img, x, y, 221, 180).to_image())
                        .unwrap(),
                )
            };
            let mut s = Roll::new(crop(0), horizontal);
            let token = Cancellation::default();
            assert_eq!(s.add(crop(0), &token).unwrap(), Match::Stationary);
            assert_eq!(s.add(crop(76), &token).unwrap(), Match::Advance(76));
            assert_eq!(s.add(crop(79), &token).unwrap(), Match::Advance(3));
            let (w, h) = s.output.dimensions();
            assert_eq!(
                **s.output,
                image::imageops::crop_imm(&img, 0, 0, w, h).to_image()
            );
            assert_eq!(s.frames, 3);
        }
    }
    #[test]
    fn fixed_headers_and_footers_do_not_repeat_in_either_direction() {
        let source = source();
        for horizontal in [false, true] {
            let render = |at: u32, height: u32| {
                let size = if horizontal {
                    (height, 221)
                } else {
                    (221, height)
                };
                RgbaImage::from_fn(size.0, size.1, |x, y| {
                    let (across, along) = if horizontal { (y, x) } else { (x, y) };
                    if along < 21 {
                        image::Rgba([across as u8, 135, 30, 255])
                    } else if along >= height - 12 {
                        image::Rgba([21, 53, 80, 255])
                    } else {
                        *source.get_pixel(across, at + along - 21)
                    }
                })
            };
            let frame = |n| Arc::new(Pixels::from_image(render(n, 180)).unwrap());
            let mut roll = Roll::new(frame(0), horizontal);
            let token = Cancellation::default();
            assert_eq!(roll.add(frame(50), &token).unwrap(), Match::Advance(50));
            assert_eq!(roll.add(frame(109), &token).unwrap(), Match::Advance(59));
            assert_eq!(**roll.output, render(0, 289));
        }
    }
    #[test]
    fn unrelated_and_repetitive_content_is_not_joined() {
        let img = RgbaImage::from_fn(128, 100, |_, y| image::Rgba([(y % 10 * 20) as u8; 4]));
        assert_eq!(offset(&img, &RgbaImage::new(128, 100), false), Match::Lost);
        let shift =
            RgbaImage::from_fn(128, 100, |_, y| image::Rgba([((y + 4) % 10 * 20) as u8; 4]));
        assert_eq!(offset(&img, &shift, false), Match::Lost);
    }
}
