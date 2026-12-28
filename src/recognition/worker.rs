use super::{Document, Mode, Result, Source, Zone, codes, engine, invalid};
use crate::Cancellation;
use image::RgbaImage;
use std::{
    io::{Read, Write},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant},
};

const MAX_REPLY: u64 = 8 * 1024 * 1024;
const MAGIC: &[u8; 4] = b"GLR1";
type Reply = std::result::Result<Document, String>;
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

fn checked_size(w: u32, h: u32) -> Result<usize> {
    if w == 0 || h == 0 || w.max(h) > 32768 || u64::from(w) * u64::from(h) > 32_000_000 {
        return Err(invalid("识别范围需在 3200 万像素以内，请缩小选区"));
    }
    Ok((w * h * 4) as usize)
}

fn run(input: &mut impl Read) -> Result<Document> {
    let mut header = [0; 13];
    input.read_exact(&mut header)?;
    if &header[..4] != MAGIC || header[4] > 1 {
        return Err(invalid("识别请求无效"));
    }
    let w = u32::from_le_bytes(header[5..9].try_into().unwrap());
    let h = u32::from_le_bytes(header[9..13].try_into().unwrap());
    let mut bytes = vec![0; checked_size(w, h)?];
    input.read_exact(&mut bytes)?;
    let mut img = RgbaImage::from_raw(w, h, bytes).ok_or_else(|| invalid("像素尺寸无效"))?;
    for p in img.pixels_mut().filter(|p| p[3] != 255) {
        let a = u32::from(p[3]);
        for v in &mut p.0[..3] {
            *v = ((u32::from(*v) * a + 255 * (255 - a) + 127) / 255) as u8;
        }
        p[3] = 255;
    }
    if header[4] == 0 {
        engine::read(&img)
    } else {
        Ok(codes::scan(&img))
    }
}

pub fn worker_main() -> Result<()> {
    let reply: Reply = run(&mut std::io::stdin().lock()).map_err(|e| e.to_string());
    let mut bytes = serde_json::to_vec(&reply).map_err(|_| invalid("识别结果无效"))?;
    if bytes.len() as u64 > MAX_REPLY {
        bytes = serde_json::to_vec(&Reply::Err("识别内容过多，请分区识别".into())).unwrap();
    }
    std::io::stdout().lock().write_all(&bytes)?;
    Ok(())
}

struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Permit;
impl Drop for Permit {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::AcqRel);
    }
}

fn write_crop(mut output: impl Write, src: &Source, area: Zone, mode: Mode) -> std::io::Result<()> {
    output.write_all(MAGIC)?;
    output.write_all(&[u8::from(mode == Mode::Codes)])?;
    output.write_all(&area.w.to_le_bytes())?;
    output.write_all(&area.h.to_le_bytes())?;
    src.write_area(&mut output, area)
}

pub fn recognize(src: Source, area: Zone, mode: Mode, cancel: &Cancellation) -> Result<Document> {
    cancel.check()?;
    let area = area
        .clipped(src.dimensions())
        .ok_or_else(|| invalid("请在图片内框选"))?;
    checked_size(area.w, area.h)?;
    // A detached sticker can perform its own query while the viewer is busy.
    if ACTIVE.fetch_add(1, Ordering::AcqRel) >= 2 {
        ACTIVE.fetch_sub(1, Ordering::AcqRel);
        return Err(invalid("有两个识别任务正在进行，请稍后重试"));
    }
    let _permit = Permit;
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg("--recognition-worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env_remove("ORT_DYLIB_PATH")
        .env("OMP_NUM_THREADS", "2")
        .env("OMP_WAIT_POLICY", "PASSIVE");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = Running(command.spawn()?);
    #[cfg(windows)]
    let _job = crate::modern_formats::windows_job::Job::with_limit(&child.0, 1024 * 1024 * 1024)?;
    let input = child
        .0
        .stdin
        .take()
        .ok_or_else(|| invalid("识别进程输入不可用"))?;
    let output = child
        .0
        .stdout
        .take()
        .ok_or_else(|| invalid("识别进程输出不可用"))?;
    let writer = thread::Builder::new().spawn(move || write_crop(input, &src, area, mode))?;
    let reader = thread::Builder::new().spawn(move || -> std::io::Result<_> {
        let mut bytes = Vec::new();
        output.take(MAX_REPLY + 1).read_to_end(&mut bytes)?;
        Ok(bytes)
    })?;
    let since = Instant::now();
    loop {
        cancel.check()?;
        if since.elapsed() > Duration::from_secs(if mode == Mode::Text { 90 } else { 30 }) {
            return Err(invalid("本次识别用时过长，请框选较小的区域重试"));
        }
        if let Some(status) = child.0.try_wait()? {
            if !status.success() {
                return Err(invalid("本地识别未能完成，请缩小范围后重试"));
            }
            break;
        }
        thread::sleep(Duration::from_millis(15));
    }
    writer.join().map_err(|_| invalid("发送识别区域失败"))??;
    let bytes = reader.join().map_err(|_| invalid("读取识别结果失败"))??;
    cancel.check()?;
    parse(&bytes, area)
}

fn parse(bytes: &[u8], area: Zone) -> Result<Document> {
    if bytes.len() as u64 > MAX_REPLY {
        return Err(invalid("识别结果过大，请分区识别"));
    }
    let reply: Reply = serde_json::from_slice(bytes).map_err(|_| invalid("无法读取识别结果"))?;
    let mut doc = reply.map_err(crate::ToolError::Invalid)?;
    for l in &doc.lines {
        if l.glyphs.is_empty()
            || l.glyphs.len() != l.text.chars().count()
            || !(0.0..=1.0).contains(&l.score)
        {
            return Err(invalid("文字坐标无效"));
        }
    }
    for r in doc
        .lines
        .iter_mut()
        .flat_map(|l| std::iter::once(&mut l.bounds).chain(&mut l.glyphs))
        .chain(doc.codes.iter_mut().map(|c| &mut c.bounds))
    {
        if r.clipped([area.w, area.h]) != Some(*r) {
            return Err(invalid("识别坐标越界"));
        }
        r.shift(area.x, area.y);
    }
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn limits_are_checked_before_allocating() {
        assert!(checked_size(u32::MAX, u32::MAX).is_err());
        assert!(checked_size(8192, 4096).is_err());
        assert!(checked_size(1, 0).is_err());
        assert!(run(&mut &b"GLR1\x00\xff\xff\xff\xff\xff\xff\xff\xff"[..]).is_err());
    }
    #[test]
    fn coordinates_are_relative_only_inside_the_worker() {
        let area = Zone::new(111, 34, 80, 100);
        let bytes = serde_json::to_vec(&Reply::Ok(Document::from_lines(vec![
            super::super::Line::plain("文本", Zone::new(2, 2, 40, 20)),
        ])))
        .unwrap();
        let result = parse(&bytes, area).unwrap();
        assert_eq!(result.lines[0].glyphs[1].x, 133);
        assert!(parse(&bytes, Zone::new(0, 0, 30, 20)).is_err());
    }
}
