//! Static AVIF/HEIF decoding in pinned, offline child processes.
//! Decoder memory estimates and OS limits are deliberately separate guarantees.
use crate::{Cancellation, Result, ToolError, memory, pipeline};
use image::{ImageDecoder, ImageReader, RgbaImage, metadata::Orientation};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

const MAX_BOXES: usize = 16_384;
const MAX_METADATA: usize = 8 * 1024 * 1024;
const MAX_OUTPUT: u64 = pipeline::MAX_PIXELS * 4 + pipeline::MAX_ICC_BYTES as u64 + 64 * 1024;
const CHILD_ESTIMATE: u64 = 384 * 1024 * 1024;
const CHILD_TIMEOUT: Duration = Duration::from_secs(20);
const CODEC_SUBDIRECTORY: &str = "third-party-notices/codecs/runtime";
const CODEC_FILES: [&str; 5] = [
    "avifdec.exe",
    "libde265.dll",
    "heif-decoder.exe",
    "heif.dll",
    "vcruntime140.dll",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModernFormat {
    Avif,
    Heif,
}
impl ModernFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::Avif => "AVIF",
            Self::Heif => "HEIC / HEIF",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModernInfo {
    pub format: ModernFormat,
    pub width: u32,
    pub height: u32,
    pub bit_depth: u8,
    pub has_icc: bool,
}
pub struct Decoded {
    pub info: ModernInfo,
    pub image: RgbaImage,
    pub icc: Option<Vec<u8>>,
    pub orientation: Orientation,
    pub warnings: Vec<String>,
    pub reservation: memory::Reservation,
}
fn invalid(message: &str) -> ToolError {
    ToolError::Invalid(format!("AVIF/HEIF：{message}"))
}
fn be32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes.try_into().unwrap())
}
struct BoxData<'a> {
    kind: &'a [u8],
    data: &'a [u8],
}
fn boxes<'a>(mut bytes: &'a [u8], cancel: &Cancellation) -> Result<Vec<BoxData<'a>>> {
    let mut result = Vec::new();
    while !bytes.is_empty() {
        cancel.check()?;
        if bytes.len() < 8 || result.len() >= MAX_BOXES {
            return Err(invalid("容器字段已截断或数量超限"));
        }
        let size = be32(&bytes[..4]);
        let (header, length) = match size {
            0 => (8, bytes.len()),
            1 => {
                let large = bytes.get(8..16).ok_or_else(|| invalid("扩展字段已截断"))?;
                (
                    16,
                    usize::try_from(u64::from_be_bytes(large.try_into().unwrap()))
                        .map_err(|_| invalid("字段长度溢出"))?,
                )
            }
            _ => (8, size as usize),
        };
        if length < header || length > bytes.len() {
            return Err(invalid("容器字段范围无效"));
        }
        result.push(BoxData {
            kind: &bytes[4..8],
            data: &bytes[header..length],
        });
        bytes = &bytes[length..];
    }
    Ok(result)
}

/// Content detection reads the bounded ftyp box, never the file extension.
pub fn matches_signature(bytes: &[u8]) -> bool {
    let Some(header) = bytes.get(..16) else {
        return false;
    };
    if &header[4..8] != b"ftyp" {
        return false;
    }
    let length = be32(&header[..4]) as usize;
    if length < 16 || length > bytes.len() || length > 4096 {
        return false;
    }
    let brands = std::iter::once(&bytes[8..12]).chain(
        bytes[16..length]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|value| value.as_slice()),
    );
    brands.into_iter().any(|brand| {
        matches!(
            brand,
            b"avif" | b"avis" | b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1"
        )
    })
}

