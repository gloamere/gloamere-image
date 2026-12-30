//! A long capture can exceed the editor's 16 MP limit. For PNG, verification
//! is row-based and never needs a second full-size raster.
use super::*;
use std::io::{BufReader, BufWriter};
pub(super) fn save(
    image: &RgbaImage,
    options: &ExportOptions,
    cancel: &Cancellation,
) -> Result<PathBuf> {
    cancel.check()?;
    if options.format != ExportFormat::Png {
        return Err(ToolError::Invalid(
            "截图超过 1600 万像素，请选择 PNG 保存原尺寸图片".into(),
        ));
    }
    crate::capture::Bounds {
        x: 0,
        y: 0,
        w: image.width(),
        h: image.height(),
    }
    .checked_bytes()?;
    let _budget = crate::memory::reserve(48 * 1024 * 1024)?;
    let dest = &options.destination;
    if dest.try_exists()? {
        return Err(ToolError::Invalid("目标文件已存在，请换一个名称".into()));
    }
    let dir = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut output = tempfile::Builder::new()
        .prefix(".light-image-export-")
        .suffix(".tmp")
        .tempfile_in(dir)?;
    let profile = srgb_profile()?;
    {
        let mut writer = BufWriter::with_capacity(256 * 1024, output.as_file_mut());
        let result = encode(&mut writer, image, options, &profile, cancel);
        cancel.check()?;
        result?;
        writer.flush()?;
    }
    output.as_file_mut().sync_all()?;
    if output.as_file().metadata()?.len() > crate::pipeline::MAX_INPUT_BYTES {
        return Err(ToolError::Invalid(
            "PNG 大于 64 MiB，请分段保存长截图".into(),
        ));
    }
    let error = || ToolError::Invalid("截图回读校验未通过，未发布文件".into());
    {
        let reader = BufReader::new(std::fs::File::open(output.path())?);
        let mut png = png::Decoder::new_with_limits(
            reader,
            png::Limits {
                bytes: 20 * 1024 * 1024,
            },
        )
        .read_info()
        .map_err(|_| error())?;
        let info = png.info();
        if info.width != image.width()
            || info.height != image.height()
            || info.icc_profile.as_deref() != Some(profile.as_slice())
            || info.interlaced
            || info.color_type != png::ColorType::Rgba
            || info.bit_depth != png::BitDepth::Eight
        {
            return Err(error());
        }
        for line in image.as_raw().chunks_exact(image.width() as usize * 4) {
            cancel.check()?;
            if !png
                .next_row()
                .map_err(|_| error())?
                .is_some_and(|row| row.data() == line)
            {
                return Err(error());
            }
        }
        png.finish().map_err(|_| error())?;
    }
    publish_validated(output, dest, cancel)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn long_capture_verifies_rows_and_never_replaces_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let img = RgbaImage::from_fn(21, 1200, |x, y| {
            image::Rgba([x as u8, y as u8, 33, if x < 5 { 0 } else { 187 }])
        });
        let options = ExportOptions {
            destination: dir.path().join("长图.png"),
            format: ExportFormat::Png,
            quality: 90,
            matte: [0; 3],
        };
        let t = Cancellation::default();
        save(&img, &options, &t).unwrap();
        let read = || image::open(&options.destination).unwrap().into_rgba8();
        assert_eq!(read(), img);
        assert!(save(&img, &options, &t).is_err());
        t.cancel();
        assert!(matches!(
            save(&img, &options, &t),
            Err(ToolError::Cancelled)
        ));
        assert_eq!(read(), img);
    }
}
