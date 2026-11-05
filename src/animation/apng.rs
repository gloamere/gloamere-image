//! APNG subframes are decoded on demand; the canvas stores the post-disposal state.
use super::{
    CODEC_ALLOWANCE, LoopPolicy, MAX_FRAMES_PER_TRAVERSAL, alpha_over, codec_error,
    validate_animation_dimensions,
};
use crate::{Cancellation, Result, ToolError, memory, pipeline};
use image::{Rgba, RgbaImage, metadata::Orientation};
use std::{
    io::{self, BufRead, Cursor, Read, Seek, SeekFrom},
    time::Duration,
};

pub(super) struct Header {
    pub dimensions: (u32, u32),
    pub frames: u32,
    pub loops: LoopPolicy,
    pub gray: bool,
    pub icc_present: bool,
}

fn invalid() -> ToolError {
    ToolError::Invalid("APNG 容器、序列号或局部帧尺寸无效".into())
}
fn number(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes[..4].try_into().unwrap())
}

/// Check only checked chunk ranges and fixed control fields, never inflate image data.
/// The codec still checks CRCs and the PNG syntax as each demanded frame is decoded.
pub(super) fn preflight(bytes: &[u8], cancel: &Cancellation) -> Result<Option<Header>> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(invalid());
    }
    let mut position = 8usize;
    let mut dimensions = None;
    let mut header = None;
    let mut image_seen = false;
    let mut frame_has_data = true;
    let mut frames = 0u32;
    let mut sequence = 0u32;
    let mut gray = false;
    let mut icc_present = false;
    while position < bytes.len() {
        cancel.check()?;
        let fixed = bytes.get(position..position + 8).ok_or_else(invalid)?;
        let length = number(fixed) as usize;
        let end = position
            .checked_add(12)
            .and_then(|n| n.checked_add(length))
            .filter(|end| *end <= bytes.len())
            .ok_or_else(invalid)?;
        let kind = &fixed[4..8];
        let data = &bytes[position + 8..end - 4];
        match kind {
            b"IHDR" => {
                if position != 8 || length != 13 || dimensions.is_some() {
                    return Err(invalid());
                }
                dimensions = Some((number(data), number(&data[4..])));
                gray = matches!(data[9], 0 | 4);
            }
            b"acTL" => {
                if image_seen || header.is_some() || length != 8 {
                    return Err(invalid());
                }
                let dimensions = dimensions.ok_or_else(invalid)?;
                validate_animation_dimensions(dimensions.0, dimensions.1)?;
                let count = number(data);
                if count == 0 || count > MAX_FRAMES_PER_TRAVERSAL {
                    return Err(ToolError::Invalid("APNG 帧数必须为 1 至 2000".into()));
                }
                header = Some(Header {
                    dimensions,
                    frames: count,
                    loops: match number(&data[4..]) {
                        0 => LoopPolicy::Infinite,
                        n => LoopPolicy::Finite(n),
                    },
                    gray,
                    icc_present,
                });
            }
            b"iCCP" => {
                if image_seen || icc_present {
                    return Err(invalid());
                }
                icc_present = true;
                if let Some(header) = header.as_mut() {
                    header.icc_present = true;
                }
            }
            b"IDAT" => {
                // Ordinary PNGs leave here before decoding metadata a second time.
                if header.is_none() {
                    return Ok(None);
                }
                image_seen = true;
                frame_has_data = true;
            }
            b"fcTL" => {
                let header = header.as_ref().ok_or_else(invalid)?;
                if length != 26 || number(data) != sequence || !frame_has_data {
                    return Err(invalid());
                }
                sequence = sequence.checked_add(1).ok_or_else(invalid)?;
                frames = frames.checked_add(1).ok_or_else(invalid)?;
                if frames > header.frames {
                    return Err(invalid());
                }
                let (w, h, x, y) = (
                    number(&data[4..]),
                    number(&data[8..]),
                    number(&data[12..]),
                    number(&data[16..]),
                );
                if w == 0
                    || h == 0
                    || x.checked_add(w).is_none_or(|n| n > header.dimensions.0)
                    || y.checked_add(h).is_none_or(|n| n > header.dimensions.1)
                    || data[24] > 2
                    || data[25] > 1
                    || (!image_seen && (x != 0 || y != 0 || (w, h) != header.dimensions))
                {
                    return Err(invalid());
                }
                frame_has_data = false;
            }
            b"fdAT" => {
                if !image_seen || frames == 0 || length < 4 || number(data) != sequence {
                    return Err(invalid());
                }
                sequence = sequence.checked_add(1).ok_or_else(invalid)?;
                frame_has_data = true;
            }
            b"IEND" => {
                if length != 0 {
                    return Err(invalid());
                }
                if let Some(header) = header {
                    if !image_seen || frames != header.frames || !frame_has_data {
                        return Err(invalid());
                    }
                    return Ok(Some(header));
                }
                return Ok(None);
            }
            _ => {}
        }
        position = end;
    }
    Err(invalid())
}

