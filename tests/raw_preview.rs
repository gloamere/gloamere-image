use light_image_tool::{
    Cancellation, ToolError,
    raw_preview::{self, RawFormat},
};
use light_image_tool::{
    export::{self, ExportFormat, ExportOptions},
    pipeline,
};
use std::ops::Range;

#[derive(Clone, Copy)]
enum Endian {
    Little,
    Big,
}
impl Endian {
    fn u16(self, value: u16) -> [u8; 2] {
        match self {
            Self::Little => value.to_le_bytes(),
            Self::Big => value.to_be_bytes(),
        }
    }
    fn u32(self, value: u32) -> [u8; 4] {
        match self {
            Self::Little => value.to_le_bytes(),
            Self::Big => value.to_be_bytes(),
        }
    }
}
#[derive(Clone)]
struct Tag {
    id: u16,
    kind: u16,
    count: u32,
    data: Vec<u8>,
}
fn long(endian: Endian, id: u16, value: u32) -> Tag {
    Tag {
        id,
        kind: 4,
        count: 1,
        data: endian.u32(value).to_vec(),
    }
}
fn short(endian: Endian, id: u16, value: u16) -> Tag {
    Tag {
        id,
        kind: 3,
        count: 1,
        data: endian.u16(value).to_vec(),
    }
}
fn jpeg(width: u32, height: u32, color: [u8; 3]) -> Vec<u8> {
    let image = image::RgbImage::from_pixel(width, height, image::Rgb(color));
    let mut data = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, 90)
        .encode(
            image.as_raw(),
            width,
            height,
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
    data
}
struct Fixture {
    bytes: Vec<u8>,
    ifds: Vec<usize>,
    preview_ranges: Vec<Range<usize>>,
}
fn make_fixture(
    kind: RawFormat,
    endian: Endian,
    strip: bool,
    previews: &[(u32, u32, Option<u8>)],
) -> Fixture {
    fixture_with_metadata(kind, endian, strip, previews, &[])
}
fn fixture_with_metadata(
    kind: RawFormat,
    endian: Endian,
    strip: bool,
    previews: &[(u32, u32, Option<u8>)],
    metadata: &[Tag],
) -> Fixture {
    let mut root = vec![short(endian, 274, 6)];
    match kind {
        RawFormat::Dng => root.push(Tag {
            id: 50706,
            kind: 1,
            count: 4,
            data: vec![1, 4, 0, 0],
        }),
        RawFormat::Nef => root.push(Tag {
            id: 271,
            kind: 2,
            count: 18,
            data: b"NIKON CORPORATION\0".to_vec(),
        }),
        RawFormat::Arw => root.push(Tag {
            id: 271,
            kind: 2,
            count: 5,
            data: b"SONY\0".to_vec(),
        }),
        RawFormat::Cr2 => {}
    }
    let pointer_count = 1 + previews.len();
    root.push(Tag {
        id: 330,
        kind: 4,
        count: pointer_count as u32,
        data: vec![0; pointer_count * 4],
    });
    let mut sensor = vec![
        long(endian, 256, 6000),
        long(endian, 257, 4000),
        short(endian, 258, 14),
        short(endian, 262, 32803),
        short(endian, 277, 1),
    ];
    sensor.push(short(
        endian,
        259,
        match kind {
            RawFormat::Nef => 34713,
            RawFormat::Arw => 32767,
            _ => 1,
        },
    ));
    let mut tables = vec![root, sensor];
    for &(width, height, orientation) in previews {
        let mut tags = vec![
            long(endian, 256, width),
            long(endian, 257, height),
            short(endian, 262, 2),
            short(endian, 277, 3),
        ];
        tags.extend_from_slice(metadata);
        if let Some(value) = orientation {
            tags.push(short(endian, 274, u16::from(value)));
        }
        if strip {
            tags.extend([
                short(endian, 259, 6),
                long(endian, 273, 0),
                long(endian, 279, 0),
            ]);
        } else {
            tags.extend([long(endian, 513, 0), long(endian, 514, 0)]);
        }
        tables.push(tags);
    }
    for tags in &mut tables {
        tags.sort_by_key(|tag| tag.id);
    }
    let mut offset = if kind == RawFormat::Cr2 { 16usize } else { 8 };
    let mut ifds = Vec::new();
    for tags in &tables {
        ifds.push(offset);
        offset += 2 + tags.len() * 12 + 4;
    }
    let mut bytes = vec![0; offset];
    bytes[..2].copy_from_slice(match endian {
        Endian::Little => b"II",
        Endian::Big => b"MM",
    });
    bytes[2..4].copy_from_slice(&endian.u16(42));
    bytes[4..8].copy_from_slice(&endian.u32(ifds[0] as u32));
    if kind == RawFormat::Cr2 {
        bytes[8..12].copy_from_slice(b"CR\x02\0");
        bytes[12..16].copy_from_slice(&endian.u32(ifds[1] as u32));
    }
    let links = ifds[1..]
        .iter()
        .flat_map(|offset| endian.u32(*offset as u32))
        .collect::<Vec<_>>();
    tables[0].iter_mut().find(|tag| tag.id == 330).unwrap().data = links;
    let mut preview_ranges = Vec::new();
    for (index, &(width, height, _)) in previews.iter().enumerate() {
        let payload = jpeg(width, height, [20 + ((index % 7) as u8) * 30, 60, 110]);
        let range = bytes.len()..bytes.len() + payload.len();
        bytes.extend_from_slice(&payload);
        let start = if strip { 273 } else { 513 };
        let length = if strip { 279 } else { 514 };
        tables[index + 2]
            .iter_mut()
            .find(|tag| tag.id == start)
            .unwrap()
            .data = endian.u32(range.start as u32).to_vec();
        tables[index + 2]
            .iter_mut()
            .find(|tag| tag.id == length)
            .unwrap()
            .data = endian.u32(range.len() as u32).to_vec();
        preview_ranges.push(range);
    }
    for (index, tags) in tables.iter().enumerate() {
        let offset = ifds[index];
        bytes[offset..offset + 2].copy_from_slice(&endian.u16(tags.len() as u16));
        for (row, tag) in tags.iter().enumerate() {
            let begin = offset + 2 + row * 12;
            bytes[begin..begin + 2].copy_from_slice(&endian.u16(tag.id));
            bytes[begin + 2..begin + 4].copy_from_slice(&endian.u16(tag.kind));
            bytes[begin + 4..begin + 8].copy_from_slice(&endian.u32(tag.count));
            if tag.data.len() <= 4 {
                bytes[begin + 8..begin + 8 + tag.data.len()].copy_from_slice(&tag.data);
            } else {
                let value_offset = bytes.len();
                bytes.extend_from_slice(&tag.data);
                bytes[begin + 8..begin + 12].copy_from_slice(&endian.u32(value_offset as u32));
            }
        }
    }
    Fixture {
        bytes,
        ifds,
        preview_ranges,
    }
}
fn row(bytes: &[u8], ifd: usize, endian: Endian, tag: u16) -> usize {
    let count = match endian {
        Endian::Little => u16::from_le_bytes(bytes[ifd..ifd + 2].try_into().unwrap()),
        Endian::Big => u16::from_be_bytes(bytes[ifd..ifd + 2].try_into().unwrap()),
    };
    (0..usize::from(count))
        .map(|i| ifd + 2 + i * 12)
        .find(|&offset| bytes[offset..offset + 2] == endian.u16(tag))
        .unwrap()
}

