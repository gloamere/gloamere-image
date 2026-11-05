//! Bounded TIFF main-directory inspection and lazy, single-page decoding.
use crate::{Cancellation, Result, ToolError, pipeline};
use image::{ImageDecoder, ImageResult, codecs::tiff::TiffDecoder, metadata::Orientation};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, Read, Seek, SeekFrom},
    ops::Range,
};

pub const MAX_TIFF_PAGES: usize = 1024;
const MAX_DIRECTORY_TAGS: usize = 1024;
const MAX_TOTAL_TAGS: usize = 65_536;
const MAX_METADATA_BYTES: usize = 8 * 1024 * 1024;
const MAX_VALUE_BYTES: usize = 1024 * 1024;
const READ_CHECK_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Endian {
    Little,
    Big,
}

impl Endian {
    fn u16(self, value: &[u8]) -> u16 {
        let value = value.try_into().unwrap();
        match self {
            Self::Little => u16::from_le_bytes(value),
            Self::Big => u16::from_be_bytes(value),
        }
    }
    fn u32(self, value: &[u8]) -> u32 {
        let value = value.try_into().unwrap();
        match self {
            Self::Little => u32::from_le_bytes(value),
            Self::Big => u32::from_be_bytes(value),
        }
    }
    fn u64(self, value: &[u8]) -> u64 {
        let value = value.try_into().unwrap();
        match self {
            Self::Little => u64::from_le_bytes(value),
            Self::Big => u64::from_be_bytes(value),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TiffPage {
    pub index: usize,
    pub width: u32,
    pub height: u32,
    /// Bits per color sample; channels use the same unsigned integer depth.
    pub bit_depth: u16,
    pub samples: u16,
    pub orientation: u8,
    pub has_alpha: bool,
    ifd_offset: usize,
    icc_range: Option<Range<usize>>,
    associated_alpha: bool,
    unsupported: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TiffDirectory {
    pub entries: Vec<TiffPage>,
    pub selected_index: usize,
    pub big_tiff: bool,
    endian: Endian,
}

fn invalid(detail: &str) -> ToolError {
    ToolError::Invalid(format!("TIFF 目录无效：{detail}"))
}

/// Content detection also recognizes BigTIFF, which `image::guess_format` does not.
pub fn matches_signature(bytes: &[u8]) -> bool {
    bytes.starts_with(b"II\x2a\0")
        || bytes.starts_with(b"MM\0\x2a")
        || bytes.starts_with(b"II\x2b\0")
        || bytes.starts_with(b"MM\0\x2b")
}

fn checked_range(offset: u64, length: u64, bytes: &[u8]) -> Result<Range<usize>> {
    let start = usize::try_from(offset).map_err(|_| invalid("偏移超出地址范围"))?;
    let length = usize::try_from(length).map_err(|_| invalid("长度超出地址范围"))?;
    let end = start
        .checked_add(length)
        .ok_or_else(|| invalid("数据范围溢出"))?;
    if end > bytes.len() {
        return Err(invalid("目录或字段数据已截断"));
    }
    Ok(start..end)
}

#[derive(Clone)]
struct Value {
    kind: u16,
    count: u64,
    range: Range<usize>,
}

impl Value {
    fn unsigned(&self, bytes: &[u8], endian: Endian, maximum: usize) -> Result<Vec<u64>> {
        if self.count == 0 || self.count > maximum as u64 {
            return Err(invalid("字段元素数量无效"));
        }
        let data = &bytes[self.range.clone()];
        let values = match self.kind {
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
            _ => return Err(invalid("整数字段的数据类型无效")),
        };
        Ok(values)
    }
}

fn scalar(
    tags: &BTreeMap<u16, Value>,
    tag: u16,
    bytes: &[u8],
    endian: Endian,
    default: Option<u64>,
) -> Result<u64> {
    match tags.get(&tag) {
        Some(value) => Ok(value.unsigned(bytes, endian, 1)?[0]),
        None => default.ok_or_else(|| invalid("缺少必需字段")),
    }
}

impl TiffDirectory {
    /// Inspect metadata only. Pixel strips and tiles are decoded only for a selected page.
    pub fn parse(bytes: &[u8], cancel: &Cancellation) -> Result<Self> {
        cancel.check()?;
        if bytes.len() as u64 > pipeline::MAX_INPUT_BYTES {
            return Err(invalid("文件超过 64 MiB"));
        }
        if !matches_signature(bytes) || bytes.len() < 8 {
            return Err(invalid("文件头不完整"));
        }
        let endian = if &bytes[..2] == b"II" {
            Endian::Little
        } else {
            Endian::Big
        };
        let big_tiff = endian.u16(&bytes[2..4]) == 43;
        let (header_length, count_length, entry_length, inline_length, pointer_length) = if big_tiff
        {
            (16, 8, 20, 8, 8)
        } else {
            (8, 2, 12, 4, 4)
        };
        if bytes.len() < header_length {
            return Err(invalid("文件头不完整"));
        }
        if big_tiff && (endian.u16(&bytes[4..6]) != 8 || endian.u16(&bytes[6..8]) != 0) {
            return Err(invalid("BigTIFF 偏移格式不受支持"));
        }
        let mut next = if big_tiff {
            endian.u64(&bytes[8..16])
        } else {
            u64::from(endian.u32(&bytes[4..8]))
        };
        let mut visited = std::collections::BTreeSet::new();
        let mut entries = Vec::new();
        let mut total_tags = 0usize;
        while next != 0 {
            cancel.check()?;
            if entries.len() >= MAX_TIFF_PAGES {
                return Err(invalid("页数超过 1024 页"));
            }
            if next < header_length as u64 || !visited.insert(next) {
                return Err(invalid("页链循环或偏移无效"));
            }
            let count_range = checked_range(next, count_length as u64, bytes)?;
            let count = if big_tiff {
                endian.u64(&bytes[count_range])
            } else {
                u64::from(endian.u16(&bytes[count_range]))
            };
            if count == 0 || count > MAX_DIRECTORY_TAGS as u64 {
                return Err(invalid("每页目录字段数量必须在 1 到 1024 之间"));
            }
            total_tags += count as usize;
            if total_tags > MAX_TOTAL_TAGS {
                return Err(invalid("容器目录字段总量超过限制"));
            }
            let table_start = next
                .checked_add(count_length as u64)
                .ok_or_else(|| invalid("目录偏移溢出"))?;
            let table = checked_range(
                table_start,
                count * entry_length as u64 + pointer_length as u64,
                bytes,
            )?;
            let mut tags = BTreeMap::new();
            let mut metadata_bytes = 0usize;
            for (row_index, row) in bytes[table.clone()]
                .chunks_exact(entry_length)
                .take(count as usize)
                .enumerate()
            {
                cancel.check()?;
                let tag = endian.u16(&row[..2]);
                let kind = endian.u16(&row[2..4]);
                let unit = match kind {
                    1 | 2 | 6 | 7 => 1u64,
                    3 | 8 => 2,
                    4 | 9 | 11 | 13 => 4,
                    5 | 10 | 12 | 16 | 17 | 18 => 8,
                    _ => return Err(invalid("未知字段数据类型")),
                };
                let amount = if big_tiff {
                    endian.u64(&row[4..12])
                } else {
                    u64::from(endian.u32(&row[4..8]))
                };
                let length = amount
                    .checked_mul(unit)
                    .ok_or_else(|| invalid("字段长度溢出"))?;
                let maximum = if tag == 34675 {
                    pipeline::MAX_ICC_BYTES
                } else {
                    MAX_VALUE_BYTES
                };
                if length > maximum as u64 {
                    return Err(invalid(if tag == 34675 {
                        "ICC 超过 4 MiB"
                    } else {
                        "单个元数据字段超过 1 MiB"
                    }));
                }
                metadata_bytes = metadata_bytes
                    .checked_add(length as usize)
                    .ok_or_else(|| invalid("元数据长度溢出"))?;
                if metadata_bytes > MAX_METADATA_BYTES {
                    return Err(invalid("单页元数据超过 8 MiB"));
                }
                let field_start = if big_tiff { 12 } else { 8 };
                let range = if length <= inline_length as u64 {
                    let row_start = table.start + row_index * entry_length;
                    row_start + field_start..row_start + field_start + length as usize
                } else {
                    let offset = if big_tiff {
                        endian.u64(&row[field_start..])
                    } else {
                        u64::from(endian.u32(&row[field_start..]))
                    };
                    if offset < header_length as u64 {
                        return Err(invalid("字段偏移指向文件头"));
                    }
                    checked_range(offset, length, bytes)?
                };
                if tags
                    .insert(
                        tag,
                        Value {
                            kind,
                            count: amount,
                            range,
                        },
                    )
                    .is_some()
                {
                    return Err(invalid("同一页含有重复字段"));
                }
            }
            let width = u32::try_from(scalar(&tags, 256, bytes, endian, None)?)
                .map_err(|_| invalid("宽度无效"))?;
            let height = u32::try_from(scalar(&tags, 257, bytes, endian, None)?)
                .map_err(|_| invalid("高度无效"))?;
            let samples = scalar(&tags, 277, bytes, endian, Some(1))?;
            let photometric = scalar(&tags, 262, bytes, endian, None)?;
            let orientation = scalar(&tags, 274, bytes, endian, Some(1))?;
            if !(1..=8).contains(&orientation) {
                return Err(invalid("方向字段无效"));
            }
            let depths = tags
                .get(&258)
                .map(|v| v.unsigned(bytes, endian, 16))
                .transpose()?
                .unwrap_or_else(|| vec![1]);
            let formats = tags
                .get(&339)
                .map(|v| v.unsigned(bytes, endian, 16))
                .transpose()?
                .unwrap_or_else(|| vec![1]);
            let extras = tags
                .get(&338)
                .map(|v| v.unsigned(bytes, endian, 16))
                .transpose()?
                .unwrap_or_default();
            let icc_range = tags
                .get(&34675)
                .map(|value| {
                    if !matches!(value.kind, 1 | 7) {
                        return Err(invalid("ICC 必须为 BYTE 或 UNDEFINED 字节字段"));
                    }
                    Ok(value.range.clone())
                })
                .transpose()?;
            let mut unsupported = None;
            if !matches!(photometric, 0..=2) {
                unsupported = Some(
                    "当前仅支持 RGB 和灰度 TIFF；CMYK、Lab、调色板及其他色彩空间暂不支持".into(),
                );
            }
            if formats.iter().any(|&n| n != 1) {
                unsupported = Some("暂不支持浮点或有符号 TIFF 样本".into());
            }
            let bilevel = photometric <= 1 && samples == 1 && depths[0] == 1;
            if (!matches!(depths[0], 8 | 16) && !bilevel)
                || depths.iter().any(|&n| n != depths[0])
                || !(depths.len() == 1 || depths.len() as u64 == samples)
            {
                unsupported = Some("当前支持 1 位黑白，以及各通道同为 8 位或 16 位的 TIFF".into());
            }
            let has_alpha = photometric == 2 && samples == 4;
            if (photometric == 2 && !matches!(samples, 3 | 4)) || (photometric <= 1 && samples != 1)
            {
                unsupported = Some("暂不支持此 TIFF 通道布局（包括灰度加透明通道）".into());
            }
            if has_alpha && extras.as_slice() != [1] && extras.as_slice() != [2] {
                unsupported = Some("RGBA TIFF 必须明确标记关联或非关联透明通道".into());
            }
            if !has_alpha && !extras.is_empty() {
                unsupported = Some("暂不支持此 TIFF 附加通道布局".into());
            }
            // Validate every strip/tile range without materializing their compressed bytes.
            for (offset_tag, length_tag) in [(273, 279), (324, 325)] {
                match (tags.get(&offset_tag), tags.get(&length_tag)) {
                    (Some(offsets), Some(lengths)) => {
                        let offsets = offsets.unsigned(bytes, endian, MAX_VALUE_BYTES)?;
                        let lengths = lengths.unsigned(bytes, endian, MAX_VALUE_BYTES)?;
                        if offsets.len() != lengths.len() {
                            return Err(invalid("像素块偏移与长度数量不同"));
                        }
                        for (offset, length) in offsets.into_iter().zip(lengths) {
                            cancel.check()?;
                            if offset < header_length as u64 || length == 0 {
                                return Err(invalid("像素块范围无效"));
                            }
                            checked_range(offset, length, bytes)?;
                        }
                    }
                    (None, None) => {}
                    _ => return Err(invalid("像素块偏移或长度字段缺失")),
                }
            }
            entries.push(TiffPage {
                index: entries.len(),
                width,
                height,
                bit_depth: depths[0].min(u16::MAX as u64) as u16,
                samples: samples.min(u16::MAX as u64) as u16,
                orientation: orientation as u8,
                has_alpha,
                ifd_offset: next as usize,
                icc_range,
                associated_alpha: has_alpha && extras.as_slice() == [1],
                unsupported,
            });
            let pointer = table.end - pointer_length;
            next = if big_tiff {
                endian.u64(&bytes[pointer..table.end])
            } else {
                u64::from(endian.u32(&bytes[pointer..table.end]))
            };
        }
        if entries.is_empty() {
            return Err(invalid("容器没有图片页"));
        }
        Ok(Self {
            entries,
            selected_index: 0,
            big_tiff,
            endian,
        })
    }

    pub fn select(&mut self, index: Option<usize>) -> Result<()> {
        if let Some(index) = index {
            if index >= self.entries.len() {
                return Err(invalid("所选页已不存在"));
            }
            self.selected_index = index;
        }
        Ok(())
    }

    /// The TIFF codec sees only the chosen main IFD as its first image. Absolute strip and
    /// tag offsets keep referring to the original immutable input; no file-sized copy is made.
    pub fn selected_decoder<'a>(
        &self,
        bytes: &'a [u8],
        cancel: &'a Cancellation,
    ) -> Result<TiffPageDecoder<'a>> {
        cancel.check()?;
        let page = self
            .entries
            .get(self.selected_index)
            .ok_or_else(|| invalid("所选页已不存在"))?;
        // Public callers may supply a replacement byte slice after inspection. Recheck its
        // bounded directory before the codec constructor, which reads metadata immediately.
        let current = Self::parse(bytes, cancel)?;
        if current.big_tiff != self.big_tiff
            || current.endian != self.endian
            || current.entries.get(self.selected_index) != Some(page)
        {
            return Err(invalid("目录已变化，请重新读取文件"));
        }
        if let Some(reason) = &page.unsupported {
            return Err(ToolError::Invalid(reason.clone()));
        }
        pipeline::validate_dimensions(page.width, page.height)?;
        let decoded_bytes = u64::from(page.width)
            * u64::from(page.height)
            * u64::from(page.samples)
            * u64::from(page.bit_depth.div_ceil(8));
        if decoded_bytes > pipeline::MAX_DECODE_BYTES {
            return Err(invalid("解码内存超过 128 MiB"));
        }
        let mut header = [0u8; 16];
        let header_length = if self.big_tiff { 16 } else { 8 };
        if bytes.len() < header_length {
            return Err(invalid("文件头不完整"));
        }
        header[..header_length].copy_from_slice(&bytes[..header_length]);
        if self.big_tiff {
            header[8..16].copy_from_slice(&match self.endian {
                Endian::Little => (page.ifd_offset as u64).to_le_bytes(),
                Endian::Big => (page.ifd_offset as u64).to_be_bytes(),
            });
        } else {
            header[4..8].copy_from_slice(&match self.endian {
                Endian::Little => (page.ifd_offset as u32).to_le_bytes(),
                Endian::Big => (page.ifd_offset as u32).to_be_bytes(),
            });
        }
        let reader = TiffPageReader {
            bytes,
            header,
            header_length,
            position: 0,
            cancel,
        };
        let mut inner = TiffDecoder::new(reader)?;
        let (width, height) = inner.dimensions();
        pipeline::validate_dimensions(width, height)?;
        if (width, height) != (page.width, page.height)
            || inner.total_bytes() > pipeline::MAX_DECODE_BYTES
        {
            return Err(invalid("解码尺寸与目录不一致或超出内存限制"));
        }
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(pipeline::MAX_DIMENSION);
        limits.max_image_height = Some(pipeline::MAX_DIMENSION);
        limits.max_alloc = Some(pipeline::MAX_DECODE_BYTES);
        inner.set_limits(limits)?;
        cancel.check()?;
        Ok(TiffPageDecoder {
            inner,
            associated_alpha: page.associated_alpha,
            icc: page.icc_range.as_ref().map(|range| &bytes[range.clone()]),
            cancel,
        })
    }
}

pub struct TiffPageDecoder<'a> {
    inner: TiffDecoder<TiffPageReader<'a>>,
    associated_alpha: bool,
    icc: Option<&'a [u8]>,
    cancel: &'a Cancellation,
}

impl ImageDecoder for TiffPageDecoder<'_> {
    fn dimensions(&self) -> (u32, u32) {
        self.inner.dimensions()
    }
    fn color_type(&self) -> image::ColorType {
        self.inner.color_type()
    }
    fn original_color_type(&self) -> image::ExtendedColorType {
        self.inner.original_color_type()
    }
    fn orientation(&mut self) -> ImageResult<Orientation> {
        self.inner.orientation()
    }
    fn icc_profile(&mut self) -> ImageResult<Option<Vec<u8>>> {
        io_check(self.cancel)?;
        // image/tiff ties TIFF Value decoding to the selected image's byte budget.
        // For a small image even a valid ICC exceeds that budget, and image silently
        // drops the metadata error. Use the preflight-checked raw bytes instead.
        let Some(profile) = self.icc else {
            return Ok(None);
        };
        let mut output = Vec::with_capacity(profile.len());
        for chunk in profile.chunks(READ_CHECK_BYTES) {
            io_check(self.cancel)?;
            output.extend_from_slice(chunk);
        }
        Ok(Some(output))
    }
    fn set_limits(&mut self, limits: image::Limits) -> ImageResult<()> {
        self.inner.set_limits(limits)
    }
    fn read_image(self, output: &mut [u8]) -> ImageResult<()> {
        let color_type = self.inner.color_type();
        self.inner.read_image(output)?;
        if self.associated_alpha {
            // image/tiff returns stored associated RGB values. The viewer's RGBA contract
            // uses straight alpha, so normalize before the shared ICC/display path.
            let step = usize::from(color_type.bytes_per_pixel());
            for chunk in output.chunks_mut(READ_CHECK_BYTES / step * step) {
                io_check(self.cancel)?;
                for pixel in chunk.chunks_exact_mut(step) {
                    if color_type == image::ColorType::Rgba8 {
                        let alpha = u32::from(pixel[3]);
                        for component in &mut pixel[..3] {
                            *component = (u32::from(*component) * 255 + alpha / 2)
                                .checked_div(alpha)
                                .unwrap_or(0)
                                .min(255) as u8;
                        }
                    } else if color_type == image::ColorType::Rgba16 {
                        let alpha = u64::from(u16::from_ne_bytes(pixel[6..8].try_into().unwrap()));
                        for component in pixel[..6].as_chunks_mut::<2>().0 {
                            let value = u64::from(u16::from_ne_bytes(*component));
                            let value = (value * 65535 + alpha / 2)
                                .checked_div(alpha)
                                .unwrap_or(0)
                                .min(65535) as u16;
                            component.copy_from_slice(&value.to_ne_bytes());
                        }
                    }
                }
            }
        }
        io_check(self.cancel)?;
        Ok(())
    }
    fn read_image_boxed(self: Box<Self>, output: &mut [u8]) -> ImageResult<()> {
        (*self).read_image(output)
    }
}

