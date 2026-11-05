//! RAW quick views decode only directory-referenced JPEG previews, never sensor samples.
//! TIFF tag semantics follow TIFF/DNG and ExifTool's EXIF tag mapping:
//! https://exiftool.org/TagNames/EXIF.html (0x0111/0x0117, 0x014a, 0x0201/0x0202).
//! Supported files are TIFF-based DNG, Nikon NEF, Sony ARW and Canon CR2. MakerNote-only
//! previews, CR3/RAF and full RAW development are deliberately outside this parser.
use crate::{Cancellation, Result, ToolError, pipeline};
use std::{collections::BTreeMap, ops::Range};

pub const SUPPORTED_EXTENSIONS: [&str; 4] = ["dng", "nef", "arw", "cr2"];
const MAX_IFDS: usize = 128;
const MAX_TAGS_PER_IFD: usize = 1024;
const MAX_TAGS: usize = 16_384;
const MAX_METADATA_FIELD: u64 = 8 * 1024 * 1024;
const MAX_PREVIEWS: usize = 64;
const MAX_JPEG_MARKERS: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RawFormat {
    Dng,
    Nef,
    Arw,
    Cr2,
}
impl RawFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::Dng => "DNG",
            Self::Nef => "NEF",
            Self::Arw => "ARW",
            Self::Cr2 => "CR2",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawEmbeddedPreview {
    pub range: Range<usize>,
    /// Encoded JPEG dimensions, before applying the container orientation.
    pub dimensions: (u32, u32),
    /// The preview IFD orientation, falling back to the RAW root orientation.
    pub orientation: u8,
    /// ICCProfile from this preview IFD, not the sensor's DNG camera profile.
    pub icc_range: Option<Range<usize>>,
    /// DNG PreviewColorSpace: 0 unknown, 1 gray gamma 2.2, 2 sRGB,
    /// 3 Adobe RGB, 4 ProPhoto RGB. JPEG's own valid ICC takes precedence.
    pub color_space: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawInspection {
    pub format: RawFormat,
    /// Sensor/storage dimensions, not an assertion about the camera's cropped output.
    pub raw_dimensions: Option<(u32, u32)>,
    pub orientation: u8,
    /// None means the identified RAW has no supported, admissible embedded JPEG.
    pub preview: Option<RawEmbeddedPreview>,
}

#[derive(Clone, Copy)]
enum Endian {
    Little,
    Big,
}
impl Endian {
    fn u16(self, bytes: &[u8]) -> u16 {
        let bytes = bytes.try_into().unwrap();
        match self {
            Self::Little => u16::from_le_bytes(bytes),
            Self::Big => u16::from_be_bytes(bytes),
        }
    }
    fn u32(self, bytes: &[u8]) -> u32 {
        let bytes = bytes.try_into().unwrap();
        match self {
            Self::Little => u32::from_le_bytes(bytes),
            Self::Big => u32::from_be_bytes(bytes),
        }
    }
    fn u64(self, bytes: &[u8]) -> u64 {
        let bytes = bytes.try_into().unwrap();
        match self {
            Self::Little => u64::from_le_bytes(bytes),
            Self::Big => u64::from_be_bytes(bytes),
        }
    }
}

fn invalid(detail: &str) -> ToolError {
    ToolError::Invalid(format!("RAW 内嵌预览目录无效：{detail}"))
}
fn range(bytes: &[u8], offset: u64, length: u64) -> Result<Range<usize>> {
    let start = usize::try_from(offset).map_err(|_| invalid("偏移超出地址范围"))?;
    let length = usize::try_from(length).map_err(|_| invalid("长度超出地址范围"))?;
    let end = start
        .checked_add(length)
        .filter(|end| *end <= bytes.len())
        .ok_or_else(|| invalid("字段或预览已截断"))?;
    Ok(start..end)
}
#[derive(Clone)]
struct Value {
    kind: u16,
    count: u32,
    range: Range<usize>,
}
impl Value {
    fn integers(&self, bytes: &[u8], endian: Endian, maximum: usize) -> Result<Vec<u64>> {
        if self.count == 0 || self.count as usize > maximum {
            return Err(invalid("字段元素数量超限"));
        }
        let data = &bytes[self.range.clone()];
        Ok(match self.kind {
            1 => data.iter().map(|&n| u64::from(n)).collect(),
            3 => data
                .as_chunks::<2>()
                .0
                .iter()
                .map(|n| u64::from(endian.u16(n)))
                .collect(),
            4 | 13 => data
                .as_chunks::<4>()
                .0
                .iter()
                .map(|n| u64::from(endian.u32(n)))
                .collect(),
            16 | 18 => data
                .as_chunks::<8>()
                .0
                .iter()
                .map(|n| endian.u64(n))
                .collect(),
            _ => return Err(invalid("整数字段类型无效")),
        })
    }
}
type Tags = BTreeMap<u16, Value>;
fn scalar(tags: &Tags, tag: u16, bytes: &[u8], endian: Endian) -> Result<Option<u64>> {
    tags.get(&tag)
        .map(|value| Ok(value.integers(bytes, endian, 1)?[0]))
        .transpose()
}
fn dimensions(tags: &Tags, bytes: &[u8], endian: Endian) -> Result<Option<(u32, u32)>> {
    let width = scalar(tags, 256, bytes, endian)?;
    let height = scalar(tags, 257, bytes, endian)?;
    Ok(width.zip(height).and_then(|(width, height)| {
        let size = (u32::try_from(width).ok()?, u32::try_from(height).ok()?);
        (size.0 > 0 && size.1 > 0).then_some(size)
    }))
}
fn directory(
    bytes: &[u8],
    offset: u32,
    endian: Endian,
    cancel: &Cancellation,
) -> Result<(Tags, u32)> {
    cancel.check()?;
    if offset < 8 {
        return Err(invalid("目录指向文件头"));
    }
    let count_range = range(bytes, u64::from(offset), 2)?;
    let count = usize::from(endian.u16(&bytes[count_range]));
    if count == 0 || count > MAX_TAGS_PER_IFD {
        return Err(invalid("每个目录最多 1024 个字段"));
    }
    let table = range(bytes, u64::from(offset) + 2, (count * 12 + 4) as u64)?;
    let mut tags = BTreeMap::new();
    for (index, row) in bytes[table.start..table.end - 4]
        .as_chunks::<12>()
        .0
        .iter()
        .enumerate()
    {
        cancel.check()?;
        let tag = endian.u16(&row[..2]);
        let kind = endian.u16(&row[2..4]);
        let count = endian.u32(&row[4..8]);
        let unit = match kind {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 | 11 | 13 => 4,
            5 | 10 | 12 | 16 | 17 | 18 => 8,
            _ => return Err(invalid("未知元数据字段类型")),
        };
        let length = u64::from(count) * unit;
        if length > MAX_METADATA_FIELD {
            return Err(invalid("单个元数据字段超过 8 MiB"));
        }
        let value_range = if length <= 4 {
            let start = table.start + index * 12 + 8;
            start..start + length as usize
        } else {
            range(bytes, u64::from(endian.u32(&row[8..12])), length)?
        };
        if tags
            .insert(
                tag,
                Value {
                    kind,
                    count,
                    range: value_range,
                },
            )
            .is_some()
        {
            return Err(invalid("目录含有重复字段"));
        }
    }
    let next = endian.u32(&bytes[table.end - 4..table.end]);
    Ok((tags, next))
}

fn jpeg_dimensions(bytes: &[u8], cancel: &Cancellation) -> Result<Option<(u32, u32)>> {
    if !bytes.starts_with(&[0xff, 0xd8]) {
        return Err(invalid("预览并非独立 JPEG"));
    }
    let mut position = 2usize;
    let mut dimensions = None;
    for _ in 0..MAX_JPEG_MARKERS {
        cancel.check()?;
        if bytes.get(position) != Some(&0xff) {
            return Err(invalid("JPEG 标记已损坏"));
        }
        while bytes.get(position) == Some(&0xff) {
            position += 1;
        }
        let marker = *bytes
            .get(position)
            .ok_or_else(|| invalid("JPEG 标记已截断"))?;
        position += 1;
        if marker == 0xda {
            return dimensions
                .ok_or_else(|| invalid("JPEG 缺少图像尺寸"))
                .map(Some);
        }
        if marker == 0xd9 {
            return Err(invalid("JPEG 缺少扫描数据"));
        }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        let length_bytes = bytes
            .get(position..position + 2)
            .ok_or_else(|| invalid("JPEG 字段已截断"))?;
        let length = usize::from(u16::from_be_bytes(length_bytes.try_into().unwrap()));
        if length < 2 {
            return Err(invalid("JPEG 字段长度无效"));
        }
        let end = position
            .checked_add(length)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(|| invalid("JPEG 字段已截断"))?;
        if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
            if !matches!(marker, 0xc0..=0xc2) {
                return Ok(None);
            }
            if length < 8 || bytes[position + 2] != 8 || !matches!(bytes[position + 7], 1 | 3) {
                return Ok(None);
            }
            let height = u32::from(u16::from_be_bytes(
                bytes[position + 3..position + 5].try_into().unwrap(),
            ));
            let width = u32::from(u16::from_be_bytes(
                bytes[position + 5..position + 7].try_into().unwrap(),
            ));
            pipeline::validate_dimensions(width, height)?;
            if dimensions.replace((width, height)).is_some() {
                return Err(invalid("JPEG 包含重复帧头"));
            }
        }
        position = end;
    }
    Err(invalid("JPEG 标记数量超过限制"))
}

