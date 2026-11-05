//! On-disk record format for the decoded-pixel cache.
//!
//! The layout is a fixed header, a small variable-length metadata block and one raw
//! RGBA payload. It is deliberately boring: no compression, no chunking, no version
//! negotiation beyond a numeric version, so a partially written or truncated file is
//! always rejected instead of being half-trusted. Two checksums guard the record:
//! `meta_crc` covers the fixed header, `pixel_crc` covers the payload, which is the
//! part a torn write can corrupt while leaving the header intact.
//!
//! Pure `std`: this module has no crate dependencies, so the format can be exercised
//! on its own terms.

/// 8-byte magic. The trailing digit is the format generation.
pub const MAGIC: [u8; 8] = *b"GLMEPIX1";
pub const VERSION: u16 = 1;
/// Bytes before the variable-length string block.
pub const FIXED_HEADER_LEN: usize = 64;
/// A cache record is refused above this size; a decode result never legitimately
/// exceeds the 16 MP viewer limit by this factor.
pub const MAX_PIXEL_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_STRING_BYTES: usize = 4096;
pub const MAX_WARNINGS: usize = 16;

const FLAG_HAS_ALPHA: u8 = 1 << 0;
const FLAG_COLOR_MANAGED: u8 = 1 << 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatError {
    BadMagic,
    UnsupportedVersion(u16),
    Truncated,
    MetaCrc,
    PixelCrc,
    BadDimensions(u32, u32),
    SizeMismatch,
    StringTooLong,
    TooManyWarnings,
    Overflow,
}

impl std::fmt::Display for FormatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadMagic => write!(f, "缓存记录标识不正确"),
            Self::UnsupportedVersion(version) => write!(f, "缓存记录版本不支持：{version}"),
            Self::Truncated => write!(f, "缓存记录被截断"),
            Self::MetaCrc => write!(f, "缓存记录头校验失败"),
            Self::PixelCrc => write!(f, "缓存像素校验失败"),
            Self::BadDimensions(width, height) => write!(f, "缓存记录尺寸无效：{width}×{height}"),
            Self::SizeMismatch => write!(f, "缓存像素长度与尺寸不一致"),
            Self::StringTooLong => write!(f, "缓存记录字段过长"),
            Self::TooManyWarnings => write!(f, "缓存记录警告过多"),
            Self::Overflow => write!(f, "缓存记录长度溢出"),
        }
    }
}

impl std::error::Error for FormatError {}

/// Everything but the pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordHeader {
    pub width: u32,
    pub height: u32,
    pub format: u8,
    pub orientation: u8,
    pub has_alpha: bool,
    pub color_managed: bool,
    /// Size of the source file this record was decoded from.
    pub source_bytes: u64,
    /// How long the original decode took, kept so the cache can explain itself.
    pub decode_ms: u64,
    pub created_unix: u64,
}

impl RecordHeader {
    pub fn flags(&self) -> u8 {
        let mut flags = 0;
        if self.has_alpha {
            flags |= FLAG_HAS_ALPHA;
        }
        if self.color_managed {
            flags |= FLAG_COLOR_MANAGED;
        }
        flags
    }

    pub fn expected_pixel_bytes(&self) -> Option<u64> {
        u64::from(self.width)
            .checked_mul(u64::from(self.height))?
            .checked_mul(4)
    }
}

/// A parsed record borrowing from the on-disk buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record<'a> {
    pub header: RecordHeader,
    pub color_status: &'a str,
    pub source_digest: &'a str,
    /// Source path recorded at write time; a cache hit must match it byte for byte.
    pub source_path: &'a str,
    pub variant: u32,
    pub warnings: Vec<&'a str>,
    pub pixels: &'a [u8],
}

pub struct EncodeInput<'a> {
    pub header: RecordHeader,
    pub color_status: &'a str,
    pub source_digest: &'a str,
    pub source_path: &'a str,
    pub variant: u32,
    pub warnings: &'a [String],
    pub pixels: &'a [u8],
}