fn io_check(cancel: &Cancellation) -> io::Result<()> {
    cancel
        .check()
        .map_err(|_| io::Error::other("图片读取已取消"))
}

struct TiffPageReader<'a> {
    bytes: &'a [u8],
    header: [u8; 16],
    header_length: usize,
    position: u64,
    cancel: &'a Cancellation,
}

impl Read for TiffPageReader<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let input = self.fill_buf()?;
        let length = input.len().min(output.len());
        output[..length].copy_from_slice(&input[..length]);
        self.consume(length);
        Ok(length)
    }
}
impl BufRead for TiffPageReader<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        io_check(self.cancel)?;
        if self.position >= self.bytes.len() as u64 {
            return Ok(&[]);
        }
        let position = self.position as usize;
        if position < self.header_length {
            Ok(&self.header[position..self.header_length])
        } else {
            Ok(&self.bytes[position
                ..self
                    .bytes
                    .len()
                    .min(position.saturating_add(READ_CHECK_BYTES))])
        }
    }
    fn consume(&mut self, amount: usize) {
        self.position = self.position.saturating_add(amount as u64);
    }
}
impl Seek for TiffPageReader<'_> {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        io_check(self.cancel)?;
        let position = match from {
            SeekFrom::Start(position) => i128::from(position),
            SeekFrom::End(offset) => self.bytes.len() as i128 + i128::from(offset),
            SeekFrom::Current(offset) => i128::from(self.position) + i128::from(offset),
        };
        self.position = u64::try_from(position).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "TIFF seek outside valid range")
        })?;
        Ok(self.position)
    }
}
