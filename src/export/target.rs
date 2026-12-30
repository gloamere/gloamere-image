use super::*;
use crate::{
    edit::{self, EditOp},
    memory::Pixels,
};
use std::ops::Deref;

pub(super) enum Frame<'a> {
    Original(&'a RgbaImage),
    Scaled(Pixels),
}
impl Deref for Frame<'_> {
    type Target = RgbaImage;
    fn deref(&self) -> &RgbaImage {
        match self {
            Self::Original(img) => img,
            Self::Scaled(img) => img,
        }
    }
}
/// Prefer keeping all pixels until quality 32, then reduce the dimensions
/// proportionally. Every accepted candidate is measured with the real profile.
pub(super) fn fit<'a>(
    original: &'a RgbaImage,
    options: &ExportOptions,
    kib: u32,
    cancel: &Cancellation,
) -> Result<(Frame<'a>, ExportOptions, u64)> {
    if !(4..=65536).contains(&kib) {
        return Err(ToolError::Invalid(
            "目标大小需在 4 到 65536 KiB 之间".into(),
        ));
    }
    let limit = u64::from(kib) * 1024;
    let mut img = Frame::Original(original);
    let mut options = options.clone();
    options.format = ExportFormat::Jpeg;
    for _ in 0..10 {
        cancel.check()?;
        let max = 96;
        let min = if img.width().min(img.height()) <= 12 {
            8
        } else {
            32
        };
        options.quality = max;
        let size = encoded_size(&img, &options, cancel)?;
        if size <= limit {
            return Ok((img, options, size));
        }
        options.quality = min;
        let mut best = encoded_size(&img, &options, cancel)?;
        if best <= limit {
            let (mut lo, mut hi) = (min, max);
            while lo + 1 < hi {
                options.quality = lo + (hi - lo) / 2;
                let size = encoded_size(&img, &options, cancel)?;
                if size <= limit {
                    lo = options.quality;
                    best = size;
                } else {
                    hi = options.quality;
                }
            }
            options.quality = lo;
            return Ok((img, options, best));
        }
        let ratio = ((limit as f64 / best as f64).sqrt() * 0.94).clamp(0.06, 0.9);
        let side = |n: u32| ((n as f64 * ratio) as u32).max(1);
        let width = side(img.width());
        let height = side(img.height());
        if img.dimensions() == (width, height) {
            break;
        }
        img = Frame::Scaled(edit::apply(
            original,
            &EditOp::Resize { width, height },
            cancel,
        )?);
    }
    Err(ToolError::Invalid(
        "当前图片无法达到目标大小，请提高文件上限".into(),
    ))
}
pub(super) fn save(
    src: &RgbaImage,
    path: Option<&Path>,
    options: &ExportOptions,
    kib: u32,
    cancel: &Cancellation,
) -> Result<PathBuf> {
    let (img, options, _) = fit(src, options, kib, cancel)?;
    save_using(&img, path, &options, cancel, |file, icc| {
        encode(&mut *file, &img, &options, icc, cancel)?;
        if file.metadata()?.len() > u64::from(kib) * 1024 {
            return Err(ToolError::Invalid(
                "实际输出超过目标大小，未发布文件".into(),
            ));
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hard_limit_is_applied_after_encoding_and_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let src = RgbaImage::from_fn(352, 276, |x, y| {
            image::Rgba([(x * y) as u8, (x * 111 + y * 47) as u8, (x ^ y) as u8, 255])
        });
        let mut opts = ExportOptions {
            destination: tmp.path().join("s.jpg"),
            format: ExportFormat::Target(9),
            quality: 100,
            matte: [255; 3],
        };
        let tok = Cancellation::default();
        let expected = encoded_size(&src, &opts, &tok).unwrap();
        save_temporary(&src, &opts, &tok).unwrap();
        let actual = opts.destination.metadata().unwrap().len();
        assert_eq!(expected, actual);
        assert!(actual <= 9 * 1024);
        assert!(image::open(&opts.destination).unwrap().width() < src.width());
        assert!(save_temporary(&src, &opts, &Cancellation::default()).is_err());
        opts.format = ExportFormat::Target(512);
        opts.destination = tmp.path().join("b.jpg");
        save_temporary(&src, &opts, &Cancellation::default()).unwrap();
        assert_eq!(image::open(&opts.destination).unwrap().width(), src.width());
    }
}
