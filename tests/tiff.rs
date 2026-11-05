use image::{DynamicImage, ImageDecoder, ImageFormat, Rgba, RgbaImage, metadata::Orientation};
use light_image_tool::{
    Cancellation, ToolError,
    export::{self, ExportFormat, ExportOptions},
    pipeline,
    tiff_container::{MAX_TIFF_PAGES, TiffDirectory, matches_signature},
};
use sha2::{Digest, Sha256};
use std::{fs, io::Write};

#[derive(Clone)]
struct Page {
    width: u32,
    height: u32,
    depth: u16,
    channels: u16,
    photometric: u16,
    orientation: u16,
    extra: Option<u16>,
    sample_format: u16,
    icc: Option<Vec<u8>>,
    compression: u16,
    pixels: Vec<u8>,
}

impl Page {
    fn rgb(color: [u8; 3]) -> Self {
        Self {
            width: 1,
            height: 1,
            depth: 8,
            channels: 3,
            photometric: 2,
            orientation: 1,
            extra: None,
            sample_format: 1,
            icc: None,
            compression: 1,
            pixels: color.to_vec(),
        }
    }
}

#[derive(Clone, Copy)]
struct Encoding {
    big: bool,
    be: bool,
}

impl Encoding {
    fn short(self, n: u16) -> Vec<u8> {
        if self.be {
            n.to_be_bytes().to_vec()
        } else {
            n.to_le_bytes().to_vec()
        }
    }
    fn long(self, n: u32) -> Vec<u8> {
        if self.be {
            n.to_be_bytes().to_vec()
        } else {
            n.to_le_bytes().to_vec()
        }
    }
    fn long8(self, n: u64) -> Vec<u8> {
        if self.be {
            n.to_be_bytes().to_vec()
        } else {
            n.to_le_bytes().to_vec()
        }
    }
    fn pointer(self, n: u64) -> Vec<u8> {
        if self.big {
            self.long8(n)
        } else {
            self.long(n as u32)
        }
    }
    fn count(self, n: u64) -> Vec<u8> {
        if self.big {
            self.long8(n)
        } else {
            self.short(n as u16)
        }
    }
    fn entry_length(self) -> usize {
        if self.big { 20 } else { 12 }
    }
    fn pointer_length(self) -> usize {
        if self.big { 8 } else { 4 }
    }
}

struct Tag {
    code: u16,
    kind: u16,
    count: u64,
    data: Vec<u8>,
}

