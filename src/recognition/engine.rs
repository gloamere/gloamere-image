//! PP-OCRv5 mobile DB detector and CTC recognizer. Only the short-lived worker
//! loads the fixed local inference runtime. No image files or OCR cache on disk.
use super::{Document, Line, Result, ToolError, Zone, invalid};
use image::{RgbaImage, imageops};
use ort::{session::Session, value::Tensor};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::Read,
    path::Path,
};

const MAX_LINES: usize = 800;
const MAX_CHARS: usize = 60_000;
const MAX_BOXES: usize = 4096;
const PACK: &str = "third-party-notices/recognition/runtime";
const LOCK: &str = include_str!("runtime-lock.json");

fn verified(root: &Path, name: &str) -> Result<(File, Vec<u8>)> {
    let path = root.join(name);
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        };
        options
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let mut file = options
        .open(&path)
        .map_err(|_| invalid("缺少离线文字组件，请安装随软件提供的识别包"))?;
    let meta = file.metadata()?;
    let damaged = || invalid("离线文字组件校验失败，请重新安装识别包");
    if !meta.is_file() || meta.len() > 20_000_000 {
        return Err(damaged());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    (&mut file).take(20_000_001).read_to_end(&mut bytes)?;
    let lock: serde_json::Value = serde_json::from_str(LOCK).map_err(|_| damaged())?;
    if lock["files"][name] != format!("{:x}", Sha256::digest(&bytes)) {
        return Err(damaged());
    }
    Ok((file, bytes))
}

fn failed<E: std::fmt::Display>(_: E) -> ToolError {
    invalid("本地文字识别失败，请检查离线组件或缩小选区")
}
fn session(root: &Path, name: &str) -> Result<Session> {
    let (_, model) = verified(root, name)?;
    Session::builder()
        .map_err(failed)?
        .with_intra_threads(3)
        .map_err(failed)?
        .with_inter_threads(1)
        .map_err(failed)?
        .with_intra_op_spinning(false)
        .map_err(failed)?
        .with_inter_op_spinning(false)
        .map_err(failed)?
        .commit_from_memory(&model)
        .map_err(failed)
}

pub(super) struct Engines {
    det: Session,
    rec: Session,
    dictionary: Vec<String>,
    _libraries: (File, File),
}
pub(super) fn runtime() -> Result<(std::path::PathBuf, File, File)> {
    let exe = std::env::current_exe()?;
    let parent = exe.parent().ok_or_else(|| invalid("无法定位离线组件"))?;
    let dir = if parent.ends_with("runtime") {
        parent.parent().unwrap_or(parent)
    } else {
        parent
    };
    let root = dir.join(PACK);
    // Hold both DLLs open without write or delete sharing throughout inference.
    let runtime = verified(&root, "onnxruntime.dll")?.0;
    let providers = verified(&root, "onnxruntime_providers_shared.dll")?.0;
    ort::init_from(root.join("onnxruntime.dll"))
        .map_err(failed)?
        .with_telemetry(false)
        .commit();
    Ok((root, runtime, providers))
}
impl Engines {
    pub(super) fn load() -> Result<Self> {
        let (root, runtime, providers) = runtime()?;
        let det = session(&root, "det.onnx")?;
        let rec = session(&root, "rec.onnx")?;
        let dictionary = rec
            .metadata()
            .map_err(failed)?
            .custom("character")
            .ok_or_else(|| invalid("识别字典缺失"))?
            .split('\n')
            .map(str::to_owned)
            .collect();
        Ok(Self {
            det,
            rec,
            dictionary,
            _libraries: (runtime, providers),
        })
    }

