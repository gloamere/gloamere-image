//! First-frame planning: which container is this, and what is the cheapest path to
//! *some* pixels for it?
//!
//! Opening a 40 MB RAW or a layered PSD is dominated by the full decode, but the
//! viewer only needs a screen-sized frame to feel instant. Production viewers pick
//! a cheaper source when the container offers one — an embedded preview, a
//! reduced-resolution directory, or a subsampled read — and escalate to the full
//! decode afterwards. This module is that decision table, kept pure so the choice
//! can be tested and logged without a decoder in the loop.
//!
//! [`plan`] classifies by magic only. It never reads beyond the sniff window and
//! never trusts a file extension, because a mislabelled `.jpg` is common.

/// Container families the planner distinguishes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Container {
    Jpeg,
    Png,
    Gif,
    Webp,
    Tiff,
    Heif,
    Avif,
    Psd,
    Eps,
    /// Routed to the out-of-process decoder; never parsed in the viewer process.
    Pdf,
    Illustrator,
    OpenExr,
    JpegXl,
    Bmp,
    Ico,
    Tga,
    Raw(RawFamily),
    Unknown,
}

/// RAW families whose containers expose an embedded JPEG preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RawFamily {
    Canon,
    Nikon,
    Sony,
    Fujifilm,
    Olympus,
    Panasonic,
    Pentax,
    Dng,
    Generic,
}

/// The cheapest route to a first frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FastPath {
    /// A complete preview image is embedded in a metadata block.
    EmbeddedPreview,
    /// The container carries a reduced-resolution directory or thumbnail plane.
    ReducedImage,
    /// Rows or tiles can be skipped while decoding to land at a smaller size.
    SubsampledDecode,
    /// A scalable decode exists (progressive JPEG, tiled pyramid).
    ScaledDecode,
    /// Nothing cheaper than a full decode.
    FullDecode,
}

/// Rough relative cost, for logging and for deciding whether to defer to a worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cost {
    Trivial,
    Low,
    Medium,
    High,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodePlan {
    pub container: Container,
    pub fast_path: FastPath,
    pub cost: Cost,
    /// True when the fast path yields a frame that is *not* the full image and the
    /// viewer must therefore refine (decode again, or swap in a tiled source).
    pub needs_refinement: bool,
}

/// Bytes the sniffer inspects. Every signature below resolves within this window.
pub const SNIFF_LEN: usize = 64;

/// Classify a header and choose the first path to pixels.
pub fn plan(header: &[u8]) -> DecodePlan {
    let container = sniff(header);
    let (fast_path, cost, needs_refinement) = match container {
        Container::Jpeg => (FastPath::ScaledDecode, Cost::Low, false),
        Container::Png => (FastPath::SubsampledDecode, Cost::Medium, false),
        Container::Gif | Container::Bmp | Container::Ico | Container::Tga => {
            (FastPath::FullDecode, Cost::Trivial, false)
        }
        Container::Webp => (FastPath::FullDecode, Cost::Low, false),
        Container::Tiff => (FastPath::ReducedImage, Cost::Medium, true),
        Container::Heif | Container::Avif => (FastPath::ReducedImage, Cost::High, true),
        Container::Psd => (FastPath::EmbeddedPreview, Cost::High, true),
        Container::Eps => (FastPath::EmbeddedPreview, Cost::Medium, true),
        // A PDF is never decoded in-process: the planner only records that this file
        // belongs to the subprocess path so the caller never reaches a parser here.
        Container::Pdf => (FastPath::FullDecode, Cost::High, false),
        Container::Illustrator => (FastPath::EmbeddedPreview, Cost::Medium, true),
        Container::OpenExr => (FastPath::FullDecode, Cost::High, false),
        Container::JpegXl => (FastPath::ScaledDecode, Cost::Medium, false),
        Container::Raw(_) => (FastPath::EmbeddedPreview, Cost::High, true),
        Container::Unknown => (FastPath::FullDecode, Cost::High, false),
    };
    DecodePlan {
        container,
        fast_path,
        cost,
        needs_refinement,
    }
}