/// Serialize one record.
pub fn encode(input: &EncodeInput<'_>) -> Result<Vec<u8>, FormatError> {
    let header = &input.header;
    if header.width == 0 || header.height == 0 {
        return Err(FormatError::BadDimensions(header.width, header.height));
    }
    let expected = header.expected_pixel_bytes().ok_or(FormatError::Overflow)?;
    if expected > MAX_PIXEL_BYTES || input.pixels.len() as u64 != expected {
        return Err(FormatError::SizeMismatch);
    }
    if input.warnings.len() > MAX_WARNINGS {
        return Err(FormatError::TooManyWarnings);
    }
    if input.color_status.len() > MAX_STRING_BYTES
        || input.source_digest.len() > MAX_STRING_BYTES
        || input.source_path.len() > MAX_STRING_BYTES
        || input
            .warnings
            .iter()
            .any(|warning| warning.len() > MAX_STRING_BYTES)
    {
        return Err(FormatError::StringTooLong);
    }
    let strings = string_block_len(
        &[input.color_status, input.source_digest, input.source_path],
        input.warnings,
    )?;
    let mut out = Vec::with_capacity(FIXED_HEADER_LEN + strings + input.pixels.len());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.push(header.flags());
    out.push(header.format);
    out.push(header.orientation);
    out.push(0); // reserved
    out.extend_from_slice(&(FIXED_HEADER_LEN as u16).to_le_bytes());
    out.extend_from_slice(&header.width.to_le_bytes());
    out.extend_from_slice(&header.height.to_le_bytes());
    out.extend_from_slice(&header.source_bytes.to_le_bytes());
    out.extend_from_slice(&header.decode_ms.to_le_bytes());
    out.extend_from_slice(&header.created_unix.to_le_bytes());
    out.extend_from_slice(&expected.to_le_bytes());
    out.extend_from_slice(&crc32(input.pixels).to_le_bytes());
    // meta_crc placeholder; written below once the header bytes are final.
    out.extend_from_slice(&0u32.to_le_bytes());
    debug_assert_eq!(out.len(), FIXED_HEADER_LEN);
    let meta_crc = crc32(&out[..60]);
    out[60..64].copy_from_slice(&meta_crc.to_le_bytes());
    push_str(&mut out, input.color_status);
    push_str(&mut out, input.source_digest);
    push_str(&mut out, input.source_path);
    out.extend_from_slice(&input.variant.to_le_bytes());
    out.extend_from_slice(&(input.warnings.len() as u16).to_le_bytes());
    for warning in input.warnings {
        push_str(&mut out, warning);
    }
    out.extend_from_slice(input.pixels);
    Ok(out)
}

/// Parse one record, validating every length and both checksums.
pub fn decode(bytes: &[u8]) -> Result<Record<'_>, FormatError> {
    if bytes.len() < FIXED_HEADER_LEN {
        return Err(FormatError::Truncated);
    }
    if bytes[..8] != MAGIC {
        return Err(FormatError::BadMagic);
    }
    let version = u16::from_le_bytes([bytes[8], bytes[9]]);
    if version != VERSION {
        return Err(FormatError::UnsupportedVersion(version));
    }
    let flags = bytes[10];
    let format = bytes[11];
    let orientation = bytes[12];
    let header_len = u16::from_le_bytes([bytes[14], bytes[15]]) as usize;
    if header_len != FIXED_HEADER_LEN {
        return Err(FormatError::UnsupportedVersion(version));
    }
    let stored_meta_crc = u32::from_le_bytes([bytes[60], bytes[61], bytes[62], bytes[63]]);
    if crc32(&bytes[..60]) != stored_meta_crc {
        return Err(FormatError::MetaCrc);
    }
    let width = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_le_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    let source_bytes = u64::from_le_bytes(bytes[24..32].try_into().expect("8 bytes"));
    let decode_ms = u64::from_le_bytes(bytes[32..40].try_into().expect("8 bytes"));
    let created_unix = u64::from_le_bytes(bytes[40..48].try_into().expect("8 bytes"));
    let pixel_bytes = u64::from_le_bytes(bytes[48..56].try_into().expect("8 bytes"));
    let pixel_crc = u32::from_le_bytes(bytes[56..60].try_into().expect("4 bytes"));
    let header = RecordHeader {
        width,
        height,
        format,
        orientation,
        has_alpha: flags & FLAG_HAS_ALPHA != 0,
        color_managed: flags & FLAG_COLOR_MANAGED != 0,
        source_bytes,
        decode_ms,
        created_unix,
    };
    if width == 0 || height == 0 {
        return Err(FormatError::BadDimensions(width, height));
    }
    if header.expected_pixel_bytes() != Some(pixel_bytes) || pixel_bytes > MAX_PIXEL_BYTES {
        return Err(FormatError::SizeMismatch);
    }
    let mut cursor = Cursor {
        bytes,
        offset: FIXED_HEADER_LEN,
    };
    let color_status = cursor.str()?;
    let source_digest = cursor.str()?;
    let source_path = cursor.str()?;
    let variant = cursor.u32()?;
    let warning_count = cursor.u16()? as usize;
    if warning_count > MAX_WARNINGS {
        return Err(FormatError::TooManyWarnings);
    }
    let mut warnings = Vec::with_capacity(warning_count);
    for _ in 0..warning_count {
        warnings.push(cursor.str()?);
    }
    let remaining = bytes.len() - cursor.offset;
    if remaining as u64 != pixel_bytes {
        return Err(FormatError::SizeMismatch);
    }
    let pixels = &bytes[cursor.offset..];
    if crc32(pixels) != pixel_crc {
        return Err(FormatError::PixelCrc);
    }
    Ok(Record {
        header,
        color_status,
        source_digest,
        source_path,
        variant,
        warnings,
        pixels,
    })
}