    pub(super) fn read(&mut self, img: &RgbaImage) -> Result<Document> {
        // Estimate on a sparse projection. Keep the original for unskewed
        // images, then project every box back to source coordinates.
        use crate::studio::scan::{Rotation, estimate};
        let skew = if img.width() >= 120 && img.height() >= 60 && img.as_raw().len() <= 64_000_000 {
            estimate(img)
        } else {
            0.
        };
        if skew == 0. {
            return self.read_aligned(img);
        }
        let map = Rotation::new(img, skew);
        let rotated = map.apply(img, &crate::Cancellation::default())?;
        let mut doc = self.read_aligned(&rotated)?;
        if doc.lines.is_empty() {
            return self.read_aligned(img);
        }
        for line in &mut doc.lines {
            line.bounds = source_box(map, line.bounds, img.dimensions());
            for glyph in &mut line.glyphs {
                *glyph = source_box(map, *glyph, img.dimensions());
            }
        }
        Ok(doc)
    }
    fn read_aligned(&mut self, img: &RgbaImage) -> Result<Document> {
        let det = &mut self.det;
        let mut boxes = Vec::new();
        let mut doc = Document::default();
        for tile in tiles(img.width(), img.height()) {
            detect(det, img, tile, &mut boxes)?;
            if boxes.len() >= MAX_BOXES {
                doc.truncated = true;
                break;
            }
        }
        let mut boxes = order(boxes);
        separate_cells(img, &mut boxes);
        if boxes.is_empty() && img.width() >= img.height() * 2 && img.height() <= 180 {
            boxes.push(Zone::new(0, 0, img.width(), img.height()));
        }
        if boxes.is_empty() {
            return Ok(doc);
        }
        let rec = &mut self.rec;
        let dictionary: Vec<&str> = std::iter::once("")
            .chain(self.dictionary.iter().map(String::as_str))
            .chain([" "])
            .collect();
        let mut chars = 0;
        for (index, r) in boxes.into_iter().enumerate() {
            if index >= MAX_LINES || chars >= MAX_CHARS {
                doc.truncated = true;
                break;
            }
            if let Some(line) = recognize(rec, img, r, &dictionary)? {
                chars += line.glyphs.len();
                doc.lines.push(line);
            }
        }
        Ok(doc)
    }
}

fn source_box(map: crate::studio::scan::Rotation, r: Zone, (w, h): (u32, u32)) -> Zone {
    let corners = [
        (r.x, r.y),
        (r.right(), r.y),
        (r.x, r.bottom()),
        (r.right(), r.bottom()),
    ]
    .map(|(x, y)| map.to_source(x as f32, y as f32));
    let (mut left, mut top, mut right, mut bottom) = (w - 1, h - 1, 0, 0);
    for (x, y) in corners {
        left = left.min(x.floor() as u32);
        top = top.min(y.floor() as u32);
        right = right.max(x.ceil() as u32);
        bottom = bottom.max(y.ceil() as u32);
    }
    Zone::new(
        left,
        top,
        right.min(w).saturating_sub(left).max(1),
        bottom.min(h).saturating_sub(top).max(1),
    )
}

/// Stretch a narrow range only, so ordinary screenshots retain their colors.
fn stretch(input: &mut RgbaImage) {
    let mut bins = [0usize; 256];
    for p in input.pixels() {
        bins[((p[0] as usize * 54 + p[1] as usize * 183 + p[2] as usize * 19) >> 8).min(255)] += 1;
    }
    let quantile = |amount: usize| {
        let mut seen = 0usize;
        bins.iter()
            .position(|&count| {
                seen += count;
                seen > amount
            })
            .unwrap_or(255)
    };
    let total = input.as_raw().len() / 4;
    let (a, b) = (quantile(total / 200), quantile(total - total / 200 - 1));
    if !(10..151).contains(&(b - a)) {
        return;
    }
    for p in input.pixels_mut() {
        for c in &mut p.0[..3] {
            *c = (((*c as usize).saturating_sub(a) * 226 / (b - a)).min(226) + 14) as u8;
        }
    }
}

