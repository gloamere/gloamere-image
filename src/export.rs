mod avif;
mod screen;
mod target;
use crate::{Cancellation, Result, ToolError};
pub use avif::worker_main as avif_worker;
use image::{
    ImageDecoder, ImageEncoder, ImageFormat, ImageReader, RgbImage, RgbaImage,
    codecs::{jpeg::JpegEncoder, png::PngEncoder},
};
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ExportFormat {
    Png,
    Jpeg,
    Webp,
    Avif,
    Target(u32),
}
impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg | Self::Target(_) => "jpg",
            Self::Webp => "webp",
            Self::Avif => "avif",
        }
    }
    pub fn is_jpeg(self) -> bool {
        matches!(self, Self::Jpeg | Self::Target(_))
    }
}
#[derive(Clone)]
pub struct ExportOptions {
    pub destination: PathBuf,
    pub format: ExportFormat,
    pub quality: u8,
    pub matte: [u8; 3],
}

struct CancellableWriter<'a, W> {
    inner: W,
    cancel: &'a Cancellation,
}
impl<W: Write> Write for CancellableWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.cancel
            .check()
            .map_err(|_| io::Error::other("cancelled"))?;
        self.inner.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

pub fn flatten(image: &RgbaImage, matte: [u8; 3]) -> RgbImage {
    flatten_rows(image, matte, || Ok(())).expect("infallible preview conversion")
}

fn flatten_rows(
    image: &RgbaImage,
    matte: [u8; 3],
    mut check: impl FnMut() -> Result<()>,
) -> Result<RgbImage> {
    check()?;
    let mut output = RgbImage::new(image.width(), image.height());
    for (source, destination) in image.rows().zip(output.rows_mut()) {
        // A JPEG export can be cancelled before its first encoder write.
        check()?;
        for (p, out) in source.zip(destination) {
            let a = u32::from(p[3]);
            *out = image::Rgb(std::array::from_fn(|c| {
                ((u32::from(p[c]) * a + u32::from(matte[c]) * (255 - a) + 127) / 255) as u8
            }));
        }
    }
    Ok(output)
}

pub fn save_new(
    image: &RgbaImage,
    original: &Path,
    options: &ExportOptions,
    cancel: &Cancellation,
) -> Result<PathBuf> {
    if let ExportFormat::Target(kib) = options.format {
        return target::save(image, Some(original), options, kib, cancel);
    }
    save_new_using(image, original, options, cancel, |file, icc| {
        encode(file, image, options, icc, cancel)
    })
}

/// Export a session with no source file, preserving the same no-clobber protocol.
pub fn save_temporary(
    image: &RgbaImage,
    options: &ExportOptions,
    cancel: &Cancellation,
) -> Result<PathBuf> {
    if u64::from(image.width()) * u64::from(image.height()) > crate::pipeline::MAX_PIXELS {
        return screen::save(image, options, cancel);
    }
    if let ExportFormat::Target(kib) = options.format {
        return target::save(image, None, options, kib, cancel);
    }
    save_using(image, None, options, cancel, |file, icc| {
        encode(file, image, options, icc, cancel)
    })
}

fn save_new_using(
    image: &RgbaImage,
    original: &Path,
    options: &ExportOptions,
    cancel: &Cancellation,
    encoder: impl FnOnce(&mut std::fs::File, &[u8]) -> Result<()>,
) -> Result<PathBuf> {
    save_using(image, Some(original), options, cancel, encoder)
}

