//! A sticker shares the existing full-resolution display tiles. Keeping a
//! Pixels Arc would also retain the source buffer and every cached zoom level.
use super::{Pixels, Result, Zone, invalid, memory};
use crate::memory::{DISPLAY_TILE_EDGE, PreparedDisplay, Reservation};
use std::{io::Write, sync::Arc};

#[derive(Clone)]
pub enum Source {
    Image(Arc<Pixels>),
    Sticker(Arc<Frozen>),
}
pub struct Frozen {
    display: Arc<PreparedDisplay>,
    colors: Option<AlphaColors>,
}

// Premultiplication is lossy. Store only the RGB of pixels with alpha < 255,
// in scanline order. The alpha itself is already present in the display tiles.
struct AlphaColors {
    start: Vec<usize>,
    rgb: Vec<[u8; 3]>,
    _budget: Reservation,
}

impl Source {
    pub fn frozen(src: &Pixels, display: Arc<PreparedDisplay>) -> Result<Self> {
        if display.level != 0 || src.dimensions() != display.dimensions.into() {
            return Err(invalid("贴图需要原尺寸显示数据"));
        }
        let colors = if display.has_alpha {
            let count = src.pixels().filter(|p| p[3] != 255).count();
            let budget =
                memory::reserve((count * 3 + src.height() as usize * size_of::<usize>()) as u64)?;
            let mut start = Vec::with_capacity(src.height() as usize);
            let mut rgb = Vec::with_capacity(count);
            for row in src.rows() {
                start.push(rgb.len());
                rgb.extend(row.filter(|p| p[3] != 255).map(|p| [p[0], p[1], p[2]]));
            }
            Some(AlphaColors {
                start,
                rgb,
                _budget: budget,
            })
        } else {
            None
        };
        Ok(Self::Sticker(Arc::new(Frozen { display, colors })))
    }
    pub fn matches(&self, pixels: &Arc<Pixels>) -> bool {
        matches!(self,Self::Image(source) if Arc::ptr_eq(source,pixels))
    }
    pub fn dimensions(&self) -> [u32; 2] {
        match self {
            Self::Image(src) => src.dimensions().into(),
            Self::Sticker(src) => src.display.dimensions,
        }
    }
    pub fn copy(&self, zone: Zone) -> Result<Pixels> {
        let area = zone
            .clipped(self.dimensions())
            .ok_or_else(|| invalid("请在图片内框选"))?;
        if let Self::Image(src) = self {
            return area.copy(src);
        }
        let size = memory::rgba_bytes(area.w, area.h);
        let mut budget = memory::reserve(size)?;
        let mut bytes = Vec::with_capacity(size as usize);
        self.write_area(&mut bytes, area)?;
        let image = image::RgbaImage::from_raw(area.w, area.h, bytes)
            .ok_or_else(|| invalid("贴图像素不完整"))?;
        Pixels::from_reserved(image, &mut budget)
    }
    pub(super) fn write_area(&self, output: &mut impl Write, area: Zone) -> std::io::Result<()> {
        match self {
            Self::Image(src) => {
                for y in area.y..area.bottom() {
                    let pos = (y as usize * src.width() as usize + area.x as usize) * 4;
                    output.write_all(&src.as_raw()[pos..pos + area.w as usize * 4])?;
                }
            }
            Self::Sticker(frozen) => {
                let cols = frozen.display.dimensions[0].div_ceil(DISPLAY_TILE_EDGE) as usize;
                let mut row = Vec::with_capacity(area.w as usize * 4);
                for y in area.y..area.bottom() {
                    row.clear();
                    let index = (y / DISPLAY_TILE_EDGE) as usize * cols;
                    let mut rgb = frozen
                        .colors
                        .as_ref()
                        .map(|c| c.rgb[c.start[y as usize]..].iter());
                    for tile in &frozen.display.tiles[index..index + cols] {
                        if tile.x >= area.right() {
                            break;
                        }
                        let width = tile.image.width();
                        let start = (y - tile.y) as usize * width;
                        let lo = area.x.saturating_sub(tile.x).min(width as u32) as usize;
                        let hi = (area.right() - tile.x).min(width as u32) as usize;
                        let colors = &tile.image.pixels[start..start + hi];
                        if let Some(rgb) = &mut rgb {
                            for (x, color) in colors.iter().enumerate() {
                                let [r, g, b, a] = color.to_array();
                                let [r, g, b] = if a == 255 {
                                    [r, g, b]
                                } else {
                                    *rgb.next().ok_or_else(|| {
                                        std::io::Error::other("贴图颜色数据不完整")
                                    })?
                                };
                                if x >= lo {
                                    row.extend_from_slice(&[r, g, b, a]);
                                }
                            }
                        } else {
                            for color in &colors[lo..] {
                                row.extend_from_slice(&color.to_array());
                            }
                        }
                    }
                    output.write_all(&row)?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frozen_crop_round_trips_partial_and_hidden_colors_across_tile_boundaries() {
        for has_alpha in [true, false] {
            let image = image::RgbaImage::from_fn(DISPLAY_TILE_EDGE + 11, 6, |x, y| {
                image::Rgba([
                    193,
                    x as u8,
                    (y * 17) as u8,
                    if has_alpha {
                        [0, 8, 156, 255][(x % 4) as usize]
                    } else {
                        255
                    },
                ])
            });
            let pixels = Arc::new(Pixels::from_image(image.clone()).unwrap());
            let weak = Arc::downgrade(&pixels);
            let display = pixels
                .prepare_display(&crate::Cancellation::default())
                .unwrap()
                .clone();
            let frozen = Source::frozen(&pixels, display).unwrap();
            drop(pixels);
            assert!(weak.upgrade().is_none());
            for area in [
                Zone::new(DISPLAY_TILE_EDGE - 7, 1, 15, 4),
                Zone::new(DISPLAY_TILE_EDGE + 1, 0, 5, 6),
            ] {
                let crop = frozen.copy(area).unwrap();
                let expected =
                    image::imageops::crop_imm(&image, area.x, area.y, area.w, area.h).to_image();
                assert_eq!(&*crop, &expected);
            }
        }
    }
}