fn jpeg_orientation_fixture(endian: Endian, strip: bool, orientation: Option<u16>) -> Fixture {
    use image::ImageEncoder;
    let mut fixture = make_fixture(RawFormat::Dng, endian, strip, &[(8, 5, None)]);
    let pixels = image::RgbImage::from_fn(8, 5, |x, y| {
        image::Rgb([(x * 29) as u8, (y * 47) as u8, (x * 13 + y * 17) as u8])
    });
    let mut jpeg = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90);
    if let Some(orientation) = orientation {
        let mut exif = b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
        exif.extend_from_slice(&orientation.to_le_bytes());
        exif.extend_from_slice(&[0; 6]);
        encoder.set_exif_metadata(exif).unwrap();
    }
    encoder
        .write_image(pixels.as_raw(), 8, 5, image::ExtendedColorType::Rgb8)
        .unwrap();
    let range = fixture.bytes.len()..fixture.bytes.len() + jpeg.len();
    fixture.bytes.extend_from_slice(&jpeg);
    for (tag, value) in [
        (if strip { 273 } else { 513 }, range.start),
        (if strip { 279 } else { 514 }, range.len()),
    ] {
        let offset = row(&fixture.bytes, fixture.ifds[2], endian, tag);
        fixture.bytes[offset + 8..offset + 12].copy_from_slice(&endian.u32(value as u32));
    }
    fixture.preview_ranges[0] = range;
    fixture
}