fn tiles(w: u32, h: u32) -> Vec<Zone> {
    fn axis(n: u32) -> Vec<(u32, u32)> {
        if n <= 2048 {
            return vec![(0, n)];
        }
        let count = (n - 112).div_ceil(1536);
        let step = (n - 112).div_ceil(count);
        (0..count)
            .map(|i| (i * step, (step + 112).min(n - i * step)))
            .collect()
    }
    axis(h)
        .into_iter()
        .flat_map(|(y, b)| axis(w).into_iter().map(move |(x, a)| Zone::new(x, y, a, b)))
        .collect()
}

fn tensor(img: &RgbaImage, width: u32, det: bool) -> Result<Tensor<f32>> {
    let plane = (width * img.height()) as usize;
    let mut data = vec![0f32; 3 * plane];
    for (x, y, pixel) in img.enumerate_pixels() {
        let i = (y * width + x) as usize;
        for c in 0..3 {
            let v = f32::from(pixel[2 - c]) / 255.;
            data[c * plane + i] = if det {
                (v - [0.485, 0.456, 0.406][c]) / [0.229, 0.224, 0.225][c]
            } else {
                2. * v - 1.
            };
        }
    }
    Tensor::from_array((
        [1usize, 3, img.height() as usize, width as usize],
        data.into_boxed_slice(),
    ))
    .map_err(failed)
}

fn detect(session: &mut Session, img: &RgbaImage, tile: Zone, out: &mut Vec<Zone>) -> Result<()> {
    let scale = (1216. / tile.w.max(tile.h) as f32).min(2.);
    let side = |n: u32| ((n as f32 * scale / 32.).round() as u32).max(1) * 32;
    let (w, h) = (side(tile.w), side(tile.h));
    let view = imageops::crop_imm(img, tile.x, tile.y, tile.w, tile.h);
    let mut input = imageops::resize(&*view, w, h, imageops::FilterType::Triangle);
    stretch(&mut input);
    let outputs = session
        .run(ort::inputs!["x"=>tensor(&input,w,true)?])
        .map_err(failed)?;
    let (shape, data) = outputs
        .get("fetch_name_0")
        .ok_or_else(|| invalid("文字检测输出缺失"))?
        .try_extract_tensor::<f32>()
        .map_err(failed)?;
    if **shape != [1, 1, i64::from(h), i64::from(w)] {
        return Err(invalid("文字检测尺寸无效"));
    }
    components(data, w, h, tile, out);
    Ok(())
}

// Follow connected strokes above the DB threshold and expand the shrunken
// text kernels. The map is bounded by the detector input, even on long pages.
fn components(data: &[f32], w: u32, h: u32, tile: Zone, out: &mut Vec<Zone>) {
    let mut mask: Vec<_> = data.iter().map(|v| *v > 0.30).collect();
    let mut pending = Vec::new();
    for seed in 0..mask.len() {
        if !mask[seed] {
            continue;
        }
        mask[seed] = false;
        pending.push(seed);
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        let mut count = 0;
        let mut sum = 0.;
        while let Some(i) = pending.pop() {
            let (x, y) = (i as u32 % w, i as u32 / w);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
            count += 1;
            sum += data[i];
            for yy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for xx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let j = (yy * w + xx) as usize;
                    if std::mem::take(&mut mask[j]) {
                        pending.push(j);
                    }
                }
            }
        }
        if count < 12 || sum / (count as f32) < 0.53 || (x1 - x0).min(y1 - y0) < 3 {
            continue;
        }
        let sx = tile.w as f32 / w as f32;
        let sy = tile.h as f32 / h as f32;
        let (a, b) = ((x1 - x0) as f32 * sx, (y1 - y0) as f32 * sy);
        let pad = (0.74 * a * b / (a + b)).max(1.);
        let x = (x0 as f32 * sx - pad) as u32;
        let y = (y0 as f32 * sy - pad) as u32;
        let right = ((x1 as f32 * sx + pad).ceil() as u32).min(tile.w);
        let bottom = ((y1 as f32 * sy + pad).ceil() as u32).min(tile.h);
        let r = Zone::new(tile.x + x, tile.y + y, right - x, bottom - y);
        if r.w.min(r.h) >= 4 {
            out.push(r);
        }
        if out.len() >= MAX_BOXES {
            break;
        }
    }
}

