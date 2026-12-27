//! Headless thumbnail output for the Explorer shell extension.
//!
//! Explorer asks for a thumbnail by size and expects a bitmap back; the process that
//! produced it must exit immediately. This module writes a 32-bit top-down-sourced
//! image as a bottom-up BGRA DIB, which is exactly what `CreateDIBitmap` consumes and
//! what `BITMAPINFOHEADER` describes without any colour-space metadata to misread.
//!
//! Deliberately BMP and not PNG: a thumbnail path that runs inside the shell must not
//! depend on an image encoder, and a 32-bit DIB is the native currency here.

use crate::{Result, ToolError};
use std::io::Write;
use std::path::Path;

const FILE_HEADER: u32 = 14;
const INFO_HEADER: u32 = 40;
/// 32 bits per pixel, no palette.
const BITS_PER_PIXEL: u16 = 32;
const BI_RGB: u32 = 0;

/// Bytes one thumbnail of `width × height` occupies on disk.
pub fn bmp_len(width: u32, height: u32) -> u64 {
    u64::from(FILE_HEADER + INFO_HEADER) + u64::from(width) * u64::from(height) * 4
}

/// Encode an RGBA image as a 32-bit BMP.
///
/// Rows are written bottom-up, and the alpha channel is preserved: Explorer uses it
/// for the drop shadow it draws under a thumbnail.
pub fn encode_bmp(image: &image::RgbaImage) -> Result<Vec<u8>> {
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return Err(ToolError::Invalid("缩略图尺寸为零".into()));
    }
    let pixel_bytes = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| ToolError::Invalid("缩略图尺寸溢出".into()))?;
    let file_size = u64::from(FILE_HEADER + INFO_HEADER) + pixel_bytes;
    let mut out = Vec::with_capacity(file_size as usize);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(file_size as u32).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(FILE_HEADER + INFO_HEADER).to_le_bytes());
    out.extend_from_slice(&INFO_HEADER.to_le_bytes());
    out.extend_from_slice(&(width as i32).to_le_bytes());
    // A positive height means a bottom-up DIB, which is the only form Explorer's
    // shell image code has always accepted.
    out.extend_from_slice(&(height as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&BITS_PER_PIXEL.to_le_bytes());
    out.extend_from_slice(&BI_RGB.to_le_bytes());
    out.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    debug_assert_eq!(out.len(), (FILE_HEADER + INFO_HEADER) as usize);
    for row in (0..height).rev() {
        for column in 0..width {
            let pixel = image.get_pixel(column, row).0;
            out.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
    }
    Ok(out)
}

/// Encode and write in one step.
pub fn write_bmp(path: &Path, image: &image::RgbaImage) -> Result<()> {
    let bytes = encode_bmp(image)?;
    let mut file = std::fs::File::create_new(path)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    Ok(())
}

/// The stable launcher and the updatable runtime share the same headless entry.
pub fn handle_args(args: &[std::ffi::OsString]) {
    match crate::cli::thumbnail_request(args) {
        Ok(Some(request)) => std::process::exit(render_thumbnail(request)),
        Ok(None) => {}
        Err(error) => {
            log::error!("{error}");
            std::process::exit(2);
        }
    }
}

/// Render one thumbnail and write it beside the caller's output path.
///
/// Distinct exit codes let the shell handler (and our own tests) tell "cannot decode"
/// apart from "cannot write", which is the difference between a broken decoder and a
/// full or read-only cache directory.
fn render_thumbnail(request: crate::cli::ThumbnailRequest) -> i32 {
    let cancel = crate::Cancellation::default();
    let image = match crate::pipeline::thumbnail(&request.path, request.edge.min(256), &cancel) {
        Ok(image) => image,
        Err(error) => {
            log::warn!("缩略图生成失败 {}：{error}", request.path.display());
            return 3;
        }
    };
    match crate::thumbnail::write_bmp(&request.output, &image) {
        Ok(()) => 0,
        Err(error) => {
            log::warn!("缩略图写入失败 {}：{error}", request.output.display());
            4
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> image::RgbaImage {
        image::RgbaImage::from_fn(3, 2, |x, y| {
            image::Rgba([(x * 10) as u8, (y * 20) as u8, 0x7F, 0xFF])
        })
    }

    #[test]
    fn headless_output_does_not_truncate_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("existing.bmp");
        std::fs::write(&file, b"original").unwrap();
        assert!(write_bmp(&file, &sample()).is_err());
        assert_eq!(std::fs::read(file).unwrap(), b"original");
    }

    #[test]
    fn header_describes_a_32_bit_bottom_up_dib() {
        let bytes = encode_bmp(&sample()).expect("encode");
        assert_eq!(&bytes[0..2], b"BM");
        assert_eq!(bytes.len() as u64, bmp_len(3, 2));
        let file_size = u32::from_le_bytes(bytes[2..6].try_into().unwrap());
        assert_eq!(file_size as usize, bytes.len());
        let offset = u32::from_le_bytes(bytes[10..14].try_into().unwrap());
        assert_eq!(offset, FILE_HEADER + INFO_HEADER);
        let header = u32::from_le_bytes(bytes[14..18].try_into().unwrap());
        assert_eq!(header, INFO_HEADER);
        let width = i32::from_le_bytes(bytes[18..22].try_into().unwrap());
        let height = i32::from_le_bytes(bytes[22..26].try_into().unwrap());
        assert_eq!((width, height), (3, 2));
        let planes = u16::from_le_bytes(bytes[26..28].try_into().unwrap());
        let bpp = u16::from_le_bytes(bytes[28..30].try_into().unwrap());
        assert_eq!((planes, bpp), (1, 32));
    }

    #[test]
    fn rows_are_written_bottom_up_and_channels_swapped_to_bgra() {
        let bytes = encode_bmp(&sample()).expect("encode");
        let body = &bytes[(FILE_HEADER + INFO_HEADER) as usize..];
        // First stored row is the *last* image row.
        assert_eq!(&body[0..4], &[0x7F, 20, 0, 255]);
        // Second stored row is the first image row.
        assert_eq!(&body[12..16], &[0x7F, 0, 0, 255]);
        // Last pixel of the first stored row is column 2 of row 1.
        assert_eq!(&body[8..12], &[0x7F, 20, 20, 255]);
    }

    #[test]
    fn empty_images_are_rejected() {
        let empty = image::RgbaImage::new(0, 4);
        assert!(encode_bmp(&empty).is_err());
    }

    #[test]
    fn write_round_trips_through_the_file_system() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("thumb.bmp");
        write_bmp(&path, &sample()).expect("write");
        let bytes = std::fs::read(&path).expect("read");
        assert_eq!(bytes.len() as u64, bmp_len(3, 2));
        assert_eq!(&bytes[0..2], b"BM");
    }
}
