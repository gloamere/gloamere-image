use light_image_tool::{
    Cancellation, ToolError,
    modern_formats::{self, ModernFormat},
};

fn atom(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut bytes = ((data.len() + 8) as u32).to_be_bytes().to_vec();
    bytes.extend_from_slice(kind);
    bytes.extend_from_slice(data);
    bytes
}
fn fixture(brand: &[u8; 4], width: u32, height: u32, depth: u8, transfer: u16) -> Vec<u8> {
    let mut ftyp = brand.to_vec();
    ftyp.extend([0; 4]);
    ftyp.extend_from_slice(brand);
    ftyp.extend_from_slice(b"mif1");
    let mut bytes = atom(b"ftyp", &ftyp);
    let mut dimensions = vec![0; 4];
    dimensions.extend(width.to_be_bytes());
    dimensions.extend(height.to_be_bytes());
    let mut properties = atom(b"ispe", &dimensions);
    properties.extend(atom(b"pixi", &[0, 0, 0, 0, 3, depth, depth, depth]));
    let mut nclx = b"nclx".to_vec();
    nclx.extend(1u16.to_be_bytes());
    nclx.extend(transfer.to_be_bytes());
    nclx.extend(6u16.to_be_bytes());
    nclx.push(0x80);
    properties.extend(atom(b"colr", &nclx));
    let mut meta = vec![0; 4];
    meta.extend(atom(b"iprp", &atom(b"ipco", &properties)));
    bytes.extend(atom(b"meta", &meta));
    bytes.extend(atom(b"mdat", &[1]));
    bytes
}

#[test]
fn modern_formats_are_detected_by_content_and_keep_sample_depth() {
    for (brand, expected) in [
        (b"avif", ModernFormat::Avif),
        (b"heic", ModernFormat::Heif),
        (b"mif1", ModernFormat::Heif),
    ] {
        let bytes = fixture(brand, 40, 20, 10, 13);
        assert!(modern_formats::matches_signature(&bytes));
        let info = modern_formats::inspect(&bytes, &Cancellation::default())
            .unwrap()
            .unwrap();
        assert_eq!(info.format, expected);
        assert_eq!((info.width, info.height, info.bit_depth), (40, 20, 10));
    }
    assert!(!modern_formats::matches_signature(b"not a HEIF file"));
    assert!(
        modern_formats::inspect(b"\x89PNG\r\n\x1a\n", &Cancellation::default())
            .unwrap()
            .is_none()
    );
}

#[test]
fn modern_animation_sequences_are_rejected_instead_of_flattened() {
    for brand in [b"avis", b"msf1", b"hevc", b"hevx"] {
        let bytes = fixture(brand, 2, 2, 8, 13);
        assert!(modern_formats::inspect(&bytes, &Cancellation::default()).is_err());
    }
    let mut hidden_sequence = fixture(b"avif", 2, 2, 8, 13);
    hidden_sequence.extend(atom(b"moov", &[]));
    assert!(modern_formats::inspect(&hidden_sequence, &Cancellation::default()).is_err());
}

#[test]
fn modern_hdr_is_explicitly_rejected_before_starting_a_codec() {
    for transfer in [16, 18] {
        for brand in [b"avif", b"heic"] {
            let error = modern_formats::inspect(
                &fixture(brand, 2, 2, 10, transfer),
                &Cancellation::default(),
            )
            .unwrap_err();
            assert!(error.to_string().contains("HDR PQ/HLG"));
        }
    }
}

#[test]
fn modern_metadata_dimensions_offsets_depth_and_cancellation_are_bounded() {
    for (width, height) in [(0, 1), (1, 0), (32769, 1), (4001, 4000)] {
        assert!(
            modern_formats::inspect(
                &fixture(b"avif", width, height, 8, 13),
                &Cancellation::default()
            )
            .is_err()
        );
    }
    for depth in [0, 1, 7, 9, 32] {
        assert!(
            modern_formats::inspect(&fixture(b"heic", 2, 2, depth, 13), &Cancellation::default())
                .is_err()
        );
    }
    let mut bytes = fixture(b"avif", 2, 2, 8, 13);
    bytes.truncate(bytes.len() - 1);
    assert!(modern_formats::inspect(&bytes, &Cancellation::default()).is_err());
    let cancelled = Cancellation::default();
    cancelled.cancel();
    assert!(matches!(
        modern_formats::inspect(&fixture(b"heic", 2, 2, 8, 13), &cancelled),
        Err(ToolError::Cancelled)
    ));
}

