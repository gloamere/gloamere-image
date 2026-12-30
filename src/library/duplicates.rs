//! Explicit, read-only similarity scan. A visual match is always a candidate.
//! Only equal file digests are reported as exact duplicates.
use crate::{Cancellation, Result, ToolError, browsing, pipeline};
use image::RgbaImage;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy)]
struct Signature {
    gradient: u64,
    mean: [u8; 3],
    blocks: [u8; 64],
    ratio: f32,
}
impl Signature {
    fn new(im: &RgbaImage) -> Self {
        let sample = image::imageops::resize(im, 9, 8, image::imageops::FilterType::Triangle);
        let mut blocks = [0; 64];
        let mut mean = [0u32; 3];
        let mut gradient = 0;
        let rgb = |p: &image::Rgba<u8>, i: usize| {
            let a = u32::from(p[3]);
            (u32::from(p[i]) * a + 255 * (255 - a) + 127) / 255
        };
        let luma =
            |p: &image::Rgba<u8>| ((rgb(p, 0) * 54 + rgb(p, 1) * 183 + rgb(p, 2) * 19) >> 8) as u8;
        for (i, (x, y)) in (0..8).flat_map(|y| (0..8).map(move |x| (x, y))).enumerate() {
            let p = sample.get_pixel(x, y);
            let v = luma(p);
            for (k, c) in mean.iter_mut().enumerate() {
                *c += rgb(p, k);
            }
            blocks[i] = v;
            if v > luma(sample.get_pixel(x + 1, y)).saturating_add(3) {
                gradient |= 1 << i;
            }
        }
        Self {
            gradient,
            mean: mean.map(|v| (v / 64) as u8),
            blocks,
            ratio: im.width() as f32 / im.height().max(1) as f32,
        }
    }
    fn distance(self, other: Self) -> Option<u32> {
        let d = (self.gradient ^ other.gradient).count_ones();
        if d > 12
            || (self.ratio / other.ratio - 1.).abs() > 0.075
            || self
                .mean
                .iter()
                .zip(other.mean)
                .any(|(a, b)| a.abs_diff(b) > 26)
        {
            return None;
        }
        let mse = self
            .blocks
            .iter()
            .zip(other.blocks)
            .map(|(a, b)| u32::from(a.abs_diff(b)).pow(2))
            .sum::<u32>()
            / 64;
        (mse <= 680).then_some(d * 2 + (mse as f32).sqrt().round() as u32)
    }
}

#[derive(Clone, Debug)]
pub struct Pair {
    pub a: PathBuf,
    pub b: PathBuf,
    pub exact: bool,
    pub distance: u32,
}
#[derive(Default)]
pub struct Matches {
    pub pairs: Vec<Pair>,
    pub scanned: usize,
    pub skipped: usize,
    pub truncated: bool,
}

fn digest(file: &Path, cancel: &Cancellation) -> Result<[u8; 32]> {
    use std::io::Read;
    let mut src = std::fs::File::open(file)?;
    if !src.metadata()?.is_file() || src.metadata()?.len() > pipeline::MAX_INPUT_BYTES {
        return Err(ToolError::Invalid("文件过大或不可读".into()));
    }
    let mut hash = Sha256::new();
    let mut buf = [0; 64 * 1024];
    let mut size = 0;
    loop {
        cancel.check()?;
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size += n;
        if size as u64 > pipeline::MAX_INPUT_BYTES {
            return Err(ToolError::Invalid("输入文件过大".into()));
        }
        hash.update(&buf[..n]);
    }
    Ok(hash.finalize().into())
}
pub fn find(
    folder: &Path,
    near: bool,
    progress: impl Fn(usize, usize),
    cancel: &Cancellation,
) -> Result<Matches> {
    let mut files = Vec::new();
    let mut sizes = HashMap::<u64, usize>::new();
    for (i, entry) in std::fs::read_dir(folder)?.enumerate() {
        if i >= 50_000 {
            return Err(ToolError::Invalid("目录超过 50000 项，请分组扫描".into()));
        }
        cancel.check()?;
        let entry = entry?;
        if !entry.file_type()?.is_file() || !browsing::supported(&entry.path()) {
            continue;
        }
        if files.len() >= 2000 {
            return Err(ToolError::Invalid(
                "文件夹中图片超过 2000 张，请分组扫描".into(),
            ));
        }
        let n = entry.metadata()?.len();
        *sizes.entry(n).or_default() += 1;
        files.push((entry.path(), n));
    }
    files.sort();
    let mut signatures = Vec::<(Signature, PathBuf)>::new();
    let mut hashes = HashMap::<[u8; 32], PathBuf>::new();
    let mut results = Matches::default();
    for (i, (file, n)) in files.iter().enumerate() {
        cancel.check()?;
        progress(i + 1, files.len());
        if results.pairs.len() >= 1000 {
            results.truncated = true;
            break;
        }
        results.scanned += 1;
        if sizes[n] > 1 {
            match digest(file, cancel) {
                Ok(hash) => {
                    if let Some(same) = hashes.get(&hash) {
                        results.pairs.push(Pair {
                            a: same.clone(),
                            b: file.clone(),
                            exact: true,
                            distance: 0,
                        });
                        continue;
                    }
                    hashes.insert(hash, file.clone());
                }
                Err(ToolError::Cancelled) => return Err(ToolError::Cancelled),
                Err(_) => {
                    results.skipped += 1;
                    continue;
                }
            }
        }
        if near {
            match browsing::thumbnail(file, cancel) {
                Ok(image) => {
                    let sig = Signature::new(&image);
                    if let Some((distance, other)) = signatures
                        .iter()
                        .filter_map(|(key, path)| key.distance(sig).map(|d| (d, path)))
                        .min_by_key(|(d, _)| *d)
                    {
                        results.pairs.push(Pair {
                            a: other.clone(),
                            b: file.clone(),
                            exact: false,
                            distance,
                        });
                    }
                    signatures.push((sig, file.clone()));
                }
                Err(ToolError::Cancelled) => return Err(ToolError::Cancelled),
                Err(_) => results.skipped += 1,
            }
        }
    }
    results.pairs.sort_by_key(|p| (!p.exact, p.distance));
    cancel.check()?;
    Ok(results)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_is_distinct_from_rescaled_and_two_different_flats() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        let a = RgbaImage::from_fn(200, 150, |x, y| {
            image::Rgba([x as u8, y as u8, (x / 10) as u8, 255])
        });
        a.save(p.join("a.png")).unwrap();
        std::fs::copy(p.join("a.png"), p.join("b.png")).unwrap();
        image::imageops::resize(&a, 100, 75, image::imageops::FilterType::Triangle)
            .save(p.join("c.png"))
            .unwrap();
        for (name, c) in [
            ("red.png", [255, 0, 0, 255]),
            ("blue.png", [0, 0, 255, 255]),
        ] {
            RgbaImage::from_pixel(80, 60, image::Rgba(c))
                .save(p.join(name))
                .unwrap();
        }
        let t = Cancellation::default();
        let found = find(p, true, |_, _| {}, &t).unwrap();
        assert_eq!(found.pairs.len(), 2);
        assert!(found.pairs[0].exact);
        assert!(!found.pairs[1].exact);
        assert_eq!(find(p, false, |_, _| {}, &t).unwrap().pairs.len(), 1);
        t.cancel();
        assert!(find(p, true, |_, _| {}, &t).is_err());
        assert_eq!(std::fs::read_dir(p).unwrap().count(), 5);
    }
}