fn order(mut boxes: Vec<Zone>) -> Vec<Zone> {
    boxes.sort_by_key(|r| std::cmp::Reverse(r.w * r.h));
    let mut unique: Vec<Zone> = Vec::new();
    for r in boxes {
        if unique.iter().any(|q| {
            let dx = r.right().min(q.right()).saturating_sub(r.x.max(q.x));
            let dy = r.bottom().min(q.bottom()).saturating_sub(r.y.max(q.y));
            dx * dy * 10 >= r.w * r.h * 7
        }) {
            continue;
        }
        unique.push(r);
    }
    unique.sort_by_key(|r| (r.y + r.h / 2, r.x));
    let mut p = 0;
    while p < unique.len() {
        let first = unique[p];
        let mut end = p + 1;
        while end < unique.len() {
            let r = unique[end];
            if first
                .bottom()
                .min(r.bottom())
                .saturating_sub(first.y.max(r.y))
                <= first.h.min(r.h) / 2
            {
                break;
            }
            end += 1;
        }
        unique[p..end].sort_by_key(|r| r.x);
        p = end;
    }
    unique
}

// Expanding two text kernels can include the first letter of a neighbouring
// cell in both crops. Only cut a shallow overlap at a visible blank gutter.
fn separate_cells(img: &RgbaImage, boxes: &mut [Zone]) {
    for i in 1..boxes.len() {
        let (left, right) = (boxes[i - 1], boxes[i]);
        let overlap = left.right().saturating_sub(right.x);
        let top = left.y.max(right.y);
        let bottom = left.bottom().min(right.bottom());
        let height = bottom.saturating_sub(top);
        if !(8..=512).contains(&height)
            || !(3..=height.min(96)).contains(&overlap)
            || overlap * 3 > left.w.min(right.w)
            || 3 * height < 2 * left.h.max(right.h)
            || left.w < left.h
            || right.w < right.h
        {
            continue;
        }
        let (mut run, mut widest, mut boundary) = (0, 0, 0);
        for x in right.x..left.right() {
            let base = img.get_pixel(x, top);
            let blank = (top + 1..bottom).all(|y| {
                let c = img.get_pixel(x, y);
                (0..3).all(|k| c[k].abs_diff(base[k]) <= 6)
            });
            run = if blank { run + 1 } else { 0 };
            if run > widest {
                widest = run;
                boundary = x + 1 - run / 2;
            }
        }
        if widest >= (height / 7).max(3) && widest < overlap {
            boxes[i - 1].w = boundary - left.x;
            boxes[i].x = boundary;
            boxes[i].w = right.right() - boundary;
        }
    }
}

