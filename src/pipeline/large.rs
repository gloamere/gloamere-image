//! Reduced decoders only. Full-size image, animation and edit admission stays unchanged.
use super::*;

const MAX_SOURCE_PIXELS: u64 = 100_000_000;
pub(super) const PREVIEW_EDGE: u32 = 4096;

pub(super) fn divisor(w: u32, h: u32) -> Result<u32> {
    if w == 0
        || h == 0
        || w > MAX_DIMENSION
        || h > MAX_DIMENSION
        || u64::from(w) * u64::from(h) > MAX_SOURCE_PIXELS
    {
        return Err(ToolError::Invalid(format!(
            "原图过大，无法生成预览：{w} × {h}（最长边 32768，最多 1 亿像素）"
        )));
    }
    let mut step = 1;
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        while w.max(h).div_ceil(step) > PREVIEW_EDGE
            || validate_dimensions(w.div_ceil(step), h.div_ceil(step)).is_err()
        {
            step *= 2;
        }
    }
    Ok(step)
}

pub(super) fn jpeg(
    decoder: &mut jpeg_decoder::Decoder<CancellableReader<'_>>,
    info: jpeg_decoder::ImageInfo,
    edge: u32,
    reservation: &mut crate::memory::Reservation,
) -> Result<()> {
    let (w, h) = (u32::from(info.width), u32::from(info.height));
    let step = divisor(w, h)?;
    let edge = edge.min(w.max(h).div_ceil(step)) as u16;
    let (scaled_w, scaled_h) = decoder
        .scale(edge, edge)
        .map_err(|error| ToolError::Invalid(format!("JPEG 预览缩小失败：{error}")))?;
    preview_workspace(reservation, scaled_w.into(), scaled_h.into())?;
    // Progressive scans keep coefficients for every original block until the last scan.
    if info.coding_process == jpeg_decoder::CodingProcess::DctProgressive {
        let padded = u64::from(w.next_multiple_of(32)) * u64::from(h.next_multiple_of(32));
        reservation.resize(reservation.bytes() + padded * 6)?;
    }
    Ok(())
}

pub(super) fn png_preview(
    bytes: &[u8],
    cancel: &Cancellation,
    reservation: &mut crate::memory::Reservation,
) -> Result<DynamicImage> {
    let mut decoder = png::Decoder::new_with_limits(
        CancellableReader::new(bytes, cancel),
        png::Limits {
            bytes: MAX_DECODE_BYTES as usize,
        },
    );
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(png_error)?;
    let (w, h) = (reader.info().width, reader.info().height);
    let step = divisor(w, h)?;
    if reader.info().interlaced || reader.info().animation_control.is_some() {
        return Err(ToolError::Invalid(
            "超大 PNG 预览仅支持非交错的静态图片".into(),
        ));
    }
    let (out_w, out_h) = (w.div_ceil(step), h.div_ceil(step));
    preview_workspace(reservation, out_w, out_h)?;
    let (color, depth) = reader.output_color_type();
    if depth != png::BitDepth::Eight || color == png::ColorType::Indexed {
        return Err(ToolError::Invalid("不支持此 PNG 像素类型".into()));
    }
    let samples = color.samples();
    let mut reduced = RgbaImage::new(out_w, out_h);
    // Accumulate one output row at a time in premultiplied space. The last box may be partial.
    let mut sums = vec![[0_u32; 4]; out_w as usize];
    for y in 0..h {
        cancel.check()?;
        let row = reader
            .next_row()
            .map_err(png_error)?
            .filter(|row| row.data().len() == w as usize * samples)
            .ok_or_else(|| ToolError::Invalid("PNG 行数据不完整".into()))?;
        for (sum, group) in sums
            .iter_mut()
            .zip(row.data().chunks(step as usize * samples))
        {
            for pixel in group.chunks_exact(samples) {
                let (r, g, b, a) = match pixel {
                    [v] => (*v, *v, *v, 255),
                    [v, a] => (*v, *v, *v, *a),
                    [r, g, b] => (*r, *g, *b, 255),
                    [r, g, b, a] => (*r, *g, *b, *a),
                    _ => unreachable!(),
                };
                let a = u32::from(a);
                sum[0] += u32::from(r) * a;
                sum[1] += u32::from(g) * a;
                sum[2] += u32::from(b) * a;
                sum[3] += a;
            }
        }
        let rows = y % step + 1;
        if rows == step || y + 1 == h {
            for (x, &mut [r, g, b, a]) in sums.iter_mut().enumerate() {
                let count = (w - x as u32 * step).min(step) * rows;
                let unpremultiply = |c: u32| ((c + a / 2) / a.max(1)) as u8;
                reduced.put_pixel(
                    x as u32,
                    y / step,
                    image::Rgba([
                        unpremultiply(r),
                        unpremultiply(g),
                        unpremultiply(b),
                        ((a + count / 2) / count) as u8,
                    ]),
                );
            }
            sums.fill([0; 4]);
        }
    }
    reader.finish().map_err(png_error)?;
    cancel.check()?;
    Ok(DynamicImage::ImageRgba8(reduced))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_limits_and_reduction_are_independent_of_the_edit_limit() {
        assert_eq!(divisor(4000, 4000).unwrap(), 1);
        assert_eq!(divisor(6000, 4000).unwrap(), 2);
        assert_eq!(divisor(8000, 6000).unwrap(), 2);
        assert_eq!(divisor(8101, 8101).unwrap(), 4);
        assert_eq!(divisor(32768, 1500).unwrap(), 8);
        assert!(divisor(32769, 1000).is_err());
        assert!(divisor(10001, 10000).is_err());
    }
}