/// Identify the container from its first bytes.
pub fn sniff(header: &[u8]) -> Container {
    let window = &header[..header.len().min(SNIFF_LEN)];
    if window.starts_with(b"FUJIFILMCCD-RAW") {
        return Container::Raw(RawFamily::Fujifilm);
    }
    if window.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Container::Jpeg;
    }
    if window.starts_with(b"\x89PNG\r\n\x1A\n") {
        return Container::Png;
    }
    if window.starts_with(b"GIF87a") || window.starts_with(b"GIF89a") {
        return Container::Gif;
    }
    if window.len() >= 12 && &window[..4] == b"RIFF" && &window[8..12] == b"WEBP" {
        return Container::Webp;
    }
    // BigTIFF magic is only used by DNG in practice; a classic TIFF magic is a
    // plain TIFF unless the CR2 pre-header follows it.
    if window.starts_with(b"II+\0") {
        return Container::Raw(RawFamily::Dng);
    }
    if window.starts_with(b"II*\0") {
        if window.len() >= 10 && &window[8..10] == b"CR" {
            return Container::Raw(RawFamily::Canon);
        }
        return Container::Tiff;
    }
    if window.starts_with(b"MM\0*") || window.starts_with(b"MM\0+") {
        return Container::Tiff;
    }
    if window.starts_with(b"NRV") || window.starts_with(b"NRW") {
        return Container::Raw(RawFamily::Nikon);
    }
    if window.starts_with(b"SONY") || window.starts_with(b"ARW") {
        return Container::Raw(RawFamily::Sony);
    }
    if window.starts_with(b"PENTAX") || window.starts_with(b"MLY0") {
        return Container::Raw(RawFamily::Pentax);
    }
    if window.len() >= 12 && &window[4..8] == b"ftyp" {
        let brand = &window[8..12];
        return match brand {
            b"avif" | b"avis" => Container::Avif,
            b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1" | b"heim" | b"heis" => {
                Container::Heif
            }
            _ => Container::Heif,
        };
    }
    // PSD magic is "8BPS" followed by a version word, so only four bytes are fixed.
    if window.starts_with(b"8BPS") {
        return Container::Psd;
    }
    if window.starts_with(b"%!PS-Adobe") || window.starts_with(b"\xC5\xD0\xD3\xC6") {
        return Container::Eps;
    }
    if window.starts_with(b"%PDF") {
        return Container::Pdf;
    }
    if window.starts_with(&[0x76, 0x2F, 0x31, 0x01]) {
        return Container::OpenExr;
    }
    if window.starts_with(&[0xFF, 0x0A]) || window.starts_with(b"\x00\x00\x00\x0CJXL ") {
        return Container::JpegXl;
    }
    if window.starts_with(b"BM") && window.len() >= 14 {
        return Container::Bmp;
    }
    if window.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        return Container::Ico;
    }
    Container::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jpeg_and_png_take_scaled_and_subsampled_paths() {
        let jpeg = plan(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10]);
        assert_eq!(jpeg.container, Container::Jpeg);
        assert_eq!(jpeg.fast_path, FastPath::ScaledDecode);
        assert!(!jpeg.needs_refinement);

        let png = plan(b"\x89PNG\r\n\x1A\n\x00\x00\x00\x0DIHDR");
        assert_eq!(png.container, Container::Png);
        assert_eq!(png.fast_path, FastPath::SubsampledDecode);
    }

    #[test]
    fn containers_with_embedded_previews_ask_for_refinement() {
        let psd = plan(b"8BPS\0\x01\x00\x00\x00\x00\x00");
        assert_eq!(psd.container, Container::Psd);
        assert_eq!(psd.fast_path, FastPath::EmbeddedPreview);
        assert!(psd.needs_refinement);
        assert_eq!(psd.cost, Cost::High);

        let eps = plan(b"%!PS-Adobe-3.0 EPSF-3.0");
        assert_eq!(eps.container, Container::Eps);
        assert_eq!(eps.fast_path, FastPath::EmbeddedPreview);
    }

    #[test]
    fn isobmff_brands_separate_avif_from_heif() {
        let mut header = vec![0, 0, 0, 0x20];
        header.extend_from_slice(b"ftyp");
        header.extend_from_slice(b"avif");
        header.extend_from_slice(b"mif1avif");
        let avif = plan(&header);
        assert_eq!(avif.container, Container::Avif);
        assert_eq!(avif.fast_path, FastPath::ReducedImage);

        let mut heic = vec![0, 0, 0, 0x18];
        heic.extend_from_slice(b"ftyp");
        heic.extend_from_slice(b"heic");
        heic.extend_from_slice(b"mif1heic");
        assert_eq!(plan(&heic).container, Container::Heif);
    }

    #[test]
    fn tiff_and_raw_share_a_magic_and_are_told_apart() {
        // A plain TIFF header must stay TIFF: treating every TIFF as RAW would point
        // the viewer at an embedded preview that is not there.
        let plain = plan(b"MM\0*\x00\x00\x00\x08");
        assert_eq!(plain.container, Container::Tiff);
        assert_eq!(plain.fast_path, FastPath::ReducedImage);
        assert!(plain.needs_refinement);
        let little = plan(b"II*\0\x08\x00\x00\x00");
        assert_eq!(little.container, Container::Tiff);
        let big = plan(b"II+\0\x08\x00\x00\x00");
        assert_eq!(big.container, Container::Raw(RawFamily::Dng));
        let mut cr2 = b"II*\0\x10\x00\x00\x00CR\x02\x00".to_vec();
        cr2.resize(24, 0);
        assert_eq!(plan(&cr2).container, Container::Raw(RawFamily::Canon));
    }

    #[test]
    fn fujifilm_raw_header_is_recognised() {
        let mut header = b"FUJIFILMCCD-RAW ".to_vec();
        header.resize(32, 0);
        assert_eq!(plan(&header).container, Container::Raw(RawFamily::Fujifilm));
    }

    #[test]
    fn unknown_and_short_headers_are_safe() {
        assert_eq!(plan(&[]).container, Container::Unknown);
        assert_eq!(plan(&[]).fast_path, FastPath::FullDecode);
        assert_eq!(plan(b"garbage").container, Container::Unknown);
        assert_eq!(
            plan(b"%PDF-1.7").container,
            Container::Pdf,
            "PDF belongs to the subprocess path, never to an in-process parser"
        );
        assert_eq!(
            plan(b"%PDF-1.7").fast_path,
            FastPath::FullDecode,
            "a PDF has no cheap first frame"
        );
        assert_eq!(plan(&[0xFF, 0x0A, 0x00, 0x00]).container, Container::JpegXl);
        assert_eq!(
            plan(b"\x00\x00\x00\x0CJXL \x0D\x0A\x87\x0A").container,
            Container::JpegXl
        );
    }

    #[test]
    fn sniff_never_reads_past_the_window() {
        // A 3-byte buffer is a legal input; every check must be bounds-safe.
        for len in 0..SNIFF_LEN {
            let header = vec![0xFFu8; len];
            let _ = plan(&header);
        }
    }
}
