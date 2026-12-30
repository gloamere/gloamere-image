//! Optional, hash-pinned models. The viewer only resizes the input and
//! composites a mask. Inference and vocabulary parsing live in a bounded child.
mod translator;
use super::{Result, ToolError, engine, invalid, worker};
use crate::{
    Cancellation,
    memory::{self, Pixels},
};
use image::{GrayImage, RgbaImage, imageops};
use ort::{session::Session, value::Tensor};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

const LOCK: &str = include_str!("model-lock.json");
const SIDE: u32 = 320;
const COUNT: usize = (SIDE * SIDE) as usize;
const MAX_INPUT: u64 = 4 * COUNT as u64 + 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Component {
    Matte,
    ToEnglish,
    ToChinese,
}
impl Component {
    pub fn label(self) -> &'static str {
        match self {
            Self::Matte => "主体抠图",
            Self::ToEnglish => "中文译英文",
            Self::ToChinese => "英文译中文",
        }
    }
    fn code(self) -> u8 {
        match self {
            Self::Matte => 0,
            Self::ToEnglish => 1,
            Self::ToChinese => 2,
        }
    }
    fn names(self) -> Vec<String> {
        let prefix = match self {
            Self::Matte => return vec!["u2netp.onnx".into()],
            Self::ToEnglish => "zh-en",
            Self::ToChinese => "en-zh",
        };
        [
            "encoder_model_quantized.onnx",
            "decoder_model_quantized.onnx",
            "tokenizer.json",
        ]
        .map(|suffix| format!("{prefix}-{suffix}"))
        .into()
    }
    pub fn present(self) -> bool {
        let Ok(root) = directory() else { return false };
        let Ok(manifest) = serde_json::from_str::<serde_json::Value>(LOCK) else {
            return false;
        };
        self.names().iter().all(|name| {
            fs::symlink_metadata(root.join(name))
                .is_ok_and(|m| m.is_file() && manifest[name]["bytes"].as_u64() == Some(m.len()))
        })
    }
    /// Validate the complete set before publishing any member. Each file
    /// committed is identical to the pinned version, never a library or code.
    pub fn install(self, source: &Path, cancel: &Cancellation) -> Result<()> {
        let root = directory()?;
        let names = self.names();
        fs::create_dir_all(&root)?;
        let mut prepared = Vec::new();
        for name in names {
            cancel.check()?;
            let bytes = verified(source, &name)?;
            let mut tmp = tempfile::NamedTempFile::new_in(&root)?;
            tmp.write_all(&bytes)?;
            tmp.as_file().sync_all()?;
            prepared.push((name, tmp));
        }
        cancel.check()?;
        for (name, tmp) in prepared {
            tmp.persist(root.join(name))
                .map_err(|e| ToolError::Io(e.error))?;
        }
        Ok(())
    }
}

