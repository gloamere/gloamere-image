//! Preflight the exact snapshot that will be bound to the batch row's digest.
use super::*;

/// Returns whether this source can only be exported from a reduced preview.
/// Full decoding, color handling and the content comparison still run before publication.
pub fn check_batch_input(
    path: &Path,
    bytes: &Arc<crate::memory::Snapshot>,
    cancel: &Cancellation,
) -> Result<bool> {
    cancel.check()?;
    if bytes.starts_with(b"%PDF-") {
        return Err(ToolError::Invalid("请在查看器中按页导出 PDF".into()));
    }
    if crate::raw_preview::inspect(bytes, cancel)?.is_some()
        || path.extension().is_some_and(|ext| {
            crate::raw_preview::SUPPORTED_EXTENSIONS
                .iter()
                .any(|s| ext.eq_ignore_ascii_case(s))
        })
    {
        return Err(ToolError::Invalid("请单独打开 RAW 并导出内嵌预览".into()));
    }
    if let Some(info) = crate::modern_formats::inspect(bytes, cancel)? {
        validate_dimensions(info.width, info.height)?;
        return Ok(false);
    }
    let format = detected_format(bytes)?;
    if crate::animation::try_load(bytes.clone(), path, format, cancel, Instant::now())?.is_some() {
        return Err(ToolError::Invalid("请单独打开动画并提取需要的帧".into()));
    }
    let _workspace = crate::memory::reserve(MAX_DECODE_BYTES)?;
    let (w, h) = match format {
        ImageFormat::Ico => {
            let icon = crate::icon_container::IconDirectory::parse(bytes, cancel)?;
            let [entry] = icon.entries.as_slice() else {
                return Err(ToolError::Invalid("请单独打开 ICO 并选择尺寸".into()));
            };
            (entry.width, entry.height)
        }
        ImageFormat::Tiff => {
            let tiff = crate::tiff_container::TiffDirectory::parse(bytes, cancel)?;
            let [page] = tiff.entries.as_slice() else {
                return Err(ToolError::Invalid("请单独打开 TIFF 并选择页码".into()));
            };
            (page.width, page.height)
        }
        ImageFormat::Jpeg
        | ImageFormat::Png
        | ImageFormat::Bmp
        | ImageFormat::Gif
        | ImageFormat::WebP => {
            ImageReader::with_format(CancellableReader::new(bytes, cancel), format)
                .into_dimensions()?
        }
        _ => return Err(ToolError::Invalid("不支持此图片格式".into())),
    };
    cancel.check()?;
    if matches!(format, ImageFormat::Jpeg | ImageFormat::Png) && large::divisor(w, h)? > 1 {
        // The validated IHDR chunk stores the interlace method at byte 28.
        if format == ImageFormat::Png && bytes.get(28) != Some(&0) {
            return Err(ToolError::Invalid("超大 PNG 预览不支持交错扫描".into()));
        }
        return Ok(true);
    }
    validate_dimensions(w, h)?;
    Ok(false)
}