fn recognize(
    rec: &mut Session,
    img: &RgbaImage,
    area: Zone,
    dict: &[&str],
) -> Result<Option<Line>> {
    let mut crop = imageops::crop_imm(img, area.x, area.y, area.w, area.h).to_image();
    let vertical = area.h > area.w * 2;
    if vertical {
        crop = imageops::rotate270(&crop);
    }
    let mut line = recognize_strip(rec, &crop, area, vertical, dict)?;
    if vertical
        && line.as_ref().is_none_or(|l| l.score < 0.88)
        && area.w >= 8
        && area.h <= area.w * 32
    {
        // Upright vertical Chinese is different from a rotated horizontal line.
        let count = (area.h + area.w / 2) / area.w;
        let size = area.w.clamp(12, 80);
        let mut strip = RgbaImage::new(size * count, size);
        for i in 0..count {
            let begin = i * area.h / count;
            let end = (i + 1) * area.h / count;
            let view = imageops::crop_imm(img, area.x, area.y + begin, area.w, end - begin);
            let upright = imageops::resize(&*view, size, size, imageops::FilterType::Triangle);
            imageops::replace(&mut strip, &upright, (i * size) as i64, 0);
        }
        if let Some(mut alt) = recognize_strip(rec, &strip, area, true, dict)?
            && alt.text.chars().count().abs_diff(count as usize) <= 1
            && line.as_ref().is_none_or(|l| alt.score > l.score + 0.03)
        {
            alt.glyphs = Line::plain(&alt.text, Zone::new(0, 0, area.h, area.w))
                .glyphs
                .into_iter()
                .map(|r| Zone::new(area.x, area.y + r.x, area.w, r.w))
                .collect();
            line = Some(alt);
        }
    }
    Ok(line)
}
fn recognize_strip(
    rec: &mut Session,
    crop: &RgbaImage,
    area: Zone,
    vertical: bool,
    dict: &[&str],
) -> Result<Option<Line>> {
    let width = (crop.width() * 48).div_ceil(crop.height()).clamp(12, 1920);
    let padded = width.next_multiple_of(8).max(48);
    let mut resized = imageops::resize(crop, width, 48, imageops::FilterType::Triangle);
    stretch(&mut resized);
    let outputs = rec
        .run(ort::inputs!["x"=>tensor(&resized,padded,false)?])
        .map_err(failed)?;
    let (shape, data) = outputs
        .get("fetch_name_0")
        .ok_or_else(|| invalid("文字识别输出缺失"))?
        .try_extract_tensor::<f32>()
        .map_err(failed)?;
    if shape.len() != 3 || shape[0] != 1 || shape[2] as usize != dict.len() || shape[1] < 1 {
        return Err(invalid("识别字典与模型不匹配"));
    }
    let scale = (crop.width() as f32 * padded as f32) / (width as f32 * shape[1] as f32);
    let mut prev = 0;
    let mut tokens = Vec::new();
    for (t, step) in data.chunks_exact(dict.len()).enumerate() {
        let (id, &prob) =
            step.iter().enumerate().fold(
                (0, &step[0]),
                |best, item| if item.1 > best.1 { item } else { best },
            );
        if id != 0 && id != prev {
            let center = (t as f32 + 0.5) * scale;
            for ch in dict[id].chars().filter(|c| !c.is_control()) {
                tokens.push((ch, center, prob));
            }
        }
        prev = id;
    }
    while tokens.last().is_some_and(|t| t.0.is_whitespace()) {
        tokens.pop();
    }
    let Some(first) = tokens.iter().position(|t| !t.0.is_whitespace()) else {
        return Ok(None);
    };
    let tokens = &tokens[first..];
    let score = tokens.iter().map(|t| t.2).sum::<f32>() / tokens.len() as f32;
    if !score.is_finite() || score < 0.52 || (tokens.len() == 1 && score < 0.73) {
        return Ok(None);
    }
    // CTC often drops separators between columns and adjoining scripts.
    // Reinstate a space only when there is an actual gap in the alignment.
    let tokens = restore_spaces(tokens, crop.height() as f32);
    let length = crop.width();
    let edge = |i: usize| {
        if i == 0 {
            0
        } else if i == tokens.len() {
            length
        } else {
            (((tokens[i - 1].1 + tokens[i].1) * 0.5).round() as u32).min(length - 1)
        }
    };
    let glyphs = (0..tokens.len())
        .map(|i| {
            let pos = edge(i);
            let width = (edge(i + 1) - pos).max(1);
            if vertical {
                Zone::new(area.x, area.y + pos, area.w, width)
            } else {
                Zone::new(area.x + pos, area.y, width, area.h)
            }
        })
        .collect();
    Ok(Some(Line {
        text: tokens.iter().map(|t| t.0).collect(),
        bounds: area,
        glyphs,
        score: score.min(1.),
    }))
}

