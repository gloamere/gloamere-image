//! File order is always explicit. No sorter or directory rescan runs after
//! the user has arranged the images.
use super::*;
use crate::{
    capture::stitch::{Match, Roll},
    pipeline,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Direction {
    #[default]
    Vertical,
    Horizontal,
    Grid,
    Scroll,
    ScrollAcross,
}
#[derive(Clone, Copy)]
pub struct Options {
    pub layout: Direction,
    pub across: u32,
    pub gap: u32,
    pub columns: u32,
    pub background: [u8; 4],
}
impl Default for Options {
    fn default() -> Self {
        Self {
            layout: Direction::Vertical,
            across: 1200,
            gap: 8,
            columns: 3,
            background: [255; 4],
        }
    }
}
pub(super) fn still(path: &Path, cancel: &Cancellation) -> Result<Arc<Pixels>> {
    let result = pipeline::load(path, cancel)?;
    if !result.color_managed
        || result.preview_source.is_some()
        || result.pdf.is_some()
        || result.raw.is_some()
        || result.animation.is_some()
        || result.tiff.is_some_and(|t| t.entries.len() > 1)
        || result.icon.is_some_and(|i| i.entries.len() > 1)
    {
        return Err(invalid(&format!(
            "请先将「{}」的所需页面、帧或预览另存为静态图片",
            path.file_name().unwrap_or_default().to_string_lossy()
        )));
    }
    Ok(result.pixels)
}

fn scaled(input: &Pixels, max_w: u32, max_h: u32, cancel: &Cancellation) -> Result<Pixels> {
    let (w, h) = input.dimensions();
    let scale = (max_w as f64 / w as f64)
        .min(max_h as f64 / h as f64)
        .min(1.);
    let side = |n: u32| ((n as f64 * scale).round() as u32).max(1);
    crate::edit::apply(
        input,
        &crate::edit::EditOp::Resize {
            width: side(w),
            height: side(h),
        },
        cancel,
    )
}
type Placement = ((u32, u32), Vec<(u32, u32)>);
fn layout(sizes: &[(u32, u32)], o: Options) -> Result<Placement> {
    let n = sizes.len() as u32;
    if !(1..=150).contains(&n)
        || sizes
            .iter()
            .any(|&(w, h)| w == 0 || h == 0 || w > 32768 || h > 32768)
        || o.gap > 500
        || !(1..=16).contains(&o.columns)
    {
        return Err(invalid("拼图参数无效，请选择 1 至 150 张图片"));
    }
    let max_w = sizes.iter().map(|s| s.0).max().unwrap();
    let max_h = sizes.iter().map(|s| s.1).max().unwrap();
    let mut offsets = vec![];
    let gap = o.gap;
    let (w, h) = match o.layout {
        Direction::Vertical => {
            let mut y = 0;
            for &(w, h) in sizes {
                offsets.push(((max_w - w) / 2, y));
                y += h + gap;
            }
            (max_w, y - gap)
        }
        Direction::Horizontal => {
            let mut x = 0;
            for &(w, h) in sizes {
                offsets.push((x, (max_h - h) / 2));
                x += w + gap;
            }
            (x - gap, max_h)
        }
        Direction::Grid => {
            let cols = n.min(o.columns);
            let rows = n.div_ceil(cols);
            for (i, &(w, h)) in sizes.iter().enumerate() {
                offsets.push((
                    i as u32 % cols * (max_w + gap) + (max_w - w) / 2,
                    i as u32 / cols * (max_h + gap) + (max_h - h) / 2,
                ));
            }
            ((max_w + gap) * cols - gap, (max_h + gap) * rows - gap)
        }
        _ => return Err(invalid("滚动截图请使用重叠拼接")),
    };
    pipeline::validate_dimensions(w, h)
        .map_err(|_| invalid("拼图超过 1600 万像素，请减小单图边长或分组拼接"))?;
    Ok(((w, h), offsets))
}

pub fn join(
    files: &[PathBuf],
    o: Options,
    progress: impl Fn(usize),
    cancel: &Cancellation,
) -> Result<Pixels> {
    if !(2..=150).contains(&files.len()) || !(48..=8192).contains(&o.across) {
        return Err(invalid("请选择 2 到 150 张图片，并设置合适的边长"));
    }
    cancel.check()?;
    if matches!(o.layout, Direction::Scroll | Direction::ScrollAcross) {
        let first = still(&files[0], cancel)?;
        let mut roll = Roll::new(first, o.layout == Direction::ScrollAcross);
        for (i, path) in files.iter().enumerate().skip(1) {
            progress(i + 1);
            match roll.add(still(path, cancel)?, cancel)? {
                Match::Advance(_) => (),
                Match::Stationary => {
                    return Err(invalid(&format!("第 {} 张与前图重复，请删除后重试", i + 1)));
                }
                Match::Lost => {
                    return Err(invalid(&format!(
                        "第 {} 张没有可靠重叠，请调整顺序或改为普通拼接",
                        i + 1
                    )));
                }
            }
            pipeline::validate_dimensions(roll.output.width(), roll.output.height())?;
        }
        return Arc::try_unwrap(roll.output).map_err(|_| invalid("暂时无法合成拼图"));
    }
    let mut images = vec![];
    let mut area = 0;
    for (i, path) in files.iter().enumerate() {
        progress(i + 1);
        let src = still(path, cancel)?;
        let (w, h) = match o.layout {
            Direction::Vertical => (o.across, u32::MAX),
            Direction::Horizontal => (u32::MAX, o.across),
            _ => (o.across, o.across),
        };
        let img = if src.width() <= w && src.height() <= h {
            src
        } else {
            Arc::new(scaled(&src, w, h, cancel)?)
        };
        area += u64::from(img.width()) * u64::from(img.height());
        if area > pipeline::MAX_PIXELS {
            return Err(invalid("图片总面积过大，请减小单图尺寸"));
        }
        images.push(img);
    }
    let sizes = images.iter().map(|v| v.dimensions()).collect::<Vec<_>>();
    let ((w, h), offsets) = layout(&sizes, o)?;
    let mut budget = memory::reserve(memory::rgba_bytes(w, h))?;
    let mut result = RgbaImage::from_pixel(w, h, Rgba(o.background));
    for (img, (x, y)) in images.into_iter().zip(offsets) {
        cancel.check()?;
        image::imageops::overlay(&mut result, &**img, x.into(), y.into());
    }
    Pixels::from_reserved(result, &mut budget)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn centered_rows_grid_and_empty_final_slot() {
        let sizes = [(22, 24), (24, 10), (20, 20)];
        let mut opts = Options {
            gap: 4,
            columns: 2,
            ..Default::default()
        };
        assert_eq!(
            layout(&sizes, opts).unwrap(),
            ((24, 62), vec![(1, 0), (0, 28), (2, 42)])
        );
        opts.layout = Direction::Horizontal;
        assert_eq!(
            layout(&sizes, opts).unwrap(),
            ((74, 24), vec![(0, 0), (26, 7), (54, 2)])
        );
        opts.layout = Direction::Grid;
        assert_eq!(
            layout(&sizes, opts).unwrap(),
            ((52, 52), vec![(1, 0), (28, 7), (2, 30)])
        );
        assert!(layout(&[(22000, 12000); 2], opts).is_err());
    }
    #[test]
    fn stacking_is_copy_only_and_respects_order() {
        let dir = tempfile::tempdir().unwrap();
        let files = [7u8, 22].map(|v| {
            let path = dir.path().join(format!("{v}.png"));
            RgbaImage::from_pixel(90, 70, Rgba([v, 30, 60, 255]))
                .save(&path)
                .unwrap();
            path
        });
        let p = join(&files, Options::default(), |_| {}, &Cancellation::default()).unwrap();
        assert_eq!(p.dimensions(), (90, 148));
        assert_eq!(p.get_pixel(1, 0)[0], 7);
        assert_eq!(p.get_pixel(1, 72)[0], 255);
        assert_eq!(p.get_pixel(1, 80)[0], 22);
        assert_eq!(fs_count(&dir), 2);
    }
    fn fs_count(dir: &tempfile::TempDir) -> usize {
        std::fs::read_dir(dir).unwrap().count()
    }
}