fn push_str(out: &mut Vec<u8>, value: &str) {
    out.extend_from_slice(&(value.len() as u16).to_le_bytes());
    out.extend_from_slice(value.as_bytes());
}

fn string_block_len(strings: &[&str], warnings: &[String]) -> Result<usize, FormatError> {
    let mut total = 0usize;
    for value in strings {
        total = total
            .checked_add(2 + value.len())
            .ok_or(FormatError::Overflow)?;
    }
    total = total.checked_add(4).ok_or(FormatError::Overflow)?;
    total = total.checked_add(2).ok_or(FormatError::Overflow)?;
    for warning in warnings {
        total = total
            .checked_add(2 + warning.len())
            .ok_or(FormatError::Overflow)?;
    }
    Ok(total)
}

struct Cursor<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Cursor<'a> {
    fn u32(&mut self) -> Result<u32, FormatError> {
        let end = self.offset.checked_add(4).ok_or(FormatError::Overflow)?;
        let slice = self
            .bytes
            .get(self.offset..end)
            .ok_or(FormatError::Truncated)?;
        self.offset = end;
        Ok(u32::from_le_bytes(
            slice.try_into().expect("checked 4-byte slice"),
        ))
    }

    fn u16(&mut self) -> Result<u16, FormatError> {
        let end = self.offset.checked_add(2).ok_or(FormatError::Overflow)?;
        let slice = self
            .bytes
            .get(self.offset..end)
            .ok_or(FormatError::Truncated)?;
        self.offset = end;
        Ok(u16::from_le_bytes([slice[0], slice[1]]))
    }

    fn str(&mut self) -> Result<&'a str, FormatError> {
        let len = self.u16()? as usize;
        if len > MAX_STRING_BYTES {
            return Err(FormatError::StringTooLong);
        }
        let end = self.offset.checked_add(len).ok_or(FormatError::Overflow)?;
        let slice = self
            .bytes
            .get(self.offset..end)
            .ok_or(FormatError::Truncated)?;
        self.offset = end;
        std::str::from_utf8(slice).map_err(|_| FormatError::Truncated)
    }
}