#[test]
fn four_raw_families_in_both_byte_orders_use_only_directory_bound_jpegs() {
    for kind in [
        RawFormat::Dng,
        RawFormat::Nef,
        RawFormat::Arw,
        RawFormat::Cr2,
    ] {
        for endian in [Endian::Little, Endian::Big] {
            let fixture = make_fixture(kind, endian, false, &[(4, 3, None), (12, 8, Some(3))]);
            let original = fixture.bytes.clone();
            let info = raw_preview::inspect(&fixture.bytes, &Cancellation::default())
                .unwrap()
                .unwrap();
            assert_eq!(info.format, kind);
            assert_eq!(info.raw_dimensions, Some((6000, 4000)));
            assert_eq!(info.orientation, 6);
            let preview = info.preview.unwrap();
            assert_eq!(preview.dimensions, (12, 8));
            assert_eq!(preview.orientation, 3);
            assert_eq!(preview.range, fixture.preview_ranges[1]);
            let decoded = image::load_from_memory_with_format(
                &fixture.bytes[preview.range],
                image::ImageFormat::Jpeg,
            )
            .unwrap();
            assert_eq!((decoded.width(), decoded.height()), (12, 8));
            assert_eq!(fixture.bytes, original);
        }
    }
}

#[test]
fn raw_preview_strips_support_complete_jpeg_and_inherit_container_orientation() {
    for kind in [
        RawFormat::Dng,
        RawFormat::Nef,
        RawFormat::Arw,
        RawFormat::Cr2,
    ] {
        let fixture = make_fixture(kind, Endian::Little, true, &[(7, 5, None)]);
        let info = raw_preview::inspect(&fixture.bytes, &Cancellation::default())
            .unwrap()
            .unwrap();
        let preview = info.preview.unwrap();
        assert_eq!(preview.range, fixture.preview_ranges[0]);
        assert_eq!(preview.dimensions, (7, 5));
        assert_eq!(preview.orientation, 6);
    }
}

#[test]
fn raw_without_preview_is_identified_without_claiming_sensor_decode() {
    for kind in [
        RawFormat::Dng,
        RawFormat::Nef,
        RawFormat::Arw,
        RawFormat::Cr2,
    ] {
        let mut fixture = make_fixture(kind, Endian::Little, false, &[]);
        // Unreferenced JPEG bytes must never turn sensor data into a claimed preview.
        fixture.bytes.extend_from_slice(&jpeg(64, 32, [1, 2, 3]));
        let info = raw_preview::inspect(&fixture.bytes, &Cancellation::default())
            .unwrap()
            .unwrap();
        assert_eq!(info.format, kind);
        assert_eq!(info.raw_dimensions, Some((6000, 4000)));
        assert!(info.preview.is_none());
    }
}