pub fn directory() -> Result<PathBuf> {
    crate::settings::user_settings_path()
        .map(|p| p.with_file_name("models"))
        .ok_or_else(|| invalid("无法定位本地模型目录"))
}
fn verified(dir: &Path, name: &str) -> Result<Vec<u8>> {
    let bad = || invalid("离线模型未通过完整性校验，请重新导入对应组件");
    let manifest: serde_json::Value = serde_json::from_str(LOCK).map_err(|_| bad())?;
    let n = manifest[name]["bytes"]
        .as_u64()
        .filter(|&v| v < 64 * 1024 * 1024)
        .ok_or_else(bad)?;
    let path = dir.join(name);
    let meta = fs::symlink_metadata(&path)
        .map_err(|_| invalid("缺少对应模型，请先在「离线组件」中导入"))?;
    if !meta.is_file() || meta.len() != n {
        return Err(bad());
    }
    let mut bytes = Vec::with_capacity(n as usize);
    fs::File::open(path)?.take(n + 1).read_to_end(&mut bytes)?;
    if bytes.len() != n as usize
        || manifest[name]["sha256"] != format!("{:x}", Sha256::digest(&bytes))
    {
        return Err(bad());
    }
    Ok(bytes)
}
fn failed<E>(_: E) -> ToolError {
    invalid("本地模型无法完成推理，请检查离线组件或减少输入内容")
}
fn session(name: &str) -> Result<Session> {
    let model = verified(&directory()?, name)?;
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

fn mask(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.len() != COUNT * 4 {
        return Err(invalid("抠图输入尺寸错误"));
    }
    let max = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| p[..3].iter())
        .copied()
        .max()
        .unwrap_or(0)
        .max(1) as f32;
    let mut rgb = vec![0.; COUNT * 3];
    for (i, p) in bytes.as_chunks::<4>().0.iter().enumerate() {
        for c in 0..3 {
            rgb[c * COUNT + i] =
                (p[c] as f32 / max - [0.485, 0.456, 0.406][c]) / [0.229, 0.224, 0.225][c];
        }
    }
    let tensor = Tensor::from_array(([1, 3, SIDE as usize, SIDE as usize], rgb.into_boxed_slice()))
        .map_err(failed)?;
    let mut net = session("u2netp.onnx")?;
    let out = net.run(ort::inputs![tensor]).map_err(failed)?;
    let (_, alpha) = out[0].try_extract_tensor::<f32>().map_err(failed)?;
    let (lo, hi) = alpha
        .iter()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), &x| {
            (a.min(x), b.max(x))
        });
    if alpha.len() != COUNT || !lo.is_finite() || !hi.is_finite() || hi - lo < 0.01 {
        return Err(invalid("没有找到明确的主体，请换用对比度更高的图片"));
    }
    Ok(alpha
        .iter()
        .map(|&v| ((v - lo) / (hi - lo) * 255.).round() as u8)
        .collect())
}
pub fn matte(img: &Pixels, edge: i32, cancel: &Cancellation) -> Result<Pixels> {
    cancel.check()?;
    let (w, h) = img.dimensions();
    let bytes = memory::rgba_bytes(w, h);
    let mut budget = memory::reserve(
        bytes * 2 + memory::resize_extra(w, h, SIDE, SIDE) + u64::from(SIDE) * u64::from(h) * 4,
    )?;
    let small: RgbaImage = imageops::resize(&**img, SIDE, SIDE, imageops::FilterType::Triangle);
    let mut payload = Vec::with_capacity(COUNT * 4 + 1);
    payload.push(0);
    payload.extend_from_slice(small.as_raw());
    let alpha = worker::infer(payload, cancel)?;
    if alpha.len() != COUNT {
        return Err(invalid("抠图输出尺寸错误"));
    }
    let alpha = GrayImage::from_raw(SIDE, SIDE, alpha).ok_or_else(|| invalid("抠图结果无效"))?;
    let alpha = imageops::resize(&alpha, w, h, imageops::FilterType::CatmullRom);
    let mut pixels = (**img).clone();
    let edge = edge.clamp(-90, 90) as f32 / 100.;
    for (row, a) in pixels.rows_mut().zip(alpha.rows()) {
        cancel.check()?;
        for (p, m) in row.zip(a) {
            let a = m[0] as f32 / 255.;
            let adjusted = (a + edge * 2. * a.min(1. - a)).clamp(0., 1.);
            p[3] = (p[3] as f32 * adjusted).round() as u8;
            if p[3] == 0 {
                p.0 = [0; 4];
            }
        }
    }
    Pixels::from_reserved(pixels, &mut budget)
}
fn validate(lines: &[String]) -> Result<()> {
    if lines.is_empty() || lines.iter().all(|s| s.trim().is_empty()) {
        return Err(invalid("请输入要翻译的文字"));
    }
    if lines.len() > 30
        || lines.iter().map(|s| s.chars().count()).sum::<usize>() > 1000
        || lines.iter().any(|s| s.chars().count() > 300)
    {
        return Err(invalid(
            "每次可翻译 30 行、共 1000 字，每行不超过 300 字，请分段处理",
        ));
    }
    Ok(())
}
pub fn translate(
    component: Component,
    lines: &[String],
    cancel: &Cancellation,
) -> Result<Vec<String>> {
    validate(lines)?;
    if component == Component::Matte {
        return Err(invalid("请选择翻译方向"));
    }
    let mut payload = vec![component.code()];
    serde_json::to_writer(&mut payload, lines).map_err(failed)?;
    let result: Vec<String> =
        serde_json::from_slice(&worker::infer(payload, cancel)?).map_err(failed)?;
    if result.len() != lines.len() {
        return Err(invalid("翻译结果行数不符"));
    }
    Ok(result)
}
fn run(input: &[u8]) -> Result<Vec<u8>> {
    if input.is_empty() || input.len() as u64 > MAX_INPUT {
        return Err(invalid("模型输入越界"));
    }
    let (_root, _library, _providers) = engine::runtime()?;
    let kind = match input[0] {
        0 => return mask(&input[1..]),
        1 => Component::ToEnglish,
        2 => Component::ToChinese,
        _ => return Err(invalid("未知功能")),
    };
    let lines: Vec<String> = serde_json::from_slice(&input[1..]).map_err(failed)?;
    validate(&lines)?;
    serde_json::to_vec(&translator::translate(kind, lines)?).map_err(failed)
}
pub fn worker_main() -> Result<()> {
    let mut data = Vec::new();
    std::io::stdin()
        .lock()
        .take(MAX_INPUT + 1)
        .read_to_end(&mut data)?;
    let mut output = std::io::stdout().lock();
    match run(&data) {
        Ok(bytes) => {
            output.write_all(&[0])?;
            output.write_all(&bytes)?;
        }
        Err(e) => {
            output.write_all(&[1])?;
            output.write_all(e.to_string().as_bytes())?;
        }
    }
    output.flush()?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn optional_models_cannot_be_substituted() {
        let tmp = tempfile::tempdir().unwrap();
        let name = "u2netp.onnx";
        fs::File::create(tmp.path().join(name))
            .unwrap()
            .set_len(4574861)
            .unwrap();
        assert!(verified(tmp.path(), name).is_err());
        assert!(verified(tmp.path(), "../anything").is_err());
    }
    #[test]
    fn reject_unbounded_work_before_launch() {
        assert!(validate(&["".into()]).is_err());
        assert!(validate(&["长".repeat(301)]).is_err());
        assert!(validate(&vec!["a".into(); 31]).is_err());
        assert!(run(&vec![0; MAX_INPUT as usize + 1]).is_err());
    }
}