/// CRC-32 (IEEE 802.3, reflected, as used by zip and PNG).
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header() -> RecordHeader {
        RecordHeader {
            width: 3,
            height: 2,
            format: 7,
            orientation: 1,
            has_alpha: true,
            color_managed: false,
            source_bytes: 4096,
            decode_ms: 512,
            created_unix: 1_700_000_000,
        }
    }

    fn pixels() -> Vec<u8> {
        (0..3u32 * 2 * 4).map(|value| (value % 251) as u8).collect()
    }

    fn encode_with(color_status: &str, source_digest: &str, warnings: &[String]) -> Vec<u8> {
        encode(&EncodeInput {
            header: header(),
            color_status,
            source_digest,
            source_path: "",
            variant: 0,
            warnings,
            pixels: &pixels(),
        })
        .expect("encode")
    }

    #[test]
    fn round_trip_preserves_every_field() {
        let pixels = pixels();
        let warnings = vec!["颜色未核验".to_string(), "部分元数据缺失".to_string()];
        let encoded = encode(&EncodeInput {
            header: header(),
            color_status: "sRGB",
            source_digest: "abc123",
            source_path: "C:\\pics\\a.png",
            variant: 3,
            warnings: &warnings,
            pixels: &pixels,
        })
        .expect("encode");
        let record = decode(&encoded).expect("decode");
        assert_eq!(record.header, header());
        assert_eq!(record.color_status, "sRGB");
        assert_eq!(record.source_digest, "abc123");
        assert_eq!(record.source_path, "C:\\pics\\a.png");
        assert_eq!(record.variant, 3);
        assert_eq!(record.warnings, vec!["颜色未核验", "部分元数据缺失"]);
        assert_eq!(record.pixels, &pixels[..]);
    }

    #[test]
    fn empty_metadata_round_trips() {
        let encoded = encode_with("", "", &[]);
        let record = decode(&encoded).expect("decode");
        assert!(record.color_status.is_empty());
        assert!(record.source_digest.is_empty());
        assert!(record.source_path.is_empty());
        assert_eq!(record.variant, 0);
        assert!(record.warnings.is_empty());
    }

    #[test]
    fn payload_corruption_is_detected() {
        let mut encoded = encode_with("sRGB", "abc", &[]);
        let last = encoded.len() - 1;
        encoded[last] ^= 0xFF;
        assert_eq!(decode(&encoded), Err(FormatError::PixelCrc));
    }

    #[test]
    fn header_corruption_is_detected_before_any_allocation() {
        let mut encoded = encode_with("", "", &[]);
        // Claim a much larger image: the meta checksum must reject it first.
        encoded[16..20].copy_from_slice(&4000u32.to_le_bytes());
        assert_eq!(decode(&encoded), Err(FormatError::MetaCrc));
    }

    #[test]
    fn truncation_and_bad_magic_are_rejected() {
        let encoded = encode_with("sRGB", "d", &[]);
        assert_eq!(decode(&encoded[..10]), Err(FormatError::Truncated));
        assert_eq!(
            decode(&encoded[..encoded.len() - 4]),
            Err(FormatError::SizeMismatch)
        );
        let mut wrong = encoded.clone();
        wrong[0] = b'X';
        assert_eq!(decode(&wrong), Err(FormatError::BadMagic));
        let mut version = encoded;
        version[8] = 9;
        assert_eq!(decode(&version), Err(FormatError::UnsupportedVersion(9)));
    }

    #[test]
    fn metadata_truncation_inside_the_string_block_is_rejected() {
        let encoded = encode_with("sRGB", "digest", &["warn".to_string()]);
        // Cut inside the string block but keep pixel_bytes claims intact.
        let cut = FIXED_HEADER_LEN + 2 + 4;
        assert_eq!(decode(&encoded[..cut]), Err(FormatError::Truncated));
    }

    #[test]
    fn encode_rejects_mismatched_and_oversized_payloads() {
        assert_eq!(
            encode(&EncodeInput {
                header: header(),
                color_status: "",
                source_digest: "",
                source_path: "",
                variant: 0,
                warnings: &[],
                pixels: &[0u8; 8],
            }),
            Err(FormatError::SizeMismatch)
        );
        let mut bad = header();
        bad.width = 0;
        assert_eq!(
            encode(&EncodeInput {
                header: bad,
                color_status: "",
                source_digest: "",
                source_path: "",
                variant: 0,
                warnings: &[],
                pixels: &[],
            }),
            Err(FormatError::BadDimensions(0, 2))
        );
        let warnings: Vec<String> = (0..=MAX_WARNINGS).map(|i| i.to_string()).collect();
        assert_eq!(
            encode(&EncodeInput {
                header: header(),
                color_status: "",
                source_digest: "",
                source_path: "",
                variant: 0,
                warnings: &warnings,
                pixels: &pixels(),
            }),
            Err(FormatError::TooManyWarnings)
        );
        let long = "x".repeat(MAX_STRING_BYTES + 1);
        assert_eq!(
            encode(&EncodeInput {
                header: header(),
                color_status: &long,
                source_digest: "",
                source_path: "",
                variant: 0,
                warnings: &[],
                pixels: &pixels(),
            }),
            Err(FormatError::StringTooLong)
        );
    }

    #[test]
    fn crc32_matches_the_reference_vector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }
}