fn fixture(pages: &[Page], encoding: Encoding) -> Vec<u8> {
    let mut bytes = if encoding.be {
        b"MM".to_vec()
    } else {
        b"II".to_vec()
    };
    bytes.extend(encoding.short(if encoding.big { 43 } else { 42 }));
    if encoding.big {
        bytes.extend(encoding.short(8));
        bytes.extend(encoding.short(0));
    }
    let mut link = bytes.len();
    bytes.extend(encoding.pointer(0));
    for page in pages {
        let pixels = if page.compression == 8 {
            let mut encoder =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(&page.pixels).unwrap();
            encoder.finish().unwrap()
        } else if page.compression == 32773 {
            let mut packed = Vec::new();
            for literal in page.pixels.chunks(128) {
                packed.push((literal.len() - 1) as u8);
                packed.extend_from_slice(literal);
            }
            packed
        } else {
            page.pixels.clone()
        };
        let mut tags = vec![
            Tag {
                code: 256,
                kind: 4,
                count: 1,
                data: encoding.long(page.width),
            },
            Tag {
                code: 257,
                kind: 4,
                count: 1,
                data: encoding.long(page.height),
            },
            Tag {
                code: 258,
                kind: 3,
                count: u64::from(page.channels),
                data: encoding.short(page.depth).repeat(page.channels as usize),
            },
            Tag {
                code: 259,
                kind: 3,
                count: 1,
                data: encoding.short(page.compression),
            },
            Tag {
                code: 262,
                kind: 3,
                count: 1,
                data: encoding.short(page.photometric),
            },
            Tag {
                code: 273,
                kind: if encoding.big { 16 } else { 4 },
                count: 1,
                data: encoding.pointer(0),
            },
            Tag {
                code: 274,
                kind: 3,
                count: 1,
                data: encoding.short(page.orientation),
            },
            Tag {
                code: 277,
                kind: 3,
                count: 1,
                data: encoding.short(page.channels),
            },
            Tag {
                code: 278,
                kind: 4,
                count: 1,
                data: encoding.long(page.height),
            },
            Tag {
                code: 279,
                kind: if encoding.big { 16 } else { 4 },
                count: 1,
                data: encoding.pointer(pixels.len() as u64),
            },
            Tag {
                code: 284,
                kind: 3,
                count: 1,
                data: encoding.short(1),
            },
            Tag {
                code: 339,
                kind: 3,
                count: u64::from(page.channels),
                data: encoding
                    .short(page.sample_format)
                    .repeat(page.channels as usize),
            },
        ];
        if let Some(extra) = page.extra {
            tags.push(Tag {
                code: 338,
                kind: 3,
                count: 1,
                data: encoding.short(extra),
            });
        }
        if let Some(icc) = &page.icc {
            tags.push(Tag {
                code: 34675,
                kind: 7,
                count: icc.len() as u64,
                data: icc.clone(),
            });
        }
        tags.sort_by_key(|tag| tag.code);
        let offset = bytes.len();
        bytes[link..link + encoding.pointer_length()]
            .copy_from_slice(&encoding.pointer(offset as u64));
        bytes.extend(encoding.count(tags.len() as u64));
        let table_start = bytes.len();
        bytes.resize(table_start + tags.len() * encoding.entry_length(), 0);
        link = bytes.len();
        bytes.extend(encoding.pointer(0));
        let mut strip_field = 0;
        for (index, tag) in tags.iter().enumerate() {
            let row = table_start + index * encoding.entry_length();
            bytes[row..row + 2].copy_from_slice(&encoding.short(tag.code));
            bytes[row + 2..row + 4].copy_from_slice(&encoding.short(tag.kind));
            let field = if encoding.big {
                bytes[row + 4..row + 12].copy_from_slice(&encoding.long8(tag.count));
                row + 12
            } else {
                bytes[row + 4..row + 8].copy_from_slice(&encoding.long(tag.count as u32));
                row + 8
            };
            if tag.code == 273 {
                strip_field = field;
            }
            if tag.data.len() <= encoding.pointer_length() {
                bytes[field..field + tag.data.len()].copy_from_slice(&tag.data);
            } else {
                let value_offset = bytes.len();
                bytes[field..field + encoding.pointer_length()]
                    .copy_from_slice(&encoding.pointer(value_offset as u64));
                bytes.extend(&tag.data);
            }
        }
        let pixel_offset = bytes.len();
        bytes[strip_field..strip_field + encoding.pointer_length()]
            .copy_from_slice(&encoding.pointer(pixel_offset as u64));
        bytes.extend(pixels);
        if bytes.len() % 2 != 0 {
            bytes.push(0);
        }
    }
    bytes
}

fn decode(bytes: &[u8], index: usize) -> DynamicImage {
    let cancel = Cancellation::default();
    let mut directory = TiffDirectory::parse(bytes, &cancel).unwrap();
    directory.select(Some(index)).unwrap();
    let mut decoder = directory.selected_decoder(bytes, &cancel).unwrap();
    let orientation = decoder.orientation().unwrap();
    let mut image = DynamicImage::from_decoder(decoder).unwrap();
    image.apply_orientation(orientation);
    image
}

fn first_tag(bytes: &[u8], code: u16) -> usize {
    let offset = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let count = u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap()) as usize;
    (0..count)
        .map(|index| offset + 2 + index * 12)
        .find(|&row| u16::from_le_bytes(bytes[row..row + 2].try_into().unwrap()) == code)
        .unwrap()
}

const CLASSIC: Encoding = Encoding {
    big: false,
    be: false,
};

#[test]
fn tiff_classic_and_bigtiff_both_endians_decode_selected_pages() {
    for big in [false, true] {
        for be in [false, true] {
            let bytes = fixture(
                &[Page::rgb([240, 10, 20]), Page::rgb([5, 230, 40])],
                Encoding { big, be },
            );
            assert!(matches_signature(&bytes));
            let directory = TiffDirectory::parse(&bytes, &Cancellation::default()).unwrap();
            assert_eq!(directory.big_tiff, big);
            assert_eq!(directory.entries.len(), 2);
            assert_eq!(directory.selected_index, 0);
            assert_eq!(
                decode(&bytes, 0).into_rgb8().get_pixel(0, 0).0,
                [240, 10, 20]
            );
            assert_eq!(
                decode(&bytes, 1).into_rgb8().get_pixel(0, 0).0,
                [5, 230, 40]
            );
        }
    }
}

