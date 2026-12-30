//! AV1 encoding is CPU-heavy and has no mid-frame cancellation API. Keep
//! it in a short-lived child in the installed application.
use super::*;
use std::{
    io::Read,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn encode_impl(output: impl Write, img: &RgbaImage, quality: u8) -> Result<()> {
    image::codecs::avif::AvifEncoder::new_with_speed_quality(output, 9, quality.clamp(1, 100))
        .with_num_threads(Some(3))
        .write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgba8,
        )?;
    Ok(())
}
pub fn worker_main() -> Result<()> {
    let mut src = io::stdin().lock();
    let mut buf = [0u8; 9];
    src.read_exact(&mut buf)?;
    let w = u32::from_le_bytes(buf[..4].try_into().unwrap());
    let h = u32::from_le_bytes(buf[4..8].try_into().unwrap());
    crate::pipeline::validate_dimensions(w, h)?;
    let mut img = RgbaImage::new(w, h);
    src.read_exact(&mut img)?;
    encode_impl(io::stdout().lock(), &img, buf[8])
}
struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(super) fn encode(
    mut output: impl Write,
    img: &RgbaImage,
    quality: u8,
    cancel: &Cancellation,
) -> Result<()> {
    let exe = std::env::current_exe()?;
    if exe.file_stem().is_none_or(|n| n != "gloamere-image-ui") {
        // Library consumers might not implement the viewer's command line.
        let _budget = crate::memory::reserve(img.as_raw().len() as u64 * 9 + 32 * 1024 * 1024)?;
        return encode_impl(output, img, quality);
    }
    let mut cmd = Command::new(exe);
    cmd.arg("--avif-encoder")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut guard = ChildGuard(cmd.spawn()?);
    #[cfg(windows)]
    let _job = crate::modern_formats::windows_job::Job::with_limit(&guard.0, 1792 * 1024 * 1024)?;
    let mut input = guard
        .0
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("没有编码器输入"))?;
    let reader = guard
        .0
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("没有编码器输出"))?;
    let start = Instant::now();
    let data = thread::scope(|scope| -> Result<Vec<u8>> {
        let io = scope.spawn(move || -> io::Result<Vec<u8>> {
            input.write_all(&img.width().to_le_bytes())?;
            input.write_all(&img.height().to_le_bytes())?;
            input.write_all(&[quality])?;
            input.write_all(img.as_raw())?;
            drop(input);
            let mut data = vec![];
            reader
                .take(crate::pipeline::MAX_INPUT_BYTES + 1)
                .read_to_end(&mut data)?;
            Ok(data)
        });
        while !io.is_finished() {
            if cancel.check().is_err() || start.elapsed() > Duration::from_secs(180) {
                let _ = guard.0.kill();
                cancel.check()?;
                return Err(ToolError::Invalid("AVIF 编码超时，请缩小图片后重试".into()));
            }
            thread::sleep(Duration::from_millis(15));
        }
        Ok(io.join().map_err(|_| io::Error::other("编码任务中断"))??)
    })?;
    cancel.check()?;
    if data.is_empty()
        || data.len() as u64 > crate::pipeline::MAX_INPUT_BYTES
        || !guard.0.wait()?.success()
    {
        return Err(ToolError::Invalid(
            "AVIF 编码失败或超过 64 MiB，请调低质量".into(),
        ));
    }
    output.write_all(&data)?;
    Ok(())
}