fn save_using(
    image: &RgbaImage,
    original: Option<&Path>,
    options: &ExportOptions,
    cancel: &Cancellation,
    encoder: impl FnOnce(&mut std::fs::File, &[u8]) -> Result<()>,
) -> Result<PathBuf> {
    cancel.check()?;
    crate::pipeline::validate_dimensions(image.width(), image.height())?;
    let _reservation =
        crate::memory::reserve(image.as_raw().len() as u64 * 4 + crate::memory::OVERHEAD)?;
    let destination = &options.destination;
    if destination.exists() {
        return Err(ToolError::Invalid(
            "目标名称已存在，请选择新名称；不会覆盖任何文件".into(),
        ));
    }
    if original.is_some_and(|original| destination == original) {
        return Err(ToolError::Invalid("不能覆盖原图，请导出新副本".into()));
    }
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    // tempfile creates exclusively in the same directory, allowing an atomic no-clobber commit.
    let mut temp = tempfile::Builder::new()
        .prefix(".light-image-export-")
        .suffix(".tmp")
        .tempfile_in(parent)?;
    let icc = srgb_profile()?;
    let encoded = encoder(temp.as_file_mut(), &icc);
    cancel.check()?;
    encoded?;
    temp.as_file_mut().sync_all()?;
    cancel.check()?;
    if options.format == ExportFormat::Avif {
        if temp.as_file().metadata()?.len() > crate::pipeline::MAX_INPUT_BYTES {
            return Err(ToolError::Invalid("AVIF 超过 64 MiB，未发布".into()));
        }
        let decoded = crate::modern_formats::decode(&std::fs::read(temp.path())?, cancel)?;
        if decoded.image.dimensions() != image.dimensions()
            || decoded.info.format != crate::modern_formats::ModernFormat::Avif
            || decoded.orientation != image::metadata::Orientation::NoTransforms
            || image.pixels().any(|p| p[3] < 220) && decoded.image.pixels().all(|p| p[3] == 255)
        {
            return Err(ToolError::Invalid(
                "AVIF 回读尺寸、方向或透明通道不符，未发布".into(),
            ));
        }
    } else {
        validate_encoded(temp.path(), image, options.format, &icc)?;
    }
    publish_validated(temp, destination, cancel)
}

fn publish_validated(
    temp: tempfile::NamedTempFile,
    destination: &Path,
    cancel: &Cancellation,
) -> Result<PathBuf> {
    cancel.publish(|| {
        temp.persist_noclobber(destination)
            .map_err(|e| ToolError::Io(e.error))?;
        Ok(destination.to_owned())
    })
}

fn srgb_profile() -> Result<Vec<u8>> {
    moxcms::ColorProfile::new_srgb()
        .encode()
        .map_err(|e| ToolError::Invalid(format!("输出 sRGB ICC 失败：{e}")))
}