#[test]
#[cfg(windows)]
fn pinned_modern_codecs_decode_real_pixels_profiles_orientation_and_alpha() {
    use light_image_tool::pipeline;
    use sha2::{Digest, Sha256};
    use std::path::Path;
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/modern");
    for (name, dimensions, expected, alpha) in [
        (
            "opaque.avif",
            (64, 48),
            "67e70b05d4d44009a423e01338fafc3c9a32b4288620495de2ce2a7a7a88fc65",
            false,
        ),
        (
            "alpha.avif",
            (64, 48),
            "c915bf5894ffcc096cd7112d007efdaddf6e6b42b1f12da8d7e5520d9b277ce9",
            true,
        ),
        (
            "orientation.avif",
            (48, 64),
            "f06ebc7d162048b00b25715782f231c01134464f7ea53a3418cece53be52232e",
            false,
        ),
        (
            "own.heic",
            (64, 48),
            "8aaf68e5dec79145a0d0674214c0289d6e53992c2ffb55e3b5755a1bb9acfeef",
            false,
        ),
    ] {
        let source = directory.join(name);
        let before = std::fs::read(&source).unwrap();
        let loaded = pipeline::load(&source, &Cancellation::default()).unwrap();
        assert_eq!(loaded.pixels.dimensions(), dimensions, "{name}");
        assert_eq!(loaded.has_alpha, alpha, "{name}");
        assert!(loaded.color_managed, "{name}: {:?}", loaded.warnings);
        assert_eq!(
            format!("{:x}", Sha256::digest(loaded.pixels.as_raw())),
            expected,
            "{name}"
        );
        assert_eq!(std::fs::read(source).unwrap(), before);
        let preview =
            pipeline::thumbnail(&directory.join(name), 64, &Cancellation::default()).unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(preview.as_raw())),
            expected,
            "preview {name}"
        );
        if name == "own.heic" {
            assert!(
                loaded
                    .warnings
                    .iter()
                    .any(|message| message.contains("8 位"))
            );
        }
    }
    let animated = modern_formats::inspect(
        &std::fs::read(directory.join("sequence.avif")).unwrap(),
        &Cancellation::default(),
    );
    assert!(animated.is_err());
}

#[test]
#[cfg(windows)]
fn gray_icc_avif_viewer_and_thumbnail_apply_the_same_real_profile() {
    use light_image_tool::pipeline;
    use sha2::{Digest, Sha256};
    use std::path::Path;
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/modern/gray-icc.avif");
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(&bytes)),
        "8bcee4bd11eafa1c777a8d831f4c8b0f2f349ee666e74d978ca115f5f9bec1b8"
    );
    let decoded = modern_formats::decode(&bytes, &Cancellation::default()).unwrap();
    let icc = decoded.icc.as_ref().unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(icc)),
        "5fb846142f6a0d8998120b8c2e2bc1735f8736234309be270ece13ce49c6d0b3"
    );
    assert_eq!(
        moxcms::ColorProfile::new_from_slice(icc)
            .unwrap()
            .color_space,
        moxcms::DataColorSpace::Gray
    );
    assert_eq!(decoded.image.get_pixel(0, 0).0, [24, 24, 24, 255]);
    let uncalibrated = decoded.image.clone();
    drop(decoded);
    let loaded = pipeline::load(&path, &Cancellation::default()).unwrap();
    assert!(loaded.color_managed);
    assert_eq!(loaded.color_status, "ICC 已转换为 sRGB");
    assert_ne!(loaded.pixels.as_raw(), uncalibrated.as_raw());
    // Independent LittleCMS 2 conversion maps this gamma-1.8 sample to 32.
    // Allow one unit for the two color engines' integer rounding.
    for channel in &loaded.pixels.get_pixel(0, 0).0[..3] {
        assert!((i16::from(*channel) - 32).abs() <= 1);
    }
    assert_eq!(loaded.pixels.get_pixel(0, 0)[3], 255);
    let thumbnail = pipeline::thumbnail(&path, 64, &Cancellation::default()).unwrap();
    assert_eq!(thumbnail.dimensions(), loaded.pixels.dimensions());
    assert_eq!(thumbnail.as_raw(), loaded.pixels.as_raw());
    assert_eq!(std::fs::read(path).unwrap(), bytes);
}
