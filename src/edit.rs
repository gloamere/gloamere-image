use crate::{Cancellation, Result, ToolError, pipeline::validate_dimensions};
use image::{
    RgbaImage,
    imageops::{self, FilterType},
};

#[derive(Clone, Debug)]
pub enum EditOp {
    Annotate(crate::annotation::Mark),
    Rotate90,
    Rotate270,
    FlipHorizontal,
    Crop {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },
    Resize {
        width: u32,
        height: u32,
    },
    ResizeText {
        width: u32,
        height: u32,
    },
}

pub fn apply(
    image: &RgbaImage,
    op: &EditOp,
    cancel: &Cancellation,
) -> Result<crate::memory::Pixels> {
    apply_over(image, op, None, cancel)
}
pub fn apply_over(
    image: &RgbaImage,
    op: &EditOp,
    backdrop: Option<&RgbaImage>,
    cancel: &Cancellation,
) -> Result<crate::memory::Pixels> {
    cancel.check()?;
    let mut reservation = crate::memory::reserve(extra_bytes(image, op)?)?;
    let result = match *op {
        EditOp::Annotate(ref mark) => {
            let mut annotated = image.clone();
            mark.render_over(&mut annotated, backdrop.map(|base| (base, [0, 0])), cancel)?;
            annotated
        }
        EditOp::Rotate90 => imageops::rotate90(image),
        EditOp::Rotate270 => imageops::rotate270(image),
        EditOp::FlipHorizontal => imageops::flip_horizontal(image),
        EditOp::Crop {
            x,
            y,
            width,
            height,
        } => {
            validate_dimensions(width, height)?;
            if x.checked_add(width).is_none_or(|v| v > image.width())
                || y.checked_add(height).is_none_or(|v| v > image.height())
            {
                return Err(ToolError::Invalid("裁剪区域必须在图片内".into()));
            }
            imageops::crop_imm(image, x, y, width, height).to_image()
        }
        EditOp::Resize { width, height } => resize_rgba(image, width, height),
        EditOp::ResizeText { width, height } => {
            crate::resample::downscale_text(image, [width, height], cancel)?
        }
    };
    cancel.check()?;
    crate::memory::Pixels::from_reserved(result, &mut reservation)
}

pub(crate) fn resize_rgba(image: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    if image.as_raw().iter().skip(3).step_by(4).all(|&a| a == 255) {
        return imageops::resize(image, width, height, FilterType::Lanczos3);
    }
    // Premultiply alpha so invisible RGB cannot bleed into visible edges.
    let mut premultiplied = image.clone();
    for p in premultiplied.pixels_mut() {
        for c in 0..3 {
            p[c] = ((u16::from(p[c]) * u16::from(p[3]) + 127) / 255) as u8;
        }
    }
    let mut resized = imageops::resize(&premultiplied, width, height, FilterType::Lanczos3);
    for p in resized.pixels_mut() {
        if p[3] == 0 {
            p[0] = 0;
            p[1] = 0;
            p[2] = 0;
        } else {
            for c in 0..3 {
                p[c] = ((u32::from(p[c]) * 255 + u32::from(p[3]) / 2) / u32::from(p[3])).min(255)
                    as u8;
            }
        }
    }
    resized
}

pub fn extra_bytes(image: &RgbaImage, op: &EditOp) -> Result<u64> {
    let (w, h) = image.dimensions();
    Ok(match *op {
        EditOp::Resize { width, height } | EditOp::ResizeText { width, height } => {
            validate_dimensions(width, height)?;
            let scratch = if matches!(op, EditOp::ResizeText { .. }) {
                if width > w || height > h || (width, height) == (w, h) {
                    return Err(ToolError::Invalid("文字增强仅用于缩小图片".into()));
                }
                u64::from(width) * 8
            } else {
                0
            };
            crate::memory::resize_extra(w, h, width, height) + scratch
        }
        EditOp::Crop { width, height, .. } => {
            validate_dimensions(width, height)?;
            crate::memory::rgba_bytes(width, height) + crate::memory::OVERHEAD
        }
        _ => crate::memory::rgba_bytes(w, h) + crate::memory::OVERHEAD,
    })
}
