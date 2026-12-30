//! WinRT is confined to a disposable process with a job object and timeout.
//! The child receives an exact, hash-checked JPEG, never a file system path.
use super::*;
use std::{
    io::Write,
    os::windows::process::CommandExt,
    process::{Child, Command, Stdio},
    thread,
    time::Duration,
};
use windows::{
    Graphics::Imaging::{
        BitmapAlphaMode, BitmapBounds, BitmapDecoder, BitmapPixelFormat, BitmapTransform,
        ColorManagementMode, ExifOrientationMode,
    },
    Storage::Streams::{DataWriter, InMemoryRandomAccessStream},
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
};
struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: created only after RoInitialize succeeds on this thread.
        unsafe { RoUninitialize() }
    }
}
fn decode(bytes: &[u8], size: [u32; 2], r: Region) -> windows::core::Result<Vec<u8>> {
    // SAFETY: one MTA for the worker's lifetime, released last.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }?;
    let _apartment = Apartment;
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream)?;
    writer.WriteBytes(bytes)?;
    if writer.StoreAsync()?.join()? as usize != bytes.len() {
        return Ok(Vec::new());
    }
    writer.DetachStream()?;
    stream.Seek(0)?;
    let decoder =
        BitmapDecoder::CreateWithIdAsync(BitmapDecoder::JpegDecoderId()?, &stream)?.join()?;
    if [decoder.PixelWidth()?, decoder.PixelHeight()?] != size {
        return Ok(Vec::new());
    }
    let transform = BitmapTransform::new()?;
    transform.SetBounds(BitmapBounds {
        X: r.x,
        Y: r.y,
        Width: r.w,
        Height: r.h,
    })?;
    let result = decoder
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Rgba8,
            BitmapAlphaMode::Straight,
            &transform,
            ExifOrientationMode::IgnoreExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )?
        .join()?
        .DetachPixelData()?;
    Ok(result.to_vec())
}
pub(super) fn worker() -> Result<()> {
    let mut reader = io::stdin().lock();
    let mut header = [0u32; 7];
    for value in &mut header {
        let mut b = [0; 4];
        reader.read_exact(&mut b)?;
        *value = u32::from_le_bytes(b);
    }
    let [n, width, height, x, y, w, h] = header;
    let r = Region { x, y, w, h };
    large::divisor(width, height)?;
    r.validate([width, height])?;
    if n == 0 || u64::from(n) > MAX_INPUT_BYTES {
        return Err(invalid("JPEG 数据超过上限"));
    }
    let mut bytes = vec![0; n as usize];
    reader.read_exact(&mut bytes)?;
    if !bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Err(invalid("无效的 JPEG 头"));
    }
    let pixels = decode(&bytes, [width, height], r).map_err(|_| invalid("JPEG 区域解码不可用"))?;
    if pixels.len() as u64 != memory::rgba_bytes(w, h) {
        return Err(invalid("JPEG 区域解码结果不匹配"));
    }
    io::stdout().lock().write_all(&pixels)?;
    Ok(())
}
struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
pub(super) fn run(
    bytes: &[u8],
    [width, height]: [u32; 2],
    r: Region,
    cancel: &Cancellation,
) -> Result<RgbaImage> {
    let exe = std::env::current_exe()?;
    if exe.file_stem().is_none_or(|n| n != "gloamere-image-ui") {
        return Err(invalid("请在看图应用内打开 JPEG 原图区域"));
    }
    let mut guard = ChildGuard(
        Command::new(exe)
            .arg("--jpeg-region")
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let _job = crate::modern_formats::windows_job::Job::with_limit(&guard.0, 768 * 1024 * 1024)?;
    let mut input = guard
        .0
        .stdin
        .take()
        .ok_or_else(|| invalid("没有 JPEG 输入通道"))?;
    let output = guard
        .0
        .stdout
        .take()
        .ok_or_else(|| invalid("没有 JPEG 输出通道"))?;
    let count = memory::rgba_bytes(r.w, r.h);
    let then = Instant::now();
    let pixels = thread::scope(|scope| -> Result<Vec<u8>> {
        let pipe = scope.spawn(move || -> io::Result<Vec<u8>> {
            for i in [bytes.len() as u32, width, height, r.x, r.y, r.w, r.h] {
                input.write_all(&i.to_le_bytes())?;
            }
            input.write_all(bytes)?;
            drop(input);
            let mut pixels = Vec::with_capacity(count as usize + 1);
            output.take(count + 1).read_to_end(&mut pixels)?;
            Ok(pixels)
        });
        while !pipe.is_finished() {
            if cancel.check().is_err() || then.elapsed() > Duration::from_secs(18) {
                let _ = guard.0.kill();
                cancel.check()?;
                return Err(invalid("加载原图细节超时，保留预览"));
            }
            thread::sleep(Duration::from_millis(8));
        }
        Ok(pipe.join().map_err(|_| invalid("原图读取中断"))??)
    })?;
    cancel.check()?;
    if pixels.len() as u64 != count || !guard.0.wait()?.success() {
        return Err(invalid("无法获取 JPEG 原图区域，仍可使用预览"));
    }
    RgbaImage::from_raw(r.w, r.h, pixels).ok_or_else(|| invalid("区域像素长度异常"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn winrt_returns_exact_rectangle_size_and_rgba_channel_order() {
        let mut input = Vec::new();
        let mut img = image::RgbImage::new(87, 63);
        for (x, y, p) in img.enumerate_pixels_mut() {
            *p = if x >= 40 && y >= 28 {
                image::Rgb([222, 24, 16])
            } else {
                image::Rgb([10, 13, 228])
            };
        }
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut input, 95)
            .encode_image(&img)
            .unwrap();
        let data = thread::spawn(move || {
            decode(
                &input,
                [87, 63],
                Region {
                    x: 44,
                    y: 31,
                    w: 29,
                    h: 25,
                },
            )
        })
        .join()
        .unwrap()
        .unwrap();
        assert_eq!(data.len(), 29 * 25 * 4);
        assert!(
            data.as_chunks::<4>()
                .0
                .iter()
                .all(|p| p[0] > 188 && p[2] < 45 && p[3] == 255)
        );
    }
}