#[test]
fn tiff_rgb_gray_and_white_is_zero_keep_8_and_16_bit_values() {
    for be in [false, true] {
        let encoding = Encoding { big: false, be };
        let mut rgb = Page::rgb([0, 0, 0]);
        rgb.depth = 16;
        rgb.pixels = [0x1234, 0xabcd, 0xffff]
            .into_iter()
            .flat_map(|value| encoding.short(value))
            .collect();
        let mut gray = rgb.clone();
        gray.channels = 1;
        gray.photometric = 1;
        gray.pixels = encoding.short(0x1234);
        let mut white = gray.clone();
        white.photometric = 0;
        let mut gray8 = gray.clone();
        gray8.depth = 8;
        gray8.pixels = vec![103];
        let bytes = fixture(&[rgb, gray, white, gray8], encoding);
        assert_eq!(
            decode(&bytes, 0).into_rgb16().get_pixel(0, 0).0,
            [0x1234, 0xabcd, 0xffff]
        );
        assert_eq!(decode(&bytes, 1).into_luma16().get_pixel(0, 0).0, [0x1234]);
        assert_eq!(decode(&bytes, 2).into_luma16().get_pixel(0, 0).0, [0xedcb]);
        assert_eq!(decode(&bytes, 3).into_luma8().get_pixel(0, 0).0, [103]);
    }
}