#[test]
fn filename_free_probe_does_not_misclassify_jpeg_cr3_or_rendered_tiff() {
    assert!(
        raw_preview::inspect(&jpeg(3, 2, [1, 2, 3]), &Cancellation::default())
            .unwrap()
            .is_none()
    );
    assert!(
        raw_preview::inspect(b"\0\0\0\x18ftypcrx \0\0\0\0crx ", &Cancellation::default())
            .unwrap()
            .is_none()
    );
    for kind in [RawFormat::Nef, RawFormat::Arw] {
        let mut fixture = make_fixture(kind, Endian::Little, false, &[(4, 3, None)]);
        let photo = row(&fixture.bytes, fixture.ifds[1], Endian::Little, 262);
        fixture.bytes[photo + 8..photo + 10].copy_from_slice(&2u16.to_le_bytes());
        let compression = row(&fixture.bytes, fixture.ifds[1], Endian::Little, 259);
        fixture.bytes[compression + 8..compression + 10].copy_from_slice(&1u16.to_le_bytes());
        assert!(
            raw_preview::inspect(&fixture.bytes, &Cancellation::default())
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn jpeg_dimensions_override_untrusted_preview_ifd_dimensions() {
    let mut fixture = make_fixture(RawFormat::Dng, Endian::Little, false, &[(8, 5, None)]);
    let width = row(&fixture.bytes, fixture.ifds[2], Endian::Little, 256);
    fixture.bytes[width + 8..width + 12].copy_from_slice(&50_000u32.to_le_bytes());
    let preview = raw_preview::inspect(&fixture.bytes, &Cancellation::default())
        .unwrap()
        .unwrap()
        .preview
        .unwrap();
    assert_eq!(preview.dimensions, (8, 5));
}

#[test]
fn raw_preview_rejects_truncated_and_out_of_range_directory_bindings() {
    for tag in [513, 514] {
        let mut fixture = make_fixture(RawFormat::Dng, Endian::Little, false, &[(8, 5, None)]);
        let field = row(&fixture.bytes, fixture.ifds[2], Endian::Little, tag);
        fixture.bytes[field + 8..field + 12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(raw_preview::inspect(&fixture.bytes, &Cancellation::default()).is_err());
    }
    let mut fixture = make_fixture(RawFormat::Dng, Endian::Little, false, &[(8, 5, None)]);
    let payload = fixture.preview_ranges[0].clone();
    fixture.bytes[payload.start] = 0;
    assert!(raw_preview::inspect(&fixture.bytes, &Cancellation::default()).is_err());
}

#[test]
fn raw_preview_rejects_cycles_duplicate_fields_and_invalid_orientation() {
    let mut fixture = make_fixture(RawFormat::Dng, Endian::Little, false, &[(8, 5, None)]);
    let parent = row(&fixture.bytes, fixture.ifds[0], Endian::Little, 330);
    let location =
        u32::from_le_bytes(fixture.bytes[parent + 8..parent + 12].try_into().unwrap()) as usize;
    fixture.bytes[location..location + 4].copy_from_slice(&(fixture.ifds[0] as u32).to_le_bytes());
    assert!(raw_preview::inspect(&fixture.bytes, &Cancellation::default()).is_err());
    let mut fixture = make_fixture(RawFormat::Dng, Endian::Little, false, &[(8, 5, None)]);
    let field = row(&fixture.bytes, fixture.ifds[2], Endian::Little, 514);
    fixture.bytes[field..field + 2].copy_from_slice(&513u16.to_le_bytes());
    assert!(raw_preview::inspect(&fixture.bytes, &Cancellation::default()).is_err());
    let mut fixture = make_fixture(RawFormat::Dng, Endian::Little, false, &[(8, 5, None)]);
    let field = row(&fixture.bytes, fixture.ifds[0], Endian::Little, 274);
    fixture.bytes[field + 8..field + 10].copy_from_slice(&9u16.to_le_bytes());
    assert!(raw_preview::inspect(&fixture.bytes, &Cancellation::default()).is_err());
}

#[test]
fn raw_sensor_lossless_jpeg_is_never_treated_as_a_rendered_preview() {
    let mut fixture = make_fixture(RawFormat::Dng, Endian::Little, true, &[(8, 5, None)]);
    let photo = row(&fixture.bytes, fixture.ifds[2], Endian::Little, 262);
    fixture.bytes[photo + 8..photo + 10].copy_from_slice(&32803u16.to_le_bytes());
    let info = raw_preview::inspect(&fixture.bytes, &Cancellation::default())
        .unwrap()
        .unwrap();
    assert!(info.preview.is_none());
}

#[test]
fn raw_unsupported_jpeg_depth_and_old_table_dependent_strips_are_explicitly_unavailable() {
    let mut fixture = make_fixture(RawFormat::Dng, Endian::Little, false, &[(8, 5, None)]);
    let image = fixture.preview_ranges[0].clone();
    let sof = fixture.bytes[image.clone()]
        .windows(2)
        .position(|bytes| bytes == [0xff, 0xc0])
        .unwrap()
        + image.start;
    fixture.bytes[sof + 4] = 12;
    assert!(
        raw_preview::inspect(&fixture.bytes, &Cancellation::default())
            .unwrap()
            .unwrap()
            .preview
            .is_none()
    );
    let mut fixture = make_fixture(RawFormat::Dng, Endian::Little, true, &[(8, 5, None)]);
    let start = fixture.preview_ranges[0].start;
    fixture.bytes[start] = 0;
    assert!(
        raw_preview::inspect(&fixture.bytes, &Cancellation::default())
            .unwrap()
            .unwrap()
            .preview
            .is_none()
    );
}

#[test]
fn raw_probe_is_cancellable_and_does_not_depend_on_the_file_suffix() {
    let fixture = make_fixture(RawFormat::Dng, Endian::Little, false, &[(8, 5, None)]);
    let cancel = Cancellation::default();
    cancel.cancel();
    assert!(matches!(
        raw_preview::inspect(&fixture.bytes, &cancel),
        Err(ToolError::Cancelled)
    ));
    assert_eq!(
        raw_preview::SUPPORTED_EXTENSIONS,
        ["dng", "nef", "arw", "cr2"]
    );
}

#[test]
fn raw_preview_preserves_the_selected_ifd_icc_and_explicit_color_space() {
    for endian in [Endian::Little, Endian::Big] {
        for color_space in [0, 1, 2, 3, 4, 99] {
            let icc = moxcms::ColorProfile::new_adobe_rgb().encode().unwrap();
            let fixture = fixture_with_metadata(
                RawFormat::Dng,
                endian,
                false,
                &[(5, 3, None)],
                &[
                    long(endian, 50970, color_space),
                    Tag {
                        id: 34675,
                        kind: 7,
                        count: icc.len() as u32,
                        data: icc.clone(),
                    },
                ],
            );
            let preview = raw_preview::inspect(&fixture.bytes, &Cancellation::default())
                .unwrap()
                .unwrap()
                .preview
                .unwrap();
            assert_eq!(preview.color_space, Some(color_space));
            assert_eq!(&fixture.bytes[preview.icc_range.unwrap()], icc.as_slice());
        }
    }
}

#[test]
fn raw_preview_icc_is_bounded_before_the_jpeg_decoder() {
    let profile = vec![0u8; 4 * 1024 * 1024 + 1];
    let fixture = fixture_with_metadata(
        RawFormat::Dng,
        Endian::Little,
        false,
        &[(5, 3, None)],
        &[Tag {
            id: 34675,
            kind: 7,
            count: profile.len() as u32,
            data: profile,
        }],
    );
    assert!(
        raw_preview::inspect(&fixture.bytes, &Cancellation::default())
            .err()
            .unwrap()
            .to_string()
            .contains("4 MiB")
    );
}

#[test]
fn raw_preview_uses_the_largest_admissible_jpeg_and_reports_no_usable_size() {
    for also_small in [false, true] {
        let sizes = if also_small {
            vec![(5, 3, None), (12, 8, None)]
        } else {
            vec![(12, 8, None)]
        };
        let mut fixture = make_fixture(RawFormat::Dng, Endian::Little, false, &sizes);
        let payload = fixture.preview_ranges.last().unwrap().clone();
        let sof = fixture.bytes[payload.clone()]
            .windows(2)
            .position(|bytes| bytes == [0xff, 0xc0])
            .unwrap()
            + payload.start;
        fixture.bytes[sof + 5..sof + 7].copy_from_slice(&6000u16.to_be_bytes());
        fixture.bytes[sof + 7..sof + 9].copy_from_slice(&6000u16.to_be_bytes());
        let result = raw_preview::inspect(&fixture.bytes, &Cancellation::default());
        if also_small {
            assert_eq!(result.unwrap().unwrap().preview.unwrap().dimensions, (5, 3));
        } else {
            assert!(result.err().unwrap().to_string().contains("1600 万像素"));
        }
    }
}

#[test]
fn raw_preview_limits_the_number_of_directory_referenced_images() {
    let fixture = make_fixture(
        RawFormat::Dng,
        Endian::Little,
        false,
        &vec![(2, 1, None); 65],
    );
    assert!(
        raw_preview::inspect(&fixture.bytes, &Cancellation::default())
            .err()
            .unwrap()
            .to_string()
            .contains("64")
    );
}

#[test]
fn raw_preview_limits_recursive_directory_graphs_without_decoding_samples() {
    let mut fixture = make_fixture(RawFormat::Dng, Endian::Little, false, &[]);
    let count = u16::from_le_bytes(
        fixture.bytes[fixture.ifds[1]..fixture.ifds[1] + 2]
            .try_into()
            .unwrap(),
    ) as usize;
    let next = fixture.ifds[1] + 2 + count * 12;
    let mut previous_pointer = next;
    for _ in 0..129 {
        let start = fixture.bytes.len();
        fixture.bytes[previous_pointer..previous_pointer + 4]
            .copy_from_slice(&(start as u32).to_le_bytes());
        fixture.bytes.extend_from_slice(&1u16.to_le_bytes());
        fixture.bytes.extend_from_slice(&256u16.to_le_bytes());
        fixture.bytes.extend_from_slice(&4u16.to_le_bytes());
        fixture.bytes.extend_from_slice(&1u32.to_le_bytes());
        fixture.bytes.extend_from_slice(&1u32.to_le_bytes());
        previous_pointer = fixture.bytes.len();
        fixture.bytes.extend_from_slice(&0u32.to_le_bytes());
    }
    assert!(
        raw_preview::inspect(&fixture.bytes, &Cancellation::default())
            .err()
            .unwrap()
            .to_string()
            .contains("128")
    );
}

#[test]
fn raw_preview_rejects_malformed_dng_identity_and_truncated_headers_without_panics() {
    let mut fixture = make_fixture(RawFormat::Dng, Endian::Little, false, &[(8, 5, None)]);
    let field = row(&fixture.bytes, fixture.ifds[0], Endian::Little, 50706);
    fixture.bytes[field + 8] = 0;
    assert!(
        raw_preview::inspect(&fixture.bytes, &Cancellation::default())
            .err()
            .unwrap()
            .to_string()
            .contains("DNGVersion")
    );
    let fixture = make_fixture(RawFormat::Dng, Endian::Little, false, &[(8, 5, None)]);
    for length in (0..fixture.bytes.len()).step_by(7) {
        let result = std::panic::catch_unwind(|| {
            raw_preview::inspect(&fixture.bytes[..length], &Cancellation::default())
        });
        assert!(result.is_ok(), "truncation at {length}");
    }
}

#[test]
fn raw_pipeline_keeps_raw_identity_and_rotates_only_the_selected_preview() {
    use sha2::{Digest, Sha256};
    for kind in [
        RawFormat::Dng,
        RawFormat::Nef,
        RawFormat::Arw,
        RawFormat::Cr2,
    ] {
        let fixture = make_fixture(
            kind,
            Endian::Little,
            false,
            &[(8, 5, None), (12, 9, Some(1))],
        );
        let directory = tempfile::tempdir().unwrap();
        // Recognition follows content even when the file has an unrelated image extension.
        let path = directory.path().join("camera.png");
        std::fs::write(&path, &fixture.bytes).unwrap();
        let loaded = pipeline::load(&path, &Cancellation::default()).unwrap();
        assert_eq!(loaded.format, pipeline::InputFormat::Raw(kind));
        assert_eq!(loaded.pixels.dimensions(), (12, 9));
        assert_eq!(
            loaded
                .raw
                .as_ref()
                .unwrap()
                .preview
                .as_ref()
                .unwrap()
                .dimensions,
            (12, 9)
        );
        assert!(loaded.raw.as_ref().unwrap().raw_dimensions.is_some());
        assert!(loaded.tiff.is_none());
        assert_eq!(loaded.file_bytes, fixture.bytes.len() as u64);
        assert_eq!(
            loaded.source_sha256,
            format!("{:x}", Sha256::digest(&fixture.bytes))
        );
        assert!(
            loaded
                .warnings
                .iter()
                .any(|warning| warning.contains("原片未解码"))
        );
        let preview = pipeline::thumbnail(&path, 256, &Cancellation::default()).unwrap();
        assert_eq!(preview.as_raw(), loaded.pixels.as_raw());
    }
}

#[test]
fn raw_pipeline_normalizes_container_orientation_once_and_exports_preview_only() {
    let fixture = make_fixture(RawFormat::Dng, Endian::Big, true, &[(8, 5, None)]);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("camera.dng");
    std::fs::write(&path, &fixture.bytes).unwrap();
    let loaded = pipeline::load(&path, &Cancellation::default()).unwrap();
    assert_eq!(loaded.orientation, 6);
    assert_eq!(loaded.pixels.dimensions(), (5, 8));
    assert_eq!(
        pipeline::thumbnail(&path, 256, &Cancellation::default())
            .unwrap()
            .dimensions(),
        (5, 8)
    );
    let output = directory.path().join("camera-preview.png");
    export::save_new(
        &loaded.pixels,
        &path,
        &ExportOptions {
            destination: output.clone(),
            format: ExportFormat::Png,
            quality: 90,
            matte: [255; 3],
        },
        &Cancellation::default(),
    )
    .unwrap();
    let copy = pipeline::load(&output, &Cancellation::default()).unwrap();
    assert_eq!(copy.pixels.as_raw(), loaded.pixels.as_raw());
    assert!(copy.raw.is_none());
    assert_eq!(std::fs::read(&path).unwrap(), fixture.bytes);
}

#[test]
fn raw_jpeg_explicit_orientation_takes_priority_in_viewer_and_thumbnail() {
    for (endian, strip) in [(Endian::Little, false), (Endian::Big, true)] {
        for orientation in [1, 3, 6, 8] {
            let fixture = jpeg_orientation_fixture(endian, strip, Some(orientation));
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("camera.dng");
            let jpeg_path = directory.path().join("embedded.jpg");
            std::fs::write(&path, &fixture.bytes).unwrap();
            std::fs::write(
                &jpeg_path,
                &fixture.bytes[fixture.preview_ranges[0].clone()],
            )
            .unwrap();
            let loaded = pipeline::load(&path, &Cancellation::default()).unwrap();
            let jpeg = pipeline::load(&jpeg_path, &Cancellation::default()).unwrap();
            assert_eq!(loaded.raw.as_ref().unwrap().orientation, 6);
            assert_eq!(loaded.orientation, orientation as u8);
            assert_eq!(
                loaded.pixels.dimensions(),
                if orientation >= 5 { (5, 8) } else { (8, 5) },
                "JPEG EXIF={orientation}, RAW=6"
            );
            assert_eq!(loaded.pixels.as_raw(), jpeg.pixels.as_raw());
            assert_eq!(
                pipeline::thumbnail(&path, 256, &Cancellation::default()).unwrap(),
                pipeline::thumbnail(&jpeg_path, 256, &Cancellation::default()).unwrap(),
                "thumbnail JPEG EXIF={orientation}, RAW=6"
            );
        }
    }
}

#[test]
fn raw_missing_or_invalid_jpeg_orientation_falls_back_to_container() {
    for (endian, strip) in [(Endian::Little, false), (Endian::Big, true)] {
        for orientation in [None, Some(0), Some(9)] {
            let fixture = jpeg_orientation_fixture(endian, strip, orientation);
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("camera.dng");
            let jpeg_path = directory.path().join("embedded.jpg");
            std::fs::write(&path, &fixture.bytes).unwrap();
            std::fs::write(
                &jpeg_path,
                &fixture.bytes[fixture.preview_ranges[0].clone()],
            )
            .unwrap();
            let loaded = pipeline::load(&path, &Cancellation::default()).unwrap();
            let jpeg = pipeline::load(&jpeg_path, &Cancellation::default()).unwrap();
            assert_eq!(loaded.orientation, 6);
            assert_eq!(loaded.pixels.dimensions(), (5, 8));
            assert_eq!(
                loaded.pixels.as_raw(),
                image::imageops::rotate90(&**jpeg.pixels).as_raw(),
                "JPEG EXIF={orientation:?}, RAW=6"
            );
            assert_eq!(
                pipeline::thumbnail(&path, 256, &Cancellation::default()).unwrap(),
                image::imageops::rotate90(
                    &pipeline::thumbnail(&jpeg_path, 256, &Cancellation::default()).unwrap()
                ),
                "thumbnail JPEG EXIF={orientation:?}, RAW=6"
            );
        }
    }
}

#[test]
fn raw_pipeline_applies_declared_preview_color_and_rejects_unknown_color_claims() {
    for (color_space, managed) in [(2, true), (3, true), (4, true), (0, false), (9, false)] {
        let fixture = fixture_with_metadata(
            RawFormat::Dng,
            Endian::Little,
            false,
            &[(8, 5, None)],
            &[long(Endian::Little, 50970, color_space)],
        );
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("camera.dng");
        std::fs::write(&path, &fixture.bytes).unwrap();
        let loaded = pipeline::load(&path, &Cancellation::default()).unwrap();
        assert_eq!(
            loaded.color_managed, managed,
            "color space {color_space}: {}",
            loaded.color_status
        );
        if managed {
            assert!(loaded.color_status.contains("ICC 已转换"));
        }
        assert_eq!(
            pipeline::thumbnail(&path, 256, &Cancellation::default())
                .unwrap()
                .as_raw(),
            loaded.pixels.as_raw()
        );
    }
}

#[test]
fn raw_pipeline_reports_missing_preview_and_never_mislabels_an_ordinary_tiff() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("camera.dng");
    let fixture = make_fixture(RawFormat::Dng, Endian::Little, false, &[]);
    std::fs::write(&path, &fixture.bytes).unwrap();
    let error = pipeline::load(&path, &Cancellation::default())
        .err()
        .unwrap()
        .to_string();
    assert!(
        error.contains("内嵌 JPEG 预览") && error.contains("不解码原片"),
        "{error}"
    );
    image::RgbImage::from_pixel(2, 3, image::Rgb([20, 40, 60]))
        .save_with_format(&path, image::ImageFormat::Tiff)
        .unwrap();
    let error = pipeline::load(&path, &Cancellation::default())
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("未识别到受支持的 RAW"), "{error}");
}