/// Scan metadata before any codec starts. Only static primary images are supported.
pub fn inspect(bytes: &[u8], cancel: &Cancellation) -> Result<Option<ModernInfo>> {
    cancel.check()?;
    if bytes.len() as u64 > pipeline::MAX_INPUT_BYTES {
        return Err(invalid("输入超过 64 MiB"));
    }
    if !matches_signature(bytes) {
        return Ok(None);
    }
    let top = boxes(bytes, cancel)?;
    let ftyp = top
        .first()
        .filter(|item| item.kind == b"ftyp")
        .ok_or_else(|| invalid("缺少文件类型"))?;
    if ftyp.data.len() < 8 || ftyp.data.len() > 4096 || !ftyp.data.len().is_multiple_of(4) {
        return Err(invalid("文件类型字段无效"));
    }
    let brands: Vec<&[u8]> = std::iter::once(&ftyp.data[..4])
        .chain(
            ftyp.data[8..]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|value| value.as_slice()),
        )
        .collect();
    if brands
        .iter()
        .any(|brand| matches!(*brand, b"avis" | b"msf1" | b"hevc" | b"hevx"))
        || top.iter().any(|item| item.kind == b"moov")
    {
        return Err(invalid(
            "本批仅支持静态主图；AVIF/HEIF 动画或图像序列暂不支持",
        ));
    }
    let format = if brands.contains(&b"avif".as_slice()) {
        ModernFormat::Avif
    } else {
        ModernFormat::Heif
    };
    let mut info = ModernInfo {
        format,
        width: 0,
        height: 0,
        bit_depth: 8,
        has_icc: false,
    };
    let mut count = top.len();
    let mut metadata = 0usize;
    for item in top.iter().filter(|item| item.kind == b"meta") {
        metadata = metadata
            .checked_add(item.data.len())
            .ok_or_else(|| invalid("元数据长度溢出"))?;
        if metadata > MAX_METADATA || item.data.len() < 4 {
            return Err(invalid("元数据超过 8 MiB 或已截断"));
        }
        inspect_properties(&item.data[4..], 0, &mut count, &mut info, cancel)?;
    }
    if info.width == 0 || info.height == 0 {
        return Err(invalid("缺少有界图片尺寸属性"));
    }
    Ok(Some(info))
}
fn inspect_properties(
    bytes: &[u8],
    depth: usize,
    count: &mut usize,
    info: &mut ModernInfo,
    cancel: &Cancellation,
) -> Result<()> {
    if depth > 4 {
        return Err(invalid("属性嵌套过深"));
    }
    let nested = boxes(bytes, cancel)?;
    *count = count
        .checked_add(nested.len())
        .ok_or_else(|| invalid("属性数量溢出"))?;
    if *count > MAX_BOXES {
        return Err(invalid("属性数量超限"));
    }
    for item in nested {
        cancel.check()?;
        match item.kind {
            b"iprp" | b"ipco" => inspect_properties(item.data, depth + 1, count, info, cancel)?,
            b"ispe" => {
                if item.data.len() != 12 {
                    return Err(invalid("尺寸属性无效"));
                }
                let (width, height) = (be32(&item.data[4..8]), be32(&item.data[8..12]));
                pipeline::validate_dimensions(width, height)?;
                if u64::from(width) * u64::from(height)
                    > u64::from(info.width) * u64::from(info.height)
                {
                    info.width = width;
                    info.height = height;
                }
            }
            b"pixi" => {
                if item.data.len() < 5
                    || item.data[4] == 0
                    || item.data.len() != 5 + item.data[4] as usize
                {
                    return Err(invalid("通道位深属性无效"));
                }
                for &bits in &item.data[5..] {
                    if !matches!(bits, 8 | 10 | 12 | 16) {
                        return Err(invalid("暂不支持此通道位深"));
                    }
                    info.bit_depth = info.bit_depth.max(bits);
                }
            }
            b"colr" if item.data.starts_with(b"nclx") => {
                if item.data.len() != 11 {
                    return Err(invalid("NCLX 色彩字段无效"));
                }
                let transfer = u16::from_be_bytes(item.data[6..8].try_into().unwrap());
                if matches!(transfer, 16 | 18) {
                    return Err(invalid("HDR PQ/HLG 需要色调映射，当前版本暂不支持"));
                }
            }
            b"colr" if item.data.starts_with(b"prof") || item.data.starts_with(b"rICC") => {
                info.has_icc = true;
                if item.data.len() - 4 > pipeline::MAX_ICC_BYTES {
                    return Err(invalid("ICC 超过 4 MiB"));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct CodecLock {
    schema: u8,
    files: BTreeMap<String, String>,
}
struct VerifiedCodecs {
    directory: PathBuf,
    _pins: Vec<File>,
}
static VERIFIED: OnceLock<Mutex<Option<Arc<VerifiedCodecs>>>> = OnceLock::new();
/// Settings only checks presence. Every decode still verifies and pins all files.
pub fn component_files_present(root: &Path) -> bool {
    let directory = root.join(CODEC_SUBDIRECTORY);
    CODEC_FILES
        .iter()
        .all(|file| directory.join(file).is_file())
}

fn verify_directory(directory: &Path, cancel: &Cancellation) -> Result<VerifiedCodecs> {
    let lock: CodecLock = serde_json::from_str(include_str!("modern_formats/codecs-lock.json"))
        .map_err(|_| invalid("解码组件锁定配置无效"))?;
    if lock.schema != 1 || lock.files.len() != CODEC_FILES.len() {
        return Err(invalid("解码组件锁定配置版本无效"));
    }
    let mut pins = Vec::new();
    for name in CODEC_FILES {
        cancel.check()?;
        let expected = lock
            .files
            .get(name)
            .filter(|hash| hash.len() == 64)
            .ok_or_else(|| invalid("解码组件尚未完成构建锁定"))?;
        let path = directory.join(name);
        if !std::fs::symlink_metadata(&path)?.file_type().is_file() {
            return Err(invalid("解码组件必须为普通文件"));
        }
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
            options.share_mode(FILE_SHARE_READ);
        }
        let mut file = options.open(path)?;
        if file.metadata()?.len() > 64 * 1024 * 1024 {
            return Err(invalid("解码组件大小异常"));
        }
        let mut digest = Sha256::new();
        let mut buffer = [0; 64 * 1024];
        loop {
            cancel.check()?;
            let length = file.read(&mut buffer)?;
            if length == 0 {
                break;
            }
            digest.update(&buffer[..length]);
        }
        if format!("{:x}", digest.finalize()) != *expected {
            return Err(invalid("解码组件校验失败，请使用完整应用安装包"));
        }
        pins.push(file);
    }
    Ok(VerifiedCodecs {
        directory: directory.to_owned(),
        _pins: pins,
    })
}
fn codecs(cancel: &Cancellation) -> Result<Arc<VerifiedCodecs>> {
    let mut cached = VERIFIED
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if let Some(verified) = cached.as_ref() {
        return Ok(verified.clone());
    }
    let executable = std::env::current_exe()?;
    let parent = executable
        .parent()
        .ok_or_else(|| invalid("无法定位解码组件"))?;
    let candidates = [Some(parent), parent.parent()];
    for anchor in candidates.into_iter().flatten() {
        let directory = anchor.join(CODEC_SUBDIRECTORY);
        if directory.is_dir() {
            let verified = Arc::new(verify_directory(&directory, cancel)?);
            *cached = Some(verified.clone());
            return Ok(verified);
        }
    }
    Err(invalid(
        "缺少随应用提供的 AVIF/HEIC 解码组件，请使用完整安装包",
    ))
}

struct RunningChild {
    child: Child,
    reaped: bool,
}
impl Drop for RunningChild {
    fn drop(&mut self) {
        if !self.reaped {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
#[cfg(windows)]
pub(crate) mod windows_job {
    use std::{os::windows::io::AsRawHandle, process::Child};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::JobObjects::*,
    };
    pub struct Job(HANDLE);
    impl Job {
        pub fn assign(child: &Child) -> std::io::Result<Self> {
            Self::with_limit(child, 512 * 1024 * 1024)
        }
        pub fn with_limit(child: &Child, bytes: usize) -> std::io::Result<Self> {
            unsafe {
                let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if handle.is_null() {
                    return Err(std::io::Error::last_os_error());
                }
                let job = Self(handle);
                let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
                    | JOB_OBJECT_LIMIT_PROCESS_MEMORY
                    | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
                limits.BasicLimitInformation.ActiveProcessLimit = 1;
                limits.ProcessMemoryLimit = bytes;
                if SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    &limits as *const _ as *const _,
                    std::mem::size_of_val(&limits) as u32,
                ) == 0
                    || AssignProcessToJobObject(handle, child.as_raw_handle() as HANDLE) == 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(job)
            }
        }
    }
    impl Drop for Job {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}
fn run_decoder(
    codecs: &VerifiedCodecs,
    info: &ModernInfo,
    input: &Path,
    output: &Path,
    error_file: &Path,
    cancel: &Cancellation,
) -> Result<()> {
    cancel.check()?;
    let tool = match info.format {
        ModernFormat::Avif => "avifdec.exe",
        ModernFormat::Heif => "heif-decoder.exe",
    };
    let mut command = Command::new(codecs.directory.join(tool));
    if info.format == ModernFormat::Avif {
        command.args([
            "--jobs",
            "1",
            "--depth",
            "8",
            "--png-compress",
            "0",
            "--size-limit",
            "16000000",
            "--dimension-limit",
            "32768",
            "--",
        ]);
    }
    command
        .arg(input)
        .arg(output)
        .current_dir(&codecs.directory)
        .env_remove("LIBHEIF_SECURITY_LIMITS")
        .env_remove("LIBHEIF_PLUGIN_PATH")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(File::create(error_file)?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = RunningChild {
        child: command.spawn()?,
        reaped: false,
    };
    #[cfg(windows)]
    let _job = windows_job::Job::assign(&child.child)?;
    let start = Instant::now();
    loop {
        cancel.check()?;
        if start.elapsed() > CHILD_TIMEOUT {
            return Err(invalid("解码超时，已终止本次解码"));
        }
        for (path, maximum) in [(output, MAX_OUTPUT), (error_file, 64 * 1024)] {
            if std::fs::metadata(path).is_ok_and(|metadata| metadata.len() > maximum) {
                return Err(invalid("解码输出超过安全限制"));
            }
        }
        if let Some(status) = child.child.try_wait()? {
            child.reaped = true;
            cancel.check()?;
            if !status.success() {
                let mut message = String::new();
                File::open(error_file)?
                    .take(64 * 1024)
                    .read_to_string(&mut message)
                    .ok();
                let detail = message.lines().take(3).collect::<Vec<_>>().join(" ");
                return Err(ToolError::Invalid(format!(
                    "{} 解码失败：{}",
                    info.format.label(),
                    if detail.is_empty() {
                        "解码器拒绝文件或触发资源限制"
                    } else {
                        &detail
                    }
                )));
            }
            let mut diagnostic = String::new();
            File::open(error_file)?
                .take(64 * 1024)
                .read_to_string(&mut diagnostic)
                .ok();
            if diagnostic.contains("ignoring invalid transforms") {
                return Err(invalid("容器旋转、镜像或裁剪变换无效"));
            }
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn read_output(path: &Path, cancel: &Cancellation) -> Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    if size > MAX_OUTPUT {
        return Err(invalid("输出超过安全限制"));
    }
    let mut data = Vec::with_capacity(size as usize);
    let mut buffer = [0; 64 * 1024];
    loop {
        cancel.check()?;
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        if data.len() as u64 + count as u64 > MAX_OUTPUT {
            return Err(invalid("读取输出时超过限制"));
        }
        data.extend_from_slice(&buffer[..count]);
    }
    Ok(data)
}

/// The returned reservation owns decode/CMS handoff memory. The caller must transfer
/// pixels from it, rather than allocating a second unrelated decode reservation.
pub fn decode(bytes: &[u8], cancel: &Cancellation) -> Result<Decoded> {
    let mut info = inspect(bytes, cancel)?.ok_or_else(|| invalid("不是受支持的 AVIF/HEIF 文件"))?;
    let codecs = codecs(cancel)?;
    let mut reservation = memory::reserve(CHILD_ESTIMATE)?;
    let temporary = tempfile::Builder::new()
        .prefix("gloamere-codec-")
        .tempdir()?;
    let input = temporary.path().join("input.bin");
    let output = temporary.path().join(if info.format == ModernFormat::Avif {
        "output.png"
    } else {
        "output.rgba"
    });
    let mut snapshot = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&input)?;
    for chunk in bytes.chunks(64 * 1024) {
        cancel.check()?;
        snapshot.write_all(chunk)?;
    }
    drop(snapshot);
    run_decoder(
        &codecs,
        &info,
        &input,
        &output,
        &temporary.path().join("error.txt"),
        cancel,
    )?;
    reservation.resize(
        memory::rgba_bytes(info.width, info.height) * 3
            + memory::OVERHEAD
            + pipeline::MAX_ICC_BYTES as u64,
    )?;
    let data = read_output(&output, cancel)?;
    let (image, icc, orientation, decoded_depth) = if info.format == ModernFormat::Avif {
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(pipeline::MAX_DIMENSION);
        limits.max_image_height = Some(pipeline::MAX_DIMENSION);
        limits.max_alloc = Some(pipeline::MAX_DECODE_BYTES);
        let mut reader = ImageReader::with_format(
            pipeline::CancellableReader::new(&data, cancel),
            image::ImageFormat::Png,
        );
        reader.limits(limits);
        let mut decoder = reader.into_decoder()?;
        pipeline::validate_dimensions(decoder.dimensions().0, decoder.dimensions().1)?;
        let orientation = decoder.orientation()?;
        let mut icc = decoder.icc_profile()?;
        if icc
            .as_ref()
            .is_some_and(|bytes| bytes.len() > pipeline::MAX_ICC_BYTES)
        {
            return Err(invalid("输出 ICC 超过限制"));
        }
        if icc.is_none() && !info.has_icc {
            icc = avif_cicp_profile(&data)?;
        }
        (
            image::DynamicImage::from_decoder(decoder)?.into_rgba8(),
            icc,
            orientation,
            info.bit_depth,
        )
    } else {
        decode_heif_output(&data, cancel)?
    };
    info.width = image.width();
    info.height = image.height();
    info.bit_depth = info.bit_depth.max(decoded_depth);
    let output_reservation = memory::rgba_bytes(info.width, info.height) * 3
        + memory::OVERHEAD
        + pipeline::MAX_ICC_BYTES as u64;
    reservation.resize(output_reservation)?;
    cancel.check()?;
    let mut warnings = Vec::new();
    if info.has_icc && icc.is_none() {
        warnings.push("ICC 无法从 AVIF/HEIF 解码结果完整保留；颜色未核验".into());
    }
    if info.bit_depth > 8 {
        warnings.push("显示与导出副本为 8 位；原始高位深文件保持不变".into());
    }
    if info.format == ModernFormat::Heif && icc.is_none() {
        warnings.push("HEIF SDR 色彩标记由解码器转换为 sRGB；仅查看主图".into());
    }
    Ok(Decoded {
        info,
        image,
        icc,
        orientation,
        warnings,
        reservation,
    })
}
fn decode_heif_output(
    data: &[u8],
    cancel: &Cancellation,
) -> Result<(RgbaImage, Option<Vec<u8>>, Orientation, u8)> {
    cancel.check()?;
    if data.len() < 28 || &data[..8] != b"GLOHEIF1" {
        return Err(invalid("HEIF 解码输出头无效"));
    }
    let number = |offset: usize| u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap());
    let (width, height, depth, icc_size, flags) = (
        number(8),
        number(12),
        number(16),
        number(20) as usize,
        number(24),
    );
    pipeline::validate_dimensions(width, height)?;
    if !(1..=16).contains(&depth) || flags > 1 || icc_size > pipeline::MAX_ICC_BYTES {
        return Err(invalid("HEIF 解码元数据无效"));
    }
    let pixel_count = memory::rgba_bytes(width, height) as usize;
    let pixels_start = 28usize
        .checked_add(icc_size)
        .ok_or_else(|| invalid("输出范围溢出"))?;
    if pixels_start.checked_add(pixel_count) != Some(data.len()) || (flags == 1) != (icc_size == 0)
    {
        return Err(invalid("HEIF 解码输出长度或颜色标记不一致"));
    }
    let icc = (icc_size != 0).then(|| data[28..pixels_start].to_vec());
    let mut pixels = Vec::with_capacity(pixel_count);
    for chunk in data[pixels_start..].chunks(64 * 1024) {
        cancel.check()?;
        pixels.extend_from_slice(chunk);
    }
    let image =
        RgbaImage::from_raw(width, height, pixels).ok_or_else(|| invalid("HEIF 像素长度无效"))?;
    Ok((image, icc, Orientation::NoTransforms, depth as u8))
}

fn avif_cicp_profile(png: &[u8]) -> Result<Option<Vec<u8>>> {
    use moxcms::{
        CicpColorPrimaries, CicpProfile, ColorProfile, MatrixCoefficients, TransferCharacteristics,
    };
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(invalid("AVIF 解码输出不是 PNG"));
    }
    let mut cursor = 8usize;
    while cursor < png.len() {
        let header = png
            .get(cursor..cursor + 8)
            .ok_or_else(|| invalid("PNG 字段已截断"))?;
        let length = be32(&header[..4]) as usize;
        let end = cursor
            .checked_add(12)
            .and_then(|value| value.checked_add(length))
            .filter(|value| *value <= png.len())
            .ok_or_else(|| invalid("PNG 字段范围无效"))?;
        if &header[4..8] == b"cICP" {
            if length != 4 {
                return Err(invalid("PNG CICP 长度无效"));
            }
            let values = &png[cursor + 8..end - 4];
            let mut crc = crc32fast::Hasher::new();
            crc.update(b"cICP");
            crc.update(values);
            if crc.finalize() != be32(&png[end - 4..end]) || values[2..] != [0, 1] {
                return Err(invalid("PNG CICP 校验或 RGB 范围无效"));
            }
            if matches!(values[1], 16 | 18) {
                return Err(invalid("HDR PQ/HLG 需要色调映射，当前版本暂不支持"));
            }
            if values[0] == 2 && values[1] == 2 {
                return Ok(None);
            }
            let primaries = if values[0] == 2 { 1 } else { values[0] };
            let transfer = if values[1] == 2 { 13 } else { values[1] };
            if !matches!(primaries, 1 | 4 | 5 | 6 | 7 | 9 | 11 | 12 | 22)
                || !matches!(transfer, 1 | 4 | 5 | 6 | 7 | 8 | 13 | 14 | 15)
            {
                return Err(invalid("暂不支持此 AVIF SDR 色彩标记"));
            }
            let profile = ColorProfile::new_from_cicp(CicpProfile {
                color_primaries: CicpColorPrimaries::try_from(primaries)
                    .map_err(|_| invalid("CICP 色域无效"))?,
                transfer_characteristics: TransferCharacteristics::try_from(transfer)
                    .map_err(|_| invalid("CICP 传递曲线无效"))?,
                matrix_coefficients: MatrixCoefficients::Identity,
                full_range: true,
            });
            return profile
                .encode()
                .map(Some)
                .map_err(|_| invalid("CICP 色彩配置不可用"));
        }
        cursor = end;
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn packet(width: u32, height: u32, depth: u32, icc: &[u8], pixels: &[u8]) -> Vec<u8> {
        let mut data = b"GLOHEIF1".to_vec();
        for value in [
            width,
            height,
            depth,
            icc.len() as u32,
            u32::from(icc.is_empty()),
        ] {
            data.extend(value.to_le_bytes());
        }
        data.extend_from_slice(icc);
        data.extend_from_slice(pixels);
        data
    }
    #[test]
    fn heif_output_protocol_preserves_alpha_icc_and_normalized_orientation() {
        let profile = moxcms::ColorProfile::new_display_p3().encode().unwrap();
        let bytes = packet(2, 1, 10, &profile, &[20, 40, 60, 128, 100, 120, 140, 0]);
        let (image, icc, orientation, depth) =
            decode_heif_output(&bytes, &Cancellation::default()).unwrap();
        assert_eq!(image.as_raw(), &[20, 40, 60, 128, 100, 120, 140, 0]);
        assert_eq!(icc.unwrap(), profile);
        assert_eq!(orientation, Orientation::NoTransforms);
        assert_eq!(depth, 10);
    }
    #[test]
    fn heif_output_protocol_rejects_truncation_extra_data_ranges_and_color_mismatch() {
        let valid = packet(1, 1, 8, &[], &[1, 2, 3, 255]);
        for length in 0..valid.len() {
            assert!(decode_heif_output(&valid[..length], &Cancellation::default()).is_err());
        }
        let mut extra = valid.clone();
        extra.push(0);
        assert!(decode_heif_output(&extra, &Cancellation::default()).is_err());
        let mut mismatch = valid.clone();
        mismatch[24..28].copy_from_slice(&0u32.to_le_bytes());
        assert!(decode_heif_output(&mismatch, &Cancellation::default()).is_err());
        for (offset, value) in [
            (8, 32769),
            (12, 0),
            (16, 32),
            (20, pipeline::MAX_ICC_BYTES as u32 + 1),
        ] {
            let mut malformed = valid.clone();
            malformed[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            assert!(decode_heif_output(&malformed, &Cancellation::default()).is_err());
        }
        let cancelled = Cancellation::default();
        cancelled.cancel();
        assert!(matches!(
            decode_heif_output(&valid, &cancelled),
            Err(ToolError::Cancelled)
        ));
    }
    #[test]
    fn modified_codec_is_rejected_before_it_can_execute() {
        let directory = tempfile::tempdir().unwrap();
        for name in CODEC_FILES {
            std::fs::write(directory.path().join(name), b"not the pinned decoder").unwrap();
        }
        let error = verify_directory(directory.path(), &Cancellation::default())
            .err()
            .unwrap();
        assert!(error.to_string().contains("校验失败"));
        let cancelled = Cancellation::default();
        cancelled.cancel();
        assert!(matches!(
            verify_directory(directory.path(), &cancelled),
            Err(ToolError::Cancelled)
        ));
    }
    fn cicp_png(values: [u8; 4]) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        bytes.extend(4u32.to_be_bytes());
        bytes.extend_from_slice(b"cICP");
        bytes.extend(values);
        let mut crc = crc32fast::Hasher::new();
        crc.update(b"cICP");
        crc.update(&values);
        bytes.extend(crc.finalize().to_be_bytes());
        bytes
    }
    #[test]
    fn avif_nclx_p3_and_bt709_profiles_reach_the_shared_cms_without_relabelling() {
        for values in [[12, 13, 0, 1], [1, 1, 0, 1], [9, 14, 0, 1]] {
            let bytes = avif_cicp_profile(&cicp_png(values)).unwrap().unwrap();
            let profile = pipeline::parse_icc(&bytes).unwrap();
            let mut pixels = RgbaImage::from_pixel(1, 1, image::Rgba([120, 70, 90, 128]));
            pipeline::transform_icc(&mut pixels, &profile, None, &Cancellation::default()).unwrap();
            assert_ne!(&pixels.get_pixel(0, 0).0[..3], &[120, 70, 90]);
            assert_eq!(pixels.get_pixel(0, 0).0[3], 128);
        }
        assert!(
            avif_cicp_profile(&cicp_png([2, 2, 0, 1]))
                .unwrap()
                .is_none()
        );
        for values in [
            [12, 16, 0, 1],
            [1, 18, 0, 1],
            [1, 13, 1, 1],
            [1, 13, 0, 0],
            [0, 13, 0, 1],
        ] {
            assert!(avif_cicp_profile(&cicp_png(values)).is_err());
        }
        let mut corrupted = cicp_png([12, 13, 0, 1]);
        corrupted[16] ^= 1;
        assert!(avif_cicp_profile(&corrupted).is_err());
    }
}