#[test]
fn tiff_bilevel_rows_ignore_padding_in_both_photometric_modes_and_compressions() {
    for compression in [1, 8, 32773] {
        for big in [false, true] {
            for be in [false, true] {
                for photometric in [0, 1] {
                    let mut page = Page::rgb([0, 0, 0]);
                    page.width = 9;
                    page.height = 2;
                    page.depth = 1;
                    page.channels = 1;
                    page.photometric = photometric;
                    page.compression = compression;
                    // Odd-width rows have seven padding bits. Deliberately set them
                    // differently, so unpacking the whole strip as one bitstream fails.
                    page.pixels = vec![0b10101010, 0b10000000, 0b01010101, 0b01111111];
                    let bytes = fixture(&[page], Encoding { big, be });
                    let decoded = decode(&bytes, 0).into_luma8();
                    assert_eq!(decoded.dimensions(), (9, 2));
                    for y in 0..2 {
                        for x in 0..9 {
                            let set = (x + y) % 2 == 0;
                            let expected = if set == (photometric == 1) { 255 } else { 0 };
                            assert_eq!(
                                decoded.get_pixel(x, y).0,
                                [expected],
                                "compression={compression}, big={big}, be={be}, photometric={photometric}, x={x}, y={y}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn tiff_rgba_straight_and_associated_alpha_are_normalized() {
    let mut straight = Page::rgb([0, 0, 0]);
    straight.channels = 4;
    straight.extra = Some(2);
    straight.pixels = vec![128, 64, 0, 128];
    let mut associated = straight.clone();
    associated.extra = Some(1);
    associated.pixels = vec![64, 32, 0, 128];
    let bytes = fixture(&[straight, associated], CLASSIC);
    assert_eq!(
        decode(&bytes, 0).into_rgba8().get_pixel(0, 0).0,
        [128, 64, 0, 128]
    );
    assert_eq!(
        decode(&bytes, 1).into_rgba8().get_pixel(0, 0).0,
        [128, 64, 0, 128]
    );
    for be in [false, true] {
        let encoding = Encoding { big: false, be };
        let mut page = Page::rgb([0, 0, 0]);
        page.depth = 16;
        page.channels = 4;
        page.extra = Some(1);
        page.pixels = [16384, 8192, 0, 32768]
            .into_iter()
            .flat_map(|value| encoding.short(value))
            .collect();
        assert_eq!(
            decode(&fixture(&[page], encoding), 0)
                .into_rgba16()
                .get_pixel(0, 0)
                .0,
            [32768, 16384, 0, 32768]
        );
    }
}

#[test]
fn tiff_page_orientation_and_icc_are_exposed_to_shared_color_pipeline() {
    let mut page = Page::rgb([0, 0, 0]);
    page.width = 2;
    page.pixels = vec![255, 0, 0, 0, 255, 0];
    page.orientation = 6;
    let profile = moxcms::ColorProfile::new_display_p3().encode().unwrap();
    page.icc = Some(profile.clone());
    let bytes = fixture(&[Page::rgb([0, 0, 0]), page], CLASSIC);
    let cancel = Cancellation::default();
    let mut directory = TiffDirectory::parse(&bytes, &cancel).unwrap();
    directory.select(Some(1)).unwrap();
    let mut decoder = directory.selected_decoder(&bytes, &cancel).unwrap();
    assert_eq!(decoder.orientation().unwrap(), Orientation::Rotate90);
    assert_eq!(decoder.icc_profile().unwrap(), Some(profile));
    let image = decode(&bytes, 1).into_rgb8();
    assert_eq!(image.dimensions(), (1, 2));
    assert_eq!(image.get_pixel(0, 0).0, [255, 0, 0]);
    assert_eq!(image.get_pixel(0, 1).0, [0, 255, 0]);
}

#[test]
fn tiff_deflate_pages_decode_without_reading_other_page_pixels() {
    let mut broken = Page::rgb([1, 2, 3]);
    broken.compression = 65000;
    let mut compressed = Page::rgb([4, 5, 6]);
    compressed.compression = 8;
    let bytes = fixture(&[broken, compressed], CLASSIC);
    assert_eq!(decode(&bytes, 1).into_rgb8().get_pixel(0, 0).0, [4, 5, 6]);
}

#[test]
fn tiff_unsupported_color_float_and_ambiguous_alpha_fail_explicitly() {
    let mut cmyk = Page::rgb([1, 2, 3]);
    cmyk.photometric = 5;
    let mut lab = cmyk.clone();
    lab.photometric = 8;
    let mut float = Page::rgb([1, 2, 3]);
    float.depth = 32;
    float.sample_format = 3;
    let mut alpha = Page::rgb([1, 2, 3]);
    alpha.channels = 4;
    alpha.pixels.push(127);
    let mut gray_alpha = alpha.clone();
    gray_alpha.photometric = 1;
    gray_alpha.channels = 2;
    gray_alpha.extra = Some(2);
    for page in [cmyk, lab, float, alpha, gray_alpha] {
        let bytes = fixture(&[page], CLASSIC);
        let cancel = Cancellation::default();
        let directory = TiffDirectory::parse(&bytes, &cancel).unwrap();
        let Err(ToolError::Invalid(reason)) = directory.selected_decoder(&bytes, &cancel) else {
            panic!("unsupported page was accepted");
        };
        assert!(reason.contains("TIFF"));
    }
}

#[test]
fn tiff_huge_later_page_does_not_prevent_loading_small_first_page() {
    let mut huge = Page::rgb([1, 2, 3]);
    huge.width = 32769;
    let bytes = fixture(&[Page::rgb([20, 30, 40]), huge], CLASSIC);
    assert_eq!(
        decode(&bytes, 0).into_rgb8().get_pixel(0, 0).0,
        [20, 30, 40]
    );
    let cancel = Cancellation::default();
    let mut directory = TiffDirectory::parse(&bytes, &cancel).unwrap();
    directory.select(Some(1)).unwrap();
    assert!(matches!(
        directory.selected_decoder(&bytes, &cancel),
        Err(ToolError::Invalid(_))
    ));
    assert!(directory.select(Some(2)).is_err());
}

#[test]
fn tiff_rejects_cyclic_and_out_of_bounds_page_chains_and_tag_ranges() {
    let bytes = fixture(&[Page::rgb([1, 2, 3])], CLASSIC);
    let offset = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let count = u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap()) as usize;
    let pointer = offset + 2 + count * 12;
    for next in [offset as u32, u32::MAX, 4] {
        let mut malformed = bytes.clone();
        malformed[pointer..pointer + 4].copy_from_slice(&next.to_le_bytes());
        assert!(TiffDirectory::parse(&malformed, &Cancellation::default()).is_err());
    }
    for tag in [258, 273] {
        let mut malformed = bytes.clone();
        let row = first_tag(&malformed, tag);
        malformed[row + 8..row + 12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(TiffDirectory::parse(&malformed, &Cancellation::default()).is_err());
    }
    for end in [0, 4, 7, pointer + 3] {
        assert!(TiffDirectory::parse(&bytes[..end], &Cancellation::default()).is_err());
    }
}

#[test]
fn tiff_directory_limits_and_cancel_are_checked_before_codec_construction() {
    let mut bytes = fixture(&[Page::rgb([1, 2, 3])], CLASSIC);
    bytes[8..10].copy_from_slice(&1025u16.to_le_bytes());
    assert!(TiffDirectory::parse(&bytes, &Cancellation::default()).is_err());
    let bytes = fixture(&vec![Page::rgb([1, 2, 3]); MAX_TIFF_PAGES + 1], CLASSIC);
    assert!(TiffDirectory::parse(&bytes, &Cancellation::default()).is_err());
    let bytes = fixture(&[Page::rgb([1, 2, 3])], CLASSIC);
    let cancel = Cancellation::default();
    let directory = TiffDirectory::parse(&bytes, &cancel).unwrap();
    cancel.cancel();
    assert!(matches!(
        TiffDirectory::parse(&bytes, &cancel),
        Err(ToolError::Cancelled)
    ));
    assert!(matches!(
        directory.selected_decoder(&bytes, &cancel),
        Err(ToolError::Cancelled)
    ));
}

#[test]
fn tiff_icc_limit_is_enforced_before_decoder_creation() {
    let mut page = Page::rgb([1, 2, 3]);
    page.icc = Some(vec![0; light_image_tool::pipeline::MAX_ICC_BYTES + 1]);
    let bytes = fixture(&[page], CLASSIC);
    let Err(ToolError::Invalid(reason)) = TiffDirectory::parse(&bytes, &Cancellation::default())
    else {
        panic!("oversized ICC accepted");
    };
    assert!(reason.contains("ICC"));
}

#[test]
fn tiff_icc_bytes_stay_bound_to_each_selected_page_for_byte_and_undefined_tags() {
    let profiles = [
        moxcms::ColorProfile::new_srgb().encode().unwrap(),
        moxcms::ColorProfile::new_display_p3().encode().unwrap(),
    ];
    for big in [false, true] {
        for be in [false, true] {
            let pages = profiles
                .iter()
                .map(|profile| {
                    let mut page = Page::rgb([10, 20, 30]);
                    page.icc = Some(profile.clone());
                    page
                })
                .collect::<Vec<_>>();
            let bytes = fixture(&pages, Encoding { big, be });
            let cancel = Cancellation::default();
            let mut directory = TiffDirectory::parse(&bytes, &cancel).unwrap();
            for (index, expected) in profiles.iter().enumerate() {
                directory.select(Some(index)).unwrap();
                let mut decoder = directory.selected_decoder(&bytes, &cancel).unwrap();
                assert_eq!(decoder.icc_profile().unwrap().as_ref(), Some(expected));
                assert_eq!(decoder.icc_profile().unwrap().as_ref(), Some(expected));
            }
        }
    }
    let mut page = Page::rgb([10, 20, 30]);
    page.icc = Some(profiles[0].clone());
    let mut bytes = fixture(&[page], CLASSIC);
    let row = first_tag(&bytes, 34675);
    bytes[row + 2..row + 4].copy_from_slice(&1u16.to_le_bytes());
    let cancel = Cancellation::default();
    let directory = TiffDirectory::parse(&bytes, &cancel).unwrap();
    let mut decoder = directory.selected_decoder(&bytes, &cancel).unwrap();
    assert_eq!(decoder.icc_profile().unwrap(), Some(profiles[0].clone()));
    cancel.cancel();
    assert!(decoder.icc_profile().is_err());
}

#[test]
fn tiff_exact_icc_limit_is_readable_and_invalid_profiles_remain_explicitly_unmanaged() {
    let mut page = Page::rgb([10, 20, 30]);
    page.icc = Some(vec![0; pipeline::MAX_ICC_BYTES]);
    let bytes = fixture(&[page], CLASSIC);
    let cancel = Cancellation::default();
    let directory = TiffDirectory::parse(&bytes, &cancel).unwrap();
    let mut decoder = directory.selected_decoder(&bytes, &cancel).unwrap();
    assert_eq!(
        decoder.icc_profile().unwrap().unwrap(),
        vec![0; pipeline::MAX_ICC_BYTES]
    );
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("invalid-icc.tiff");
    let mut page = Page::rgb([10, 20, 30]);
    page.icc = Some(b"invalid ICC profile".to_vec());
    let bytes = fixture(&[page], CLASSIC);
    fs::write(&path, &bytes).unwrap();
    let loaded = pipeline::load(&path, &Cancellation::default()).unwrap();
    assert_eq!(loaded.pixels.get_pixel(0, 0).0, [10, 20, 30, 255]);
    assert!(!loaded.color_managed);
    assert!(
        loaded
            .warnings
            .iter()
            .any(|warning| warning.starts_with("ICC"))
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn tiff_pipeline_default_and_explicit_pages_keep_pixels_and_metadata_in_sync() {
    for big in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("content-detected.png");
        let mut second = Page::rgb([0, 0, 0]);
        second.width = 2;
        second.orientation = 6;
        second.pixels = vec![40, 80, 120, 100, 140, 180];
        second.icc = Some(moxcms::ColorProfile::new_srgb().encode().unwrap());
        let bytes = fixture(
            &[Page::rgb([10, 20, 30]), second],
            Encoding { big, be: big },
        );
        fs::write(&path, &bytes).unwrap();
        let first = pipeline::load(&path, &Cancellation::default()).unwrap();
        assert_eq!(first.format, ImageFormat::Tiff);
        assert_eq!(first.path, path);
        assert_eq!(first.file_bytes, bytes.len() as u64);
        assert_eq!(first.source_sha256, format!("{:x}", Sha256::digest(&bytes)));
        assert_eq!(first.pixels.dimensions(), (1, 1));
        assert_eq!(first.pixels.get_pixel(0, 0).0, [10, 20, 30, 255]);
        assert_eq!(first.orientation, 1);
        assert!(!first.has_alpha);
        assert!(first.animation.is_none() && first.icon.is_none());
        let pages = first.tiff.as_ref().unwrap();
        assert_eq!(pages.selected_index, 0);
        assert_eq!(pages.entries.len(), 2);
        assert_eq!(pages.big_tiff, big);
        let selected = pipeline::load_tiff_page(&path, 1, &Cancellation::default()).unwrap();
        assert_eq!(selected.format, ImageFormat::Tiff);
        assert_eq!(selected.tiff.as_ref().unwrap().selected_index, 1);
        assert_eq!(selected.pixels.dimensions(), (1, 2));
        assert_eq!(selected.pixels.get_pixel(0, 0).0, [40, 80, 120, 255]);
        assert_eq!(selected.pixels.get_pixel(0, 1).0, [100, 140, 180, 255]);
        assert_eq!(selected.orientation, 6);
        assert!(selected.color_managed);
        assert!(selected.color_status.contains("ICC 已转换"));
        assert_eq!(selected.source_sha256, first.source_sha256);
        let page = &selected.tiff.as_ref().unwrap().entries[1];
        assert_eq!((page.width, page.height, page.bit_depth), (2, 1, 8));
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert!(pipeline::load_tiff_page(&path, 2, &Cancellation::default()).is_err());
    }
}

#[test]
fn tiff_pipeline_reload_preserves_page_or_falls_back_and_detects_replacement_formats() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("reload.tiff");
    fs::write(
        &path,
        fixture(
            &[
                Page::rgb([1, 2, 3]),
                Page::rgb([4, 5, 6]),
                Page::rgb([7, 8, 9]),
            ],
            CLASSIC,
        ),
    )
    .unwrap();
    let selected = pipeline::load_tiff_page(&path, 2, &Cancellation::default()).unwrap();
    assert_eq!(selected.tiff.as_ref().unwrap().selected_index, 2);
    assert_eq!(selected.pixels.get_pixel(0, 0).0, [7, 8, 9, 255]);
    fs::write(
        &path,
        fixture(
            &[
                Page::rgb([10, 20, 30]),
                Page::rgb([40, 50, 60]),
                Page::rgb([70, 80, 90]),
            ],
            CLASSIC,
        ),
    )
    .unwrap();
    let reloaded = pipeline::reload_tiff_page(&path, 2, &Cancellation::default()).unwrap();
    assert_eq!(reloaded.tiff.as_ref().unwrap().selected_index, 2);
    assert_eq!(reloaded.pixels.get_pixel(0, 0).0, [70, 80, 90, 255]);
    assert_ne!(selected.source_sha256, reloaded.source_sha256);
    fs::write(&path, fixture(&[Page::rgb([90, 80, 70])], CLASSIC)).unwrap();
    let shortened = pipeline::reload_tiff_page(&path, 2, &Cancellation::default()).unwrap();
    assert_eq!(shortened.tiff.as_ref().unwrap().selected_index, 0);
    assert_eq!(shortened.pixels.get_pixel(0, 0).0, [90, 80, 70, 255]);
    for format in [ImageFormat::Png, ImageFormat::Ico] {
        RgbaImage::from_pixel(2, 2, Rgba([50, 100, 150, 128]))
            .save_with_format(&path, format)
            .unwrap();
        let replacement = pipeline::reload_tiff_page(&path, 2, &Cancellation::default()).unwrap();
        assert_eq!(replacement.format, format);
        assert!(replacement.tiff.is_none());
        assert_eq!(replacement.icon.is_some(), format == ImageFormat::Ico);
        assert_eq!(replacement.pixels.dimensions(), (2, 2));
        assert_eq!(replacement.pixels.get_pixel(0, 0).0, [50, 100, 150, 128]);
        assert!(pipeline::load_tiff_page(&path, 0, &Cancellation::default()).is_err());
    }
}

#[test]
fn tiff_pipeline_thumbnail_uses_first_page_and_export_uses_selected_page_without_source_changes() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("pages.tif");
    let mut first = Page::rgb([200, 40, 60]);
    first.width = 2;
    first.pixels = vec![200, 40, 60, 200, 40, 60];
    let mut second = Page::rgb([0, 0, 0]);
    second.width = 2;
    second.channels = 4;
    second.extra = Some(2);
    second.pixels = vec![20, 80, 140, 64, 180, 120, 60, 192];
    let bytes = fixture(&[first, second], CLASSIC);
    let original_hash = Sha256::digest(&bytes);
    fs::write(&path, &bytes).unwrap();
    let thumbnail = pipeline::thumbnail(&path, 1, &Cancellation::default()).unwrap();
    assert_eq!(thumbnail.dimensions(), (1, 1));
    assert_eq!(thumbnail.get_pixel(0, 0).0, [200, 40, 60, 255]);
    let selected = pipeline::load_tiff_page(&path, 1, &Cancellation::default()).unwrap();
    assert!(selected.has_alpha && selected.color_managed);
    let output = directory.path().join("selected-page.png");
    export::save_new(
        &selected.pixels,
        &path,
        &ExportOptions {
            destination: output.clone(),
            format: ExportFormat::Png,
            quality: 95,
            matte: [255; 3],
        },
        &Cancellation::default(),
    )
    .unwrap();
    let exported = image::open(&output).unwrap().into_rgba8();
    assert_eq!(exported.dimensions(), (2, 1));
    assert_eq!(exported.get_pixel(0, 0).0, [20, 80, 140, 64]);
    assert_eq!(exported.get_pixel(1, 0).0, [180, 120, 60, 192]);
    let reloaded = pipeline::load(&output, &Cancellation::default()).unwrap();
    assert_eq!(reloaded.format, ImageFormat::Png);
    assert!(reloaded.tiff.is_none() && reloaded.animation.is_none());
    assert_eq!(Sha256::digest(fs::read(&path).unwrap()), original_hash);
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn tiff_pipeline_16_bit_grayscale_is_an_explicit_8_bit_viewing_copy() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("gray16.tif");
    let mut gray = Page::rgb([0, 0, 0]);
    gray.depth = 16;
    gray.channels = 1;
    gray.photometric = 1;
    gray.pixels = CLASSIC.short(0x8080);
    let bytes = fixture(&[gray], CLASSIC);
    fs::write(&path, &bytes).unwrap();
    let loaded = pipeline::load(&path, &Cancellation::default()).unwrap();
    assert_eq!(loaded.pixels.get_pixel(0, 0).0, [128, 128, 128, 255]);
    assert_eq!(loaded.tiff.as_ref().unwrap().entries[0].bit_depth, 16);
    assert!(
        loaded
            .warnings
            .iter()
            .any(|warning| warning.contains("8 位") && warning.contains("原始"))
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
}
