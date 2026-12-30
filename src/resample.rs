//! Box resampling for pyramid levels and high-contrast downsampling for text.
//!
//! The box filter halves repeatedly instead of scaling in one pass. A 16 MP
//! image costs one intermediate buffer per step rather than a second full-size
//! copy, which keeps the operation inside the caller's memory reservation. Odd
//! dimensions use `ceil` and duplicate the final row/column so average weights stay
//! uniform, matching [`crate::pyramid::Pyramid`] level geometry.

use crate::{Cancellation, Result};
use image::RgbaImage;

/// Halve once with a 2×2 box filter.
pub fn halve(source: &RgbaImage, cancel: &Cancellation) -> Result<RgbaImage> {
    cancel.check()?;
    let (width, height) = source.dimensions();
    if width == 0 || height == 0 {
        return Ok(RgbaImage::new(0, 0));
    }
    let out_w = width.div_ceil(2);
    let out_h = height.div_ceil(2);
    let mut out = RgbaImage::new(out_w, out_h);
    let src = source.as_raw();
    let row_stride = width as usize * 4;
    for y in 0..out_h {
        cancel.check()?;
        let y0 = (y * 2) as usize;
        let y1 = ((y * 2 + 1) as usize).min(height as usize - 1);
        for x in 0..out_w {
            let x0 = (x * 2) as usize;
            let x1 = ((x * 2 + 1) as usize).min(width as usize - 1);
            let p00 = &src[y0 * row_stride + x0 * 4..][..4];
            let p10 = &src[y0 * row_stride + x1 * 4..][..4];
            let p01 = &src[y1 * row_stride + x0 * 4..][..4];
            let p11 = &src[y1 * row_stride + x1 * 4..][..4];
            // Average in premultiplied space. Transparent RGB must not leak
            // into the edge of a visible shape in the lower-resolution view.
            let alpha =
                u32::from(p00[3]) + u32::from(p10[3]) + u32::from(p01[3]) + u32::from(p11[3]);
            let channel = |i: usize| {
                if alpha == 0 {
                    return 0;
                }
                let weighted = |p: &[u8]| u32::from(p[i]) * u32::from(p[3]);
                ((weighted(p00) + weighted(p10) + weighted(p01) + weighted(p11) + alpha / 2)
                    / alpha) as u8
            };
            out.put_pixel(
                x,
                y,
                image::Rgba([channel(0), channel(1), channel(2), ((alpha + 2) / 4) as u8]),
            );
        }
    }
    Ok(out)
}

/// Down by `2^level`, one halving per step. Level 0 returns a clone.
pub fn downsample_rgba(source: &RgbaImage, level: u32, cancel: &Cancellation) -> Result<RgbaImage> {
    cancel.check()?;
    if level == 0 {
        return Ok(source.clone());
    }
    let mut current = halve(source, cancel)?;
    for _ in 1..level {
        cancel.check()?;
        if current.width() <= 1 && current.height() <= 1 {
            break;
        }
        current = halve(&current, cancel)?;
    }
    Ok(current)
}

/// Number of halvings needed before the long edge fits `max_edge`.
///
/// Returns 0 for a non-positive limit so a caller cannot loop forever.
pub fn levels_for_edge(width: u32, height: u32, max_edge: u32) -> u32 {
    if width == 0 || height == 0 || max_edge == 0 {
        return 0;
    }
    let mut edge = width.max(height);
    let mut level = 0;
    while edge > max_edge && level < crate::pyramid::MAX_LEVELS {
        edge = edge.div_ceil(2);
        level += 1;
    }
    level
}

/// Downsample until the long edge is at most `max_edge`.
pub fn fit_to_edge(source: &RgbaImage, max_edge: u32, cancel: &Cancellation) -> Result<RgbaImage> {
    let level = levels_for_edge(source.width(), source.height(), max_edge);
    downsample_rgba(source, level, cancel)
}