fn camera(tags: &Tags, bytes: &[u8]) -> Option<RawFormat> {
    let value = tags.get(&271)?;
    if value.kind != 2 || value.count > 128 {
        return None;
    }
    let make = &bytes[value.range.clone()];
    if make.len() >= 5 && make[..5].eq_ignore_ascii_case(b"nikon") {
        Some(RawFormat::Nef)
    } else if make.len() >= 4 && make[..4].eq_ignore_ascii_case(b"sony") {
        Some(RawFormat::Arw)
    } else {
        None
    }
}

/// Identify a supported RAW by its container metadata, not its filename. The returned
/// range borrows the original immutable snapshot; callers use the regular JPEG pipeline.
/// A recognized file without a usable preview returns `Some` with `preview: None`.
pub fn inspect(bytes: &[u8], cancel: &Cancellation) -> Result<Option<RawInspection>> {
    cancel.check()?;
    if bytes.len() < 8 || !matches!(&bytes[..4], b"II\x2a\0" | b"MM\0\x2a") {
        return Ok(None);
    }
    let endian = if bytes.starts_with(b"II") {
        Endian::Little
    } else {
        Endian::Big
    };
    let first = endian.u32(&bytes[4..8]);
    // The initial optional probe must not impose RAW-specific limits on normal TIFFs.
    let initial = match directory(bytes, first, endian, cancel) {
        Ok(value) => value,
        Err(ToolError::Cancelled) => return Err(ToolError::Cancelled),
        Err(_) => return Ok(None),
    };
    let canon = bytes.get(8..12) == Some(b"CR\x02\0");
    let mut identified = if initial.0.contains_key(&50706) {
        Some(RawFormat::Dng)
    } else if canon {
        Some(RawFormat::Cr2)
    } else {
        None
    };
    let make = camera(&initial.0, bytes);
    if identified.is_none() && make.is_none() {
        return Ok(None);
    }
    if bytes.len() as u64 > pipeline::MAX_INPUT_BYTES {
        return Err(invalid("文件超过 64 MiB"));
    }
    let result = (|| {
        if identified == Some(RawFormat::Dng) {
            let version = &initial.0[&50706];
            if version.kind != 1 || version.count != 4 || bytes[version.range.start] == 0 {
                return Err(invalid("DNGVersion 字段无效"));
            }
        }
        let root_orientation = scalar(&initial.0, 274, bytes, endian)?.unwrap_or(1);
        if !(1..=8).contains(&root_orientation) {
            return Err(invalid("方向字段无效"));
        }
        let root_orientation = root_orientation as u8;
        let raw_ifd = if canon {
            Some(
                endian.u32(
                    bytes
                        .get(12..16)
                        .ok_or_else(|| invalid("CR2 文件头已截断"))?,
                ),
            )
        } else {
            None
        };
        enum Visit {
            Enter(u32),
            Exit(u32),
        }
        let mut jobs = Vec::new();
        if let Some(offset) = raw_ifd.filter(|offset| *offset != 0) {
            jobs.push(Visit::Enter(offset));
        }
        jobs.push(Visit::Enter(first));
        let mut states = BTreeMap::<u32, bool>::new();
        let mut total_tags = 0;
        let mut previews = Vec::new();
        let mut raw_dimensions = None;
        let mut rejected_dimensions = None;
        let mut candidate_count = 0usize;
        while let Some(job) = jobs.pop() {
            cancel.check()?;
            let offset = match job {
                Visit::Exit(offset) => {
                    states.insert(offset, true);
                    continue;
                }
                Visit::Enter(offset) => offset,
            };
            match states.get(&offset) {
                Some(true) => continue,
                Some(false) => return Err(invalid("目录链或子目录循环")),
                None => {}
            }
            if states.len() >= MAX_IFDS {
                return Err(invalid("目录总量超过 128"));
            }
            states.insert(offset, false);
            let (tags, next) = directory(bytes, offset, endian, cancel)?;
            total_tags += tags.len();
            if total_tags > MAX_TAGS {
                return Err(invalid("元数据字段总量超过限制"));
            }
            let photometric = scalar(&tags, 262, bytes, endian)?;
            let compression = scalar(&tags, 259, bytes, endian)?.unwrap_or(1);
            let sensor = matches!(photometric, Some(32803 | 34892))
                || matches!(
                    (make, compression),
                    (Some(RawFormat::Nef), 34713) | (Some(RawFormat::Arw), 32767 | 32770)
                )
                || raw_ifd == Some(offset);
            if sensor {
                if identified.is_none() {
                    identified = make;
                }
                if let Some(size) = dimensions(&tags, bytes, endian)?
                    && raw_dimensions.is_none_or(|old: (u32, u32)| {
                        u64::from(size.0) * u64::from(size.1) > u64::from(old.0) * u64::from(old.1)
                    })
                {
                    raw_dimensions = Some(size);
                }
            }
            let orientation =
                scalar(&tags, 274, bytes, endian)?.unwrap_or(u64::from(root_orientation));
            if !(1..=8).contains(&orientation) {
                return Err(invalid("方向字段无效"));
            }
            let color_space = scalar(&tags, 50970, bytes, endian)?
                .map(|value| u32::try_from(value).map_err(|_| invalid("预览色域编号无效")))
                .transpose()?;
            let icc_range = tags
                .get(&34675)
                .map(|value| {
                    if !matches!(value.kind, 1 | 7) || value.range.len() > pipeline::MAX_ICC_BYTES {
                        return Err(invalid("预览 ICC 类型无效或超过 4 MiB"));
                    }
                    Ok(value.range.clone())
                })
                .transpose()?;
            let jpeg = match (
                scalar(&tags, 513, bytes, endian)?,
                scalar(&tags, 514, bytes, endian)?,
            ) {
                (Some(start), Some(length)) if length > 0 => Some(range(bytes, start, length)?),
                (None, None) => None,
                _ => return Err(invalid("JPEG 预览偏移与长度不完整")),
            };
            // A complete JPEG strip is a preview only for rendered RGB/gray/YCbCr IFDs.
            // Lossless JPEG strips in a CFA sensor IFD are not rendered previews.
            let strip = if jpeg.is_none()
                && !sensor
                && matches!(compression, 6 | 7)
                && matches!(photometric, Some(0..=2 | 6))
            {
                match (tags.get(&273), tags.get(&279)) {
                    (Some(start), Some(length)) if start.count == 1 && length.count == 1 => {
                        let range = range(
                            bytes,
                            start.integers(bytes, endian, 1)?[0],
                            length.integers(bytes, endian, 1)?[0],
                        )?;
                        bytes[range.clone()]
                            .starts_with(&[0xff, 0xd8])
                            .then_some(range)
                    }
                    _ => None,
                }
            } else {
                None
            };
            if let Some(range) = jpeg.or(strip) {
                candidate_count += 1;
                if candidate_count > MAX_PREVIEWS {
                    return Err(invalid("内嵌预览数量超过 64"));
                }
                match jpeg_dimensions(&bytes[range.clone()], cancel) {
                    Ok(Some(dimensions)) => previews.push(RawEmbeddedPreview {
                        range,
                        dimensions,
                        orientation: orientation as u8,
                        icc_range,
                        color_space,
                    }),
                    Ok(None) => {}
                    Err(ToolError::Invalid(detail))
                        if detail.starts_with("图片尺寸超出安全限制") =>
                    {
                        rejected_dimensions = Some(detail)
                    }
                    Err(error) => return Err(error),
                }
            }
            jobs.push(Visit::Exit(offset));
            if next != 0 {
                jobs.push(Visit::Enter(next));
            }
            for pointer in [330, 34665] {
                if let Some(value) = tags.get(&pointer) {
                    for target in value.integers(bytes, endian, MAX_IFDS)? {
                        let target =
                            u32::try_from(target).map_err(|_| invalid("子目录偏移超限"))?;
                        if target != 0 {
                            jobs.push(Visit::Enter(target));
                        }
                    }
                }
            }
        }
        let Some(format) = identified else {
            return Ok(None);
        };
        let preview = previews.into_iter().max_by_key(|preview| {
            u64::from(preview.dimensions.0) * u64::from(preview.dimensions.1)
        });
        if preview.is_none()
            && let Some(detail) = rejected_dimensions
        {
            return Err(ToolError::Invalid(detail));
        }
        Ok(Some(RawInspection {
            format,
            raw_dimensions,
            orientation: root_orientation,
            preview,
        }))
    })();
    cancel.check()?;
    // Nikon/Sony metadata alone also occurs in ordinary TIFF exports. Do not let a
    // failed RAW probe take over their normal decoder before sensor data is identified.
    match result {
        Err(_) if identified.is_none() => Ok(None),
        result => result,
    }
}