fn restore_spaces(tokens: &[(char, f32, f32)], height: f32) -> Vec<(char, f32, f32)> {
    let mut result = Vec::with_capacity(tokens.len());
    for (i, &(c, x, p)) in tokens.iter().enumerate() {
        if i > 0 {
            let (a, prev, _) = tokens[i - 1];
            let threshold = if a.is_ascii() && c.is_ascii() {
                0.9
            } else {
                1.04
            };
            if a.is_alphanumeric() && c.is_alphanumeric() && x - prev > height * threshold {
                result.push((' ', (x + prev) * 0.5, 1.));
            }
        }
        result.push((c, x, p));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contrast_and_projected_boxes_stay_bounded() {
        let mut image = RgbaImage::from_fn(320, 110, |x, _| {
            image::Rgba([if x > 45 { 188 } else { 150 }; 4])
        });
        stretch(&mut image);
        assert!(image.get_pixel(0, 0)[0] < 20 && image.get_pixel(300, 0)[0] > 215);
        for angle in [-8., 2., 8.] {
            let map = crate::studio::scan::Rotation::new(&image, angle);
            let r = source_box(map, Zone::new(298, 0, 22, 12), image.dimensions());
            assert_eq!(r.clipped([320, 110]), Some(r));
        }
    }
    #[test]
    fn overlap_is_split_at_a_gutter_without_cutting_adjacent_glyphs() {
        for (paper, ink) in [(250, 34), (20, 228)] {
            let image = RgbaImage::from_fn(320, 80, |x, y| {
                let in_text =
                    ((45..127).contains(&x) || (158..290).contains(&x)) && (33..53).contains(&y);
                image::Rgba([if in_text { ink } else { paper }; 4])
            });
            let mut boxes = [Zone::new(39, 27, 130, 33), Zone::new(152, 29, 146, 28)];
            separate_cells(&image, &mut boxes);
            assert_eq!(boxes[0], Zone::new(39, 27, 116, 33));
            assert_eq!(boxes[1], Zone::new(155, 29, 143, 28));
            assert_eq!(boxes[0].right(), boxes[1].x);
        }
    }

    #[test]
    fn solid_strokes_vertical_text_or_different_rows_are_never_split() {
        let img = RgbaImage::from_fn(300, 95, |x, y| {
            image::Rgba(
                [if x >= 156 && (5..76).contains(&y) {
                    0
                } else {
                    248
                }; 4],
            )
        });
        for originals in [
            [Zone::new(12, 0, 158, 30), Zone::new(157, 0, 120, 30)],
            [Zone::new(12, 0, 158, 30), Zone::new(150, 0, 21, 70)],
            [Zone::new(12, 0, 158, 30), Zone::new(150, 26, 112, 30)],
            [Zone::new(12, 0, 158, 30), Zone::new(120, 0, 146, 30)],
        ] {
            let mut cells = originals;
            separate_cells(&img, &mut cells);
            assert_eq!(cells, originals);
        }
    }

    #[test]
    fn reassembles_overlapping_tiles_in_reading_order() {
        let a = Zone::new(50, 10, 60, 12);
        let b = Zone::new(3, 12, 40, 12);
        let c = Zone::new(4, 30, 64, 15);
        assert_eq!(order(vec![a, b, c, Zone::new(80, 11, 30, 12)]), [b, a, c]);
        let parts = tiles(900, 5200);
        assert_eq!(parts.last().unwrap().bottom(), 5200);
        for pair in parts.windows(2) {
            assert!(pair[0].bottom() >= pair[1].y + 100);
        }
    }
    #[test]
    fn tampered_model_is_rejected_without_loading_code() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("rec.onnx"), b"tampered").unwrap();
        assert!(verified(dir.path(), "rec.onnx").is_err());
    }
}