pub(super) fn reader<R: BufRead + Seek>(input: R, metadata: bool) -> Result<png::Reader<R>> {
    let mut decoder = png::Decoder::new_with_limits(
        input,
        png::Limits {
            bytes: CODEC_ALLOWANCE as usize,
        },
    );
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(!metadata);
    decoder.set_transformations(png::Transformations::EXPAND);
    decoder.read_info().map_err(codec_error)
}

pub(super) struct Decoder<R: BufRead + Seek> {
    reader: png::Reader<R>,
    canvas: RgbaImage,
    remaining: u32,
    started: bool,
}
impl<R: BufRead + Seek> Decoder<R> {
    pub fn new(reader: png::Reader<R>, dimensions: (u32, u32), frames: u32) -> Self {
        Self {
            reader,
            canvas: RgbaImage::new(dimensions.0, dimensions.1),
            remaining: frames,
            started: false,
        }
    }
    pub fn ended(&self) -> bool {
        self.remaining == 0
    }
    pub fn next(
        &mut self,
        allow_frame: bool,
        cancel: &Cancellation,
    ) -> Result<Option<(RgbaImage, Duration)>> {
        cancel.check()?;
        if self.ended() {
            return Ok(None);
        }
        if !allow_frame {
            return Err(ToolError::Invalid(
                "动画单次遍历超过 2000 帧，已暂停并保留当前帧".into(),
            ));
        }
        // An IDAT without fcTL is a static fallback, not an animation frame. Advance
        // over its compressed bytes without decoding or using it as the initial canvas.
        if self.started || self.reader.info().frame_control.is_none() {
            self.reader.next_frame_info().map_err(codec_error)?;
        }
        self.started = true;
        let control = self.reader.info().frame_control.ok_or_else(invalid)?;
        let (width, height) = (control.width, control.height);
        let (x, y) = (control.x_offset, control.y_offset);
        if width == 0
            || height == 0
            || x.checked_add(width).is_none_or(|n| n > self.canvas.width())
            || y.checked_add(height)
                .is_none_or(|n| n > self.canvas.height())
        {
            return Err(invalid());
        }
        let (color, depth) = self.reader.output_color_type();
        if !matches!(depth, png::BitDepth::Eight | png::BitDepth::Sixteen)
            || color == png::ColorType::Indexed
        {
            return Err(invalid());
        }
        let channels = color.samples();
        let sample_bytes = if depth == png::BitDepth::Sixteen {
            2
        } else {
            1
        };
        let pixel_bytes = channels * sample_bytes;
        let stride = width as usize * pixel_bytes;
        let mut raw = vec![0; stride * height as usize];
        let mut line = 0usize;
        loop {
            cancel.check()?;
            let Some(row) = self.reader.next_interlaced_row().map_err(codec_error)? else {
                break;
            };
            match row.interlace() {
                png::InterlaceInfo::Adam7(info) => {
                    png::expand_interlaced_row(
                        &mut raw,
                        stride,
                        row.data(),
                        info,
                        (pixel_bytes * 8) as u8,
                    );
                }
                png::InterlaceInfo::Null(_) => {
                    let destination = raw
                        .get_mut(line * stride..(line + 1) * stride)
                        .ok_or_else(invalid)?;
                    if destination.len() != row.data().len() {
                        return Err(invalid());
                    }
                    destination.copy_from_slice(row.data());
                    line += 1;
                }
            }
        }
        if self.remaining == 1 {
            self.reader.finish().map_err(codec_error)?;
        }
        let mut output = self.canvas.clone();
        for (row, samples) in raw.chunks_exact(stride).enumerate() {
            cancel.check()?;
            for (column, sample) in samples.chunks_exact(pixel_bytes).enumerate() {
                // Match image's rounded u16-to-u8 conversion used by the static PNG path.
                let mut components = [0; 4];
                for (component, encoded) in
                    components.iter_mut().zip(sample.chunks_exact(sample_bytes))
                {
                    *component = if sample_bytes == 2 {
                        ((u32::from(u16::from_be_bytes([encoded[0], encoded[1]])) + 128) / 257)
                            as u8
                    } else {
                        encoded[0]
                    };
                }
                let sample = &components[..channels];
                let src = match color {
                    png::ColorType::Grayscale => [sample[0], sample[0], sample[0], 255],
                    png::ColorType::GrayscaleAlpha => [sample[0], sample[0], sample[0], sample[1]],
                    png::ColorType::Rgb => [sample[0], sample[1], sample[2], 255],
                    png::ColorType::Rgba => sample.try_into().unwrap(),
                    png::ColorType::Indexed => unreachable!(),
                };
                let (px, py) = (x + column as u32, y + row as u32);
                let destination = output.get_pixel_mut(px, py);
                *destination = Rgba(match control.blend_op {
                    png::BlendOp::Source => src,
                    png::BlendOp::Over => alpha_over(src, destination.0),
                });
                match control.dispose_op {
                    png::DisposeOp::None => self.canvas.put_pixel(px, py, *destination),
                    png::DisposeOp::Background => self.canvas.put_pixel(px, py, Rgba([0; 4])),
                    // On frame one the prior state is transparent, matching BACKGROUND.
                    png::DisposeOp::Previous => {}
                }
            }
        }
        self.remaining -= 1;
        let denominator = if control.delay_den == 0 {
            100
        } else {
            control.delay_den
        };
        let delay = Duration::from_nanos(
            u64::from(control.delay_num) * 1_000_000_000 / u64::from(denominator),
        );
        Ok(Some((output, delay)))
    }
}