/// For native display pixels and explicit text resizing. The caller reserves memory.
/// Lanczos handles thinning strokes and alpha; a small bounded high pass
/// counteracts loss of contrast in antialiased glyphs without changing flat fills.
pub(crate) fn downscale_text(
    source: &RgbaImage,
    [w, h]: [u32; 2],
    cancel: &Cancellation,
) -> Result<RgbaImage> {
    cancel.check()?;
    let mut out = crate::edit::resize_rgba(source, w, h);
    cancel.check()?;
    if w >= 3 && h >= 3 {
        let row = w as usize * 4;
        let bytes: &mut [u8] = out.as_mut();
        let mut previous = bytes[..row].to_vec();
        let mut current = bytes[row..row * 2].to_vec();
        for y in 1..h as usize - 1 {
            cancel.check()?;
            let (written, next) = bytes.split_at_mut((y + 1) * row);
            let target = &mut written[y * row..];
            for x in (4..row - 4).step_by(4) {
                // Do not amplify hidden RGB or put a fringe around cutouts.
                if [
                    previous[x + 3],
                    current[x - 1],
                    current[x + 3],
                    current[x + 7],
                    next[x + 3],
                ] != [255; 5]
                {
                    continue;
                }
                for i in x..x + 3 {
                    let c = i16::from(current[i]);
                    let sum = [previous[i], current[i - 4], current[i + 4], next[i]]
                        .map(i16::from)
                        .into_iter()
                        .sum::<i16>();
                    let boost = ((4 * c - sum) / 9).clamp(-18, 18);
                    target[i] = (c + boost).clamp(0, 255) as u8;
                }
            }
            std::mem::swap(&mut previous, &mut current);
            current.copy_from_slice(&next[..row]);
        }
    }
    cancel.check()?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen_preview(
        image: &RgbaImage,
        [width, height]: [u32; 2],
        token: &Cancellation,
    ) -> Result<crate::memory::Pixels> {
        crate::edit::apply(
            image,
            &crate::edit::EditOp::ResizeText { width, height },
            token,
        )
    }

    #[test]
    fn physical_preview_preserves_flat_fields_and_resolves_thin_strokes() {
        use image::Rgba;
        let mut src = RgbaImage::from_pixel(144, 92, Rgba([246, 246, 246, 255]));
        for x in (20..114).step_by(8) {
            for y in 12..80 {
                src.put_pixel(x, y, Rgba([40, 40, 40, 255]));
            }
        }
        let token = Cancellation::default();
        for size in [[102, 65], [72, 46], [48, 31]] {
            let image = screen_preview(&src, size, &token).unwrap();
            assert_eq!(image.dimensions(), size.into());
            assert_eq!(*image.get_pixel(1, 1), Rgba([246, 246, 246, 255]));
            let baseline = crate::edit::resize_rgba(&src, size[0], size[1]);
            let ink = |i: &RgbaImage| {
                i.rows()
                    .nth((size[1] / 2) as usize)
                    .unwrap()
                    .map(|p| p[0])
                    .min()
                    .unwrap()
            };
            assert!(ink(&image) < ink(&baseline));
            assert!(
                image
                    .pixels()
                    .all(|p| p[0] == p[1] && p[0] == p[2] && p[3] == 255)
            );
        }
        assert_eq!(*src.get_pixel(20, 20), Rgba([40, 40, 40, 255]));
        assert!(screen_preview(&src, [144, 92], &token).is_err());
        assert!(screen_preview(&src, [150, 48], &token).is_err());
        token.cancel();
        assert!(screen_preview(&src, [50, 32], &token).is_err());
    }

    #[test]
    fn screen_preview_does_not_introduce_transparent_color() {
        let src = RgbaImage::from_fn(53, 33, |x, _| {
            if x < 25 {
                image::Rgba([255, 0, 0, 0])
            } else {
                image::Rgba([0, 0, 224, 255])
            }
        });
        let image = screen_preview(&src, [29, 17], &Cancellation::default()).unwrap();
        assert!(image.pixels().all(|p| p[0] == 0 && p[1] == 0));
        assert!(image.pixels().any(|p| p[3] > 0 && p[3] < 255));
    }

    #[test]
    fn halves_averages_two_by_two_blocks_and_keeps_alpha() {
        let mut source = RgbaImage::new(4, 4);
        for (x, y, pixel) in source.enumerate_pixels_mut() {
            let value = if (x + y) % 2 == 0 { 0u8 } else { 200u8 };
            *pixel = image::Rgba([value, value, value, 255]);
        }
        let cancel = Cancellation::default();
        let half = halve(&source, &cancel).expect("halve");
        assert_eq!(half.dimensions(), (2, 2));
        for pixel in half.pixels() {
            assert_eq!(pixel[0], 100, "two-by-two box average");
            assert_eq!(pixel[3], 255);
        }
        let quarter = downsample_rgba(&source, 2, &cancel).expect("downsample");
        assert_eq!(quarter.dimensions(), (1, 1));
        assert_eq!(quarter.get_pixel(0, 0)[0], 100);
    }

    #[test]
    fn transparent_neighbors_do_not_tint_visible_edges() {
        let mut source = RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 0]));
        source.put_pixel(0, 0, image::Rgba([0, 0, 255, 255]));
        let reduced = halve(&source, &Cancellation::default()).unwrap();
        assert_eq!(reduced.get_pixel(0, 0).0, [0, 0, 255, 64]);
    }

    #[test]
    fn odd_dimensions_duplicate_the_last_row_and_column() {
        let source = RgbaImage::from_pixel(3, 3, image::Rgba([10, 20, 30, 40]));
        let cancel = Cancellation::default();
        let half = halve(&source, &cancel).expect("halve");
        assert_eq!(half.dimensions(), (2, 2));
        assert_eq!(half.get_pixel(1, 1)[0], 10);
        assert_eq!(half.get_pixel(1, 1)[3], 40);
    }

    #[test]
    fn level_zero_is_a_clone_and_cancellation_is_honoured() {
        let source = RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 4]));
        let cancel = Cancellation::default();
        let same = downsample_rgba(&source, 0, &cancel).expect("level 0");
        assert_eq!(same.dimensions(), (2, 2));
        cancel.cancel();
        assert!(halve(&source, &cancel).is_err());
        assert!(downsample_rgba(&source, 1, &cancel).is_err());
    }

    #[test]
    fn fit_to_edge_matches_the_pyramid_level_that_fits() {
        let source = RgbaImage::from_pixel(4000, 3000, image::Rgba([9, 9, 9, 255]));
        let cancel = Cancellation::default();
        assert_eq!(levels_for_edge(4000, 3000, 2048), 1);
        assert_eq!(levels_for_edge(4000, 3000, 4096), 0);
        assert_eq!(levels_for_edge(0, 10, 2048), 0);
        assert_eq!(levels_for_edge(10, 10, 0), 0);
        let fitted = fit_to_edge(&source, 2048, &cancel).expect("fit");
        assert_eq!(fitted.dimensions(), (2000, 1500));
        let pyramid = crate::pyramid::Pyramid::with_tile_edge(4000, 3000, 2048);
        assert_eq!(
            pyramid.level(1).map(|level| (level.width, level.height)),
            Some((2000, 1500))
        );
    }
}
