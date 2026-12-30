//! Decode a bounded original-resolution rectangle on demand. The normal
//! document stays a reduced preview, including its editing and export model.
use super::*;
use crate::memory::{self, Pixels};
use image::metadata::Orientation;
#[cfg(windows)]
mod jpeg;

pub const MAX_REGION: u64 = 5_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}
fn invalid(msg: &str) -> ToolError {
    ToolError::Invalid(msg.into())
}

pub fn oriented([w, h]: [u32; 2], orientation: u8) -> [u32; 2] {
    if matches!(orientation, 5..=8) {
        [h, w]
    } else {
        [w, h]
    }
}
impl Region {
    fn validate(self, [w, h]: [u32; 2]) -> Result<()> {
        if self.w == 0
            || self.h == 0
            || u64::from(self.w) * u64::from(self.h) > MAX_REGION
            || self.x >= w
            || self.y >= h
            || self.w > w - self.x
            || self.h > h - self.y
        {
            return Err(invalid("所选原图区域越界或超过 500 万像素"));
        }
        Ok(())
    }
    fn encoded(self, dimensions: [u32; 2], orientation: u8) -> Result<Self> {
        let [w, h] = dimensions;
        self.validate(oriented(dimensions, orientation))?;
        let inverse = |x: u32, y: u32| match orientation {
            2 => (w - x, y),
            3 => (w - x, h - y),
            4 => (x, h - y),
            5 => (y, x),
            6 => (y, h - x),
            7 => (w - y, h - x),
            8 => (w - y, x),
            _ => (x, y),
        };
        let (x, y) = inverse(self.x, self.y);
        let (right, bottom) = inverse(self.x + self.w, self.y + self.h);
        let out = Self {
            x: x.min(right),
            y: y.min(bottom),
            w: x.abs_diff(right),
            h: y.abs_diff(bottom),
        };
        out.validate(dimensions)?;
        Ok(out)
    }
}
fn png_pixels_in(bytes: &[u8], region: Region, cancel: &Cancellation) -> Result<RgbaImage> {
    let mut decoder = png::Decoder::new_with_limits(
        CancellableReader::new(bytes, cancel),
        png::Limits {
            bytes: MAX_DECODE_BYTES as usize,
        },
    );
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(png_error)?;
    let (w, h) = (reader.info().width, reader.info().height);
    region.validate([w, h])?;
    if reader.info().interlaced || reader.info().animation_control.is_some() {
        return Err(invalid("仅支持非交错静态 PNG 的区域查看"));
    }
    let (color, depth) = reader.output_color_type();
    if depth != png::BitDepth::Eight || color == png::ColorType::Indexed {
        return Err(invalid("不支持此 PNG 像素类型"));
    }
    let samples = color.samples();
    let offset = region.x as usize * samples;
    let mut dst = RgbaImage::new(region.w, region.h);
    for y in 0..region.y + region.h {
        cancel.check()?;
        let row = reader
            .next_row()
            .map_err(png_error)?
            .filter(|r| r.data().len() == w as usize * samples)
            .ok_or_else(|| invalid("PNG 像素数据不完整"))?;
        if y < region.y {
            continue;
        }
        for (x, pixel) in row.data()[offset..]
            .chunks_exact(samples)
            .take(region.w as usize)
            .enumerate()
        {
            let rgba = match pixel {
                [v] => [*v, *v, *v, 255],
                [v, a] => [*v, *v, *v, *a],
                [r, g, b] => [*r, *g, *b, 255],
                [r, g, b, a] => [*r, *g, *b, *a],
                _ => return Err(invalid("不支持此 PNG 像素类型")),
            };
            dst.put_pixel(x as u32, y - region.y, image::Rgba(rgba));
        }
    }
    Ok(dst)
}
pub fn load(
    path: &Path,
    sha: &str,
    dimensions: [u32; 2],
    orientation: u8,
    region: Region,
    cancel: &Cancellation,
) -> Result<Arc<Pixels>> {
    cancel.check()?;
    large::divisor(dimensions[0], dimensions[1])?;
    let src = region.encoded(dimensions, orientation)?;
    let transform = Orientation::from_exif(orientation).ok_or_else(|| invalid("无效的原图方向"))?;
    let snapshot = read_snapshot(path, cancel)?;
    if source_hash(&snapshot, cancel)? != sha {
        return Err(invalid("原件已变化，请按 F5 重新加载"));
    }
    let fmt = detected_format(&snapshot)?;
    if !matches!(fmt, ImageFormat::Png | ImageFormat::Jpeg) {
        return Err(invalid("此格式暂不支持区域查看"));
    }
    let mut budget = memory::reserve(
        MAX_DECODE_BYTES + memory::rgba_bytes(src.w, src.h) * 3 + memory::OVERHEAD,
    )?;
    let icc = {
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(MAX_DIMENSION);
        limits.max_image_height = Some(MAX_DIMENSION);
        limits.max_alloc = Some(MAX_DECODE_BYTES);
        let mut reader = ImageReader::with_format(CancellableReader::new(&snapshot, cancel), fmt);
        reader.limits(limits);
        let mut dec = reader.into_decoder()?;
        if dec.dimensions() != (dimensions[0], dimensions[1]) {
            return Err(invalid("原图尺寸与预览不一致"));
        }
        dec.icc_profile()?
    };
    cancel.check()?;
    let rgba = if fmt == ImageFormat::Png {
        png_pixels_in(&snapshot, src, cancel)?
    } else {
        jpeg_pixels_in(&snapshot, dimensions, src, cancel)?
    };
    let mut image = DynamicImage::ImageRgba8(rgba);
    image.apply_orientation(transform);
    let mut rgba = image.into_rgba8();
    if let Some(icc) = icc {
        let profile = parse_icc(&icc)?;
        let gray = (profile.color_space == DataColorSpace::Gray)
            .then(|| image::imageops::grayscale_alpha(&rgba));
        transform_icc(&mut rgba, &profile, gray.as_ref(), cancel)?;
    }
    if rgba.dimensions() != (region.w, region.h) {
        return Err(invalid("原图区域尺寸无效"));
    }
    cancel.check()?;
    let result = Arc::new(Pixels::from_reserved(rgba, &mut budget)?);
    drop(budget);
    result.prepare_display(cancel)?;
    Ok(result)
}
#[cfg(windows)]
fn jpeg_pixels_in(
    bytes: &[u8],
    size: [u32; 2],
    region: Region,
    cancel: &Cancellation,
) -> Result<RgbaImage> {
    jpeg::run(bytes, size, region, cancel)
}
#[cfg(not(windows))]
fn jpeg_pixels_in(_: &[u8], _: [u32; 2], _: Region, _: &Cancellation) -> Result<RgbaImage> {
    Err(invalid("此平台暂不支持 JPEG 原图分区"))
}
pub fn worker_main() -> Result<()> {
    #[cfg(windows)]
    {
        jpeg::worker()
    }
    #[cfg(not(windows))]
    {
        Err(invalid("当前平台未提供 JPEG 原图区域功能"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inverse_rect_is_exact_for_all_eight_orientations_and_transparency() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("原始透明.png");
        let src = image::RgbaImage::from_fn(53, 31, |x, y| {
            image::Rgba([x as u8, y as u8, (x + y) as u8, ((x ^ y) % 5 * 57) as u8])
        });
        src.save(&path).unwrap();
        let t = Cancellation::default();
        let digest = source_hash(&std::fs::read(&path).unwrap(), &t).unwrap();
        for i in 1..=8 {
            let region = Region {
                x: 3,
                y: 14,
                w: 23,
                h: 7,
            };
            let actual = load(&path, &digest, [53, 31], i, region, &t).unwrap();
            let mut check = DynamicImage::ImageRgba8(src.clone());
            check.apply_orientation(Orientation::from_exif(i).unwrap());
            assert_eq!(
                actual.as_raw(),
                check.crop_imm(3, 14, 23, 7).to_rgba8().as_raw(),
                "orientation {i}"
            );
        }
        let r = Region {
            x: 0,
            y: 0,
            w: 1,
            h: 1,
        };
        assert!(load(&path, "initial", [53, 31], 1, r, &t).is_err());
        assert!(load(&path, &digest, [53, 31], 1, Region { x: u32::MAX, ..r }, &t).is_err());
        t.cancel();
        assert!(matches!(
            load(&path, &digest, [53, 31], 1, r, &t),
            Err(ToolError::Cancelled)
        ));
    }
}