struct BorrowedReader<'a> {
    cursor: Cursor<&'a [u8]>,
    cancel: &'a Cancellation,
}
impl Read for BorrowedReader<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        self.cancel
            .check()
            .map_err(|_| io::Error::other("动画读取已取消"))?;
        self.cursor.read(output)
    }
}
impl BufRead for BorrowedReader<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.cancel
            .check()
            .map_err(|_| io::Error::other("动画读取已取消"))?;
        self.cursor.fill_buf()
    }
    fn consume(&mut self, count: usize) {
        self.cursor.consume(count);
    }
}
impl Seek for BorrowedReader<'_> {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.cancel
            .check()
            .map_err(|_| io::Error::other("动画读取已取消"))?;
        self.cursor.seek(from)
    }
}

pub(crate) struct Preview {
    pub pixels: RgbaImage,
    pub orientation: Orientation,
    pub icc: Option<Vec<u8>>,
    pub gray_encoded: bool,
}
pub(crate) fn first_frame_preview(
    bytes: &[u8],
    cancel: &Cancellation,
    reservation: &mut memory::Reservation,
) -> Result<Option<Preview>> {
    let Some(header) = preflight(bytes, cancel)? else {
        return Ok(None);
    };
    let canvas = memory::rgba_bytes(header.dimensions.0, header.dimensions.1);
    reservation.resize(reservation.bytes().max(canvas * 5 + CODEC_ALLOWANCE * 2))?;
    let input = BorrowedReader {
        cursor: Cursor::new(bytes),
        cancel,
    };
    let reader = reader(input, true)?;
    let orientation = reader
        .info()
        .exif_metadata
        .as_deref()
        .and_then(Orientation::from_exif_chunk)
        .unwrap_or(Orientation::NoTransforms);
    let icc = reader
        .info()
        .icc_profile
        .as_deref()
        .filter(|icc| icc.len() <= pipeline::MAX_ICC_BYTES)
        .map(<[u8]>::to_vec);
    let mut decoder = Decoder::new(reader, header.dimensions, header.frames);
    let (pixels, _) = decoder.next(true, cancel)?.ok_or_else(invalid)?;
    Ok(Some(Preview {
        pixels,
        orientation,
        icc,
        gray_encoded: header.gray,
    }))
}