#[derive(Default)]
struct CountBytes(u64);
impl Write for CountBytes {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0 += buf.len() as u64;
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Measure the actual encoder output without creating a file or retaining encoded data.
pub fn encoded_size(
    image: &RgbaImage,
    options: &ExportOptions,
    cancel: &Cancellation,
) -> Result<u64> {
    cancel.check()?;
    crate::pipeline::validate_dimensions(image.width(), image.height())?;
    let _reservation =
        crate::memory::reserve(image.as_raw().len() as u64 * 2 + crate::memory::OVERHEAD)?;
    if let ExportFormat::Target(kib) = options.format {
        return target::fit(image, options, kib, cancel).map(|v| v.2);
    }
    let mut count = CountBytes::default();
    let result = encode(&mut count, image, options, &srgb_profile()?, cancel);
    cancel.check()?;
    result?;
    Ok(count.0)
}

/// A bounded representation. JPEG is encoded and decoded at the selected quality
/// after flattening. Size measurement uses the full image in a separate task.
pub fn preview(
    image: &RgbaImage,
    options: &ExportOptions,
    cancel: &Cancellation,
) -> Result<crate::memory::Pixels> {
    cancel.check()?;
    let mut reservation =
        crate::memory::reserve(image.as_raw().len() as u64 / 2 + 12 * 1024 * 1024)?;
    let small = crate::resample::fit_to_edge(image, 512, cancel)?;
    let output = if options.format == ExportFormat::Jpeg {
        let mut data = Vec::new();
        encode(&mut data, &small, options, &srgb_profile()?, cancel)?;
        cancel.check()?;
        image::load_from_memory_with_format(&data, image::ImageFormat::Jpeg)?.into_rgba8()
    } else {
        small
    };
    cancel.check()?;
    crate::memory::Pixels::from_reserved(output, &mut reservation)
}

fn encode(
    file: impl Write,
    image: &RgbaImage,
    options: &ExportOptions,
    icc: &[u8],
    cancel: &Cancellation,
) -> Result<()> {
    let writer = CancellableWriter {
        inner: file,
        cancel,
    };
    match options.format {
        ExportFormat::Png => {
            let mut encoder = PngEncoder::new(writer);
            encoder
                .set_icc_profile(icc.to_vec())
                .map_err(image::ImageError::Unsupported)?;
            encoder.write_image(
                image.as_raw(),
                image.width(),
                image.height(),
                image::ExtendedColorType::Rgba8,
            )
        }
        ExportFormat::Webp => {
            let mut encoder = image::codecs::webp::WebPEncoder::new_lossless(writer);
            encoder
                .set_icc_profile(icc.to_vec())
                .map_err(image::ImageError::Unsupported)?;
            encoder.write_image(
                image.as_raw(),
                image.width(),
                image.height(),
                image::ExtendedColorType::Rgba8,
            )
        }
        ExportFormat::Avif => return avif::encode(writer, image, options.quality, cancel),
        ExportFormat::Target(_) => return Err(ToolError::Invalid("尚未匹配目标大小".into())),
        ExportFormat::Jpeg => {
            let rgb = flatten_rows(image, options.matte, || cancel.check())?;
            cancel.check()?;
            let mut encoder = JpegEncoder::new_with_quality(writer, options.quality.clamp(1, 100));
            encoder
                .set_icc_profile(icc.to_vec())
                .map_err(image::ImageError::Unsupported)?;
            encoder.write_image(
                rgb.as_raw(),
                rgb.width(),
                rgb.height(),
                image::ExtendedColorType::Rgb8,
            )
        }
    }?;
    Ok(())
}

fn validate_encoded(
    path: &Path,
    source: &RgbaImage,
    format: ExportFormat,
    icc: &[u8],
) -> Result<()> {
    let reader = ImageReader::open(path)?.with_guessed_format()?;
    let expected = match format {
        ExportFormat::Png => ImageFormat::Png,
        ExportFormat::Webp => ImageFormat::WebP,
        ExportFormat::Avif => ImageFormat::Avif,
        _ => ImageFormat::Jpeg,
    };
    if reader.format() != Some(expected) {
        return Err(ToolError::Invalid("导出回读格式不符，未发布文件".into()));
    }
    let mut decoder = reader.into_decoder()?;
    if decoder.dimensions() != source.dimensions()
        || decoder.orientation()? != image::metadata::Orientation::NoTransforms
        || decoder.icc_profile()?.as_deref() != Some(icc)
        || decoder.exif_metadata()?.is_some()
        || decoder.xmp_metadata()?.is_some()
    {
        return Err(ToolError::Invalid(
            "导出回读尺寸/色彩/元数据校验失败，未发布文件".into(),
        ));
    }
    let decoded = image::DynamicImage::from_decoder(decoder)?;
    if matches!(format, ExportFormat::Png | ExportFormat::Webp) && decoded.to_rgba8() != *source {
        return Err(ToolError::Invalid(
            "无损格式回读像素不符，未发布文件".into(),
        ));
    }
    Ok(())
}

pub fn suggest_path(original: &Path, format: ExportFormat) -> PathBuf {
    let ext = format.extension();
    let stem = original.file_stem().unwrap_or_default().to_string_lossy();
    let parent = original.parent().unwrap_or(Path::new("."));
    for i in 0..10_000 {
        let suffix = if i == 0 {
            "-edited".into()
        } else {
            format!("-edited-{i}")
        };
        let path = parent.join(format!("{stem}{suffix}.{ext}"));
        if !path.exists() {
            return path;
        }
    }
    parent.join(format!("{stem}-edited-{}.{}", std::process::id(), ext))
}

#[cfg(test)]
mod extended_tests {
    use super::*;
    #[test]
    fn webp_preserves_colors_and_avif_is_a_real_image() {
        let dir = tempfile::tempdir().unwrap();
        let src = RgbaImage::from_fn(89, 92, |x, y| {
            image::Rgba([x as u8 * 2, y as u8, 224, if y < 2 { 0 } else { 176 }])
        });
        let mut options = ExportOptions {
            format: ExportFormat::Webp,
            quality: 78,
            matte: [255; 3],
            destination: dir.path().join("test.webp"),
        };
        save_temporary(&src, &options, &Cancellation::default()).unwrap();
        assert_eq!(image::open(&options.destination).unwrap().to_rgba8(), src);
        options.format = ExportFormat::Avif;
        options.destination = dir.path().join("test.avif");
        let mut data = Vec::new();
        let t = Cancellation::default();
        encode(&mut data, &src, &options, &srgb_profile().unwrap(), &t).unwrap();
        let info = crate::modern_formats::inspect(&data, &t).unwrap().unwrap();
        assert_eq!((info.width, info.height), src.dimensions());
        if std::env::current_exe()
            .unwrap()
            .ancestors()
            .skip(1)
            .take(2)
            .any(crate::modern_formats::component_files_present)
        {
            save_temporary(&src, &options, &t).unwrap();
            assert!(options.destination.is_file());
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn jpeg_flatten_checks_cancellation_before_allocation_and_each_row() {
        let pixels = RgbaImage::from_fn(23, 17, |x, y| image::Rgba([x as u8, y as u8, 150, 128]));
        let mut checks = 0;
        let result = flatten_rows(&pixels, [240; 3], || {
            checks += 1;
            if checks == 4 {
                Err(ToolError::Cancelled)
            } else {
                Ok(())
            }
        });
        assert!(matches!(result, Err(ToolError::Cancelled)));
        assert_eq!(checks, 4);
        let output = flatten_rows(&pixels, [240; 3], || Ok(())).unwrap();
        for (source, actual) in pixels.pixels().zip(output.pixels()) {
            let expected: [u8; 3] = std::array::from_fn(|c| {
                ((u32::from(source[c]) * 128 + 240 * 127 + 127) / 255) as u8
            });
            assert_eq!(actual.0, expected);
        }
        assert_eq!(output, flatten(&pixels, [240; 3]));
    }
    #[test]
    fn preview_uses_real_jpeg_quality_and_size_matches_the_written_file() {
        let dir = tempfile::tempdir().unwrap();
        let pixels = image::RgbaImage::from_fn(160, 110, |x, y| {
            image::Rgba([
                (x * 19) as u8,
                (y * 41) as u8,
                (x * y) as u8,
                if y < 15 { 0 } else { 255 },
            ])
        });
        let mut variants = Vec::new();
        for (format, quality, name) in [
            (ExportFormat::Png, 92, "a.png"),
            (ExportFormat::Jpeg, 15, "b.jpg"),
            (ExportFormat::Jpeg, 95, "c.jpg"),
        ] {
            let cancel = Cancellation::default();
            let options = ExportOptions {
                destination: dir.path().join(name),
                format,
                quality,
                matte: [52, 88, 165],
            };
            let size = encoded_size(&pixels, &options, &cancel).unwrap();
            let sample = preview(&pixels, &options, &cancel).unwrap();
            assert!(!options.destination.exists());
            let saved = save_temporary(&pixels, &options, &cancel).unwrap();
            assert_eq!(std::fs::metadata(&saved).unwrap().len(), size);
            assert_eq!(
                sample.as_raw(),
                image::open(saved).unwrap().to_rgba8().as_raw()
            );
            variants.push((size, sample));
        }
        assert!(variants[1].0 < variants[2].0);
        assert_ne!(variants[1].1.as_raw(), variants[2].1.as_raw());
        assert_eq!(variants[0].1.get_pixel(0, 0)[3], 0);
        assert_eq!(variants[1].1.get_pixel(0, 0)[3], 255);
    }
    #[test]
    fn cancelled_encoder_unwinds_only_its_owned_zero_or_partial_temporary() {
        for contents in [b"".as_slice(), b"partial encoding".as_slice()] {
            let dir = tempfile::tempdir().unwrap();
            let original = dir.path().join("original.png");
            let pixels = RgbaImage::from_pixel(10, 10, image::Rgba([10, 20, 30, 128]));
            pixels.save(&original).unwrap();
            let before = std::fs::read(&original).unwrap();
            let unrelated = dir.path().join(".light-image-export-unrelated.tmp");
            std::fs::write(&unrelated, b"unrelated").unwrap();
            let destination = dir.path().join("unfinished.jpg");
            let options = ExportOptions {
                destination: destination.clone(),
                format: ExportFormat::Jpeg,
                quality: 90,
                matte: [255; 3],
            };
            let cancel = Cancellation::default();
            let token = cancel.clone();
            let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
            let original_path = original.clone();
            let worker = std::thread::spawn(move || {
                save_new_using(&pixels, &original_path, &options, &token, |file, _| {
                    file.write_all(contents)?;
                    ready_tx.send(()).unwrap();
                    let started = std::time::Instant::now();
                    while token.check().is_ok() {
                        assert!(started.elapsed() < std::time::Duration::from_secs(5));
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                    token.check()
                })
            });
            ready_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
            cancel.cancel();
            assert!(matches!(worker.join().unwrap(), Err(ToolError::Cancelled)));
            assert!(!destination.exists());
            assert_eq!(std::fs::read(&original).unwrap(), before);
            assert_eq!(std::fs::read(&unrelated).unwrap(), b"unrelated");
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
        }
    }
    #[test]
    fn cancellation_before_final_publication_removes_validated_temp_and_never_publishes() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.png");
        let pixels = RgbaImage::from_pixel(10, 10, image::Rgba([10, 20, 30, 128]));
        pixels.save(&original).unwrap();
        let original_bytes = std::fs::read(&original).unwrap();
        let options = ExportOptions {
            destination: dir.path().join("copy.png"),
            format: ExportFormat::Png,
            quality: 90,
            matte: [255; 3],
        };
        let cancel = Cancellation::default();
        let mut temp = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let icc = moxcms::ColorProfile::new_srgb().encode().unwrap();
        encode(temp.as_file_mut(), &pixels, &options, &icc, &cancel).unwrap();
        temp.as_file_mut().sync_all().unwrap();
        validate_encoded(temp.path(), &pixels, options.format, &icc).unwrap();
        cancel.cancel();
        assert!(matches!(
            publish_validated(temp, &options.destination, &cancel),
            Err(ToolError::Cancelled)
        ));
        assert!(!options.destination.exists());
        assert_eq!(std::fs::read(&original).unwrap(), original_bytes);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
    #[test]
    fn publication_gate_winner_reports_real_success_when_another_thread_cancels() {
        let dir = tempfile::tempdir().unwrap();
        let pixels = RgbaImage::from_pixel(10, 10, image::Rgba([10, 20, 30, 128]));
        let options = ExportOptions {
            destination: dir.path().join("copy.png"),
            format: ExportFormat::Png,
            quality: 90,
            matte: [255; 3],
        };
        let cancel = Cancellation::default();
        let mut temp = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let icc = moxcms::ColorProfile::new_srgb().encode().unwrap();
        encode(temp.as_file_mut(), &pixels, &options, &icc, &cancel).unwrap();
        validate_encoded(temp.path(), &pixels, options.format, &icc).unwrap();
        let concurrent_cancel = cancel.clone();
        let result = cancel
            .publish(|| {
                std::thread::spawn(move || concurrent_cancel.cancel())
                    .join()
                    .unwrap();
                temp.persist_noclobber(&options.destination)
                    .map_err(|error| ToolError::Io(error.error))?;
                Ok(options.destination.clone())
            })
            .unwrap();
        assert_eq!(result, options.destination);
        assert_eq!(image::open(&result).unwrap().into_rgba8(), pixels);
        cancel.cancel();
        assert!(matches!(cancel.check(), Err(ToolError::Cancelled)));
        assert!(matches!(
            crate::edit::apply(&pixels, &crate::edit::EditOp::Rotate90, &cancel),
            Err(ToolError::Cancelled)
        ));
        assert!(cancel.publish(|| Ok(())).is_err());
    }
    #[test]
    fn partial_disk_full_cancel_and_panic_never_publish_and_retry_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.png");
        let pixels = RgbaImage::from_pixel(10, 10, image::Rgba([10, 20, 30, 128]));
        pixels.save(&original).unwrap();
        let before = std::fs::read(&original).unwrap();
        let options = ExportOptions {
            destination: dir.path().join("copy.png"),
            format: ExportFormat::Png,
            quality: 90,
            matte: [255; 3],
        };
        let result = save_new_using(
            &pixels,
            &original,
            &options,
            &Cancellation::default(),
            |file, _| {
                file.write_all(b"partial encoding")?;
                Err(ToolError::Io(io::Error::from_raw_os_error(112)))
            },
        );
        assert!(result.is_err());
        let token = Cancellation::default();
        let result = save_new_using(&pixels, &original, &options, &token, |file, _| {
            file.write_all(b"partial encoding")?;
            token.cancel();
            Ok(())
        });
        assert!(matches!(result, Err(ToolError::Cancelled)));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            save_new_using(
                &pixels,
                &original,
                &options,
                &Cancellation::default(),
                |file, _| {
                    file.write_all(b"partial encoding")?;
                    panic!("injected encoding panic")
                },
            )
        }));
        assert!(result.is_err());
        assert!(!options.destination.exists());
        assert_eq!(std::fs::read(&original).unwrap(), before);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        save_new(&pixels, &original, &options, &Cancellation::default()).unwrap();
        assert!(options.destination.exists());
    }
}
