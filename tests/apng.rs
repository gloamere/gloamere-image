use flate2::{Compression, write::ZlibEncoder};
use light_image_tool::{
    Cancellation, ToolError,
    animation::{self, LoopPolicy},
    pipeline,
};
use std::{fs, io::Write, sync::Arc, time::Duration};

const R: [u8; 4] = [255, 0, 0, 255];
const G: [u8; 4] = [0, 255, 0, 255];
const B: [u8; 4] = [0, 0, 255, 255];
const T: [u8; 4] = [0; 4];

#[derive(Clone)]
struct Frame {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    raw: Vec<u8>,
    delay: (u16, u16),
    dispose: u8,
    blend: u8,
}
fn frame(x: u32, colors: &[[u8; 4]], dispose: u8, blend: u8) -> Frame {
    Frame {
        x,
        y: 0,
        width: colors.len() as u32,
        height: 1,
        raw: colors.concat(),
        delay: (3, 100),
        dispose,
        blend,
    }
}
fn chunk(output: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    output.extend_from_slice(&(data.len() as u32).to_be_bytes());
    output.extend_from_slice(kind);
    output.extend_from_slice(data);
    let mut crc = crc32fast::Hasher::new();
    crc.update(kind);
    crc.update(data);
    output.extend_from_slice(&crc.finalize().to_be_bytes());
}
fn compressed(raw: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(raw).unwrap();
    encoder.finish().unwrap()
}
fn image_data(frame: &Frame, sample_bytes: usize, interlaced: bool) -> Vec<u8> {
    let mut raw = Vec::new();
    let passes: &[(u32, u32, u32, u32)] = if interlaced {
        &[
            (0, 0, 8, 8),
            (4, 0, 8, 8),
            (0, 4, 4, 8),
            (2, 0, 4, 4),
            (0, 2, 2, 4),
            (1, 0, 2, 2),
            (0, 1, 1, 2),
        ]
    } else {
        &[(0, 0, 1, 1)]
    };
    for &(start_x, start_y, dx, dy) in passes {
        if start_x >= frame.width || start_y >= frame.height {
            continue;
        }
        for y in (start_y..frame.height).step_by(dy as usize) {
            raw.push(0);
            for x in (start_x..frame.width).step_by(dx as usize) {
                let offset = (y as usize * frame.width as usize + x as usize) * sample_bytes;
                raw.extend_from_slice(&frame.raw[offset..offset + sample_bytes]);
            }
        }
    }
    compressed(&raw)
}
struct Encoding {
    color: u8,
    depth: u8,
    interlaced: bool,
    metadata: Vec<([u8; 4], Vec<u8>)>,
}
impl Default for Encoding {
    fn default() -> Self {
        Self {
            color: 6,
            depth: 8,
            interlaced: false,
            metadata: Vec::new(),
        }
    }
}
fn encoded(
    canvas: (u32, u32),
    plays: u32,
    fallback: Option<&Frame>,
    frames: &[Frame],
    encoding: Encoding,
) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = canvas.0.to_be_bytes().to_vec();
    header.extend_from_slice(&canvas.1.to_be_bytes());
    header.extend_from_slice(&[
        encoding.depth,
        encoding.color,
        0,
        0,
        u8::from(encoding.interlaced),
    ]);
    chunk(&mut bytes, b"IHDR", &header);
    for (kind, data) in encoding.metadata {
        chunk(&mut bytes, &kind, &data);
    }
    let mut control = (frames.len() as u32).to_be_bytes().to_vec();
    control.extend_from_slice(&plays.to_be_bytes());
    chunk(&mut bytes, b"acTL", &control);
    let channels = match encoding.color {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => panic!(),
    };
    let sample_bytes = channels * usize::from(encoding.depth / 8);
    if let Some(fallback) = fallback {
        chunk(
            &mut bytes,
            b"IDAT",
            &image_data(fallback, sample_bytes, encoding.interlaced),
        );
    }
    let mut sequence = 0u32;
    for (index, frame) in frames.iter().enumerate() {
        let mut control = sequence.to_be_bytes().to_vec();
        sequence += 1;
        control.extend_from_slice(&frame.width.to_be_bytes());
        control.extend_from_slice(&frame.height.to_be_bytes());
        control.extend_from_slice(&frame.x.to_be_bytes());
        control.extend_from_slice(&frame.y.to_be_bytes());
        control.extend_from_slice(&frame.delay.0.to_be_bytes());
        control.extend_from_slice(&frame.delay.1.to_be_bytes());
        control.extend_from_slice(&[frame.dispose, frame.blend]);
        chunk(&mut bytes, b"fcTL", &control);
        let payload = image_data(frame, sample_bytes, encoding.interlaced);
        if index == 0 && fallback.is_none() {
            chunk(&mut bytes, b"IDAT", &payload);
        } else {
            let mut data = sequence.to_be_bytes().to_vec();
            sequence += 1;
            data.extend_from_slice(&payload);
            chunk(&mut bytes, b"fdAT", &data);
        }
    }
    chunk(&mut bytes, b"IEND", &[]);
    bytes
}
fn apng(canvas: (u32, u32), plays: u32, fallback: Option<&Frame>, frames: &[Frame]) -> Vec<u8> {
    encoded(canvas, plays, fallback, frames, Encoding::default())
}
fn load(bytes: &[u8]) -> light_image_tool::Result<pipeline::LoadedImage> {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("内容识别.data");
    fs::write(&path, bytes).unwrap();
    pipeline::load(&path, &Cancellation::default())
}
fn load_source(bytes: &[u8]) -> Arc<animation::AnimationSource> {
    load(bytes).unwrap().animation.unwrap()
}
fn colors(pixels: &image::RgbaImage) -> Vec<[u8; 4]> {
    pixels.pixels().map(|p| p.0).collect()
}
fn mutate_chunk(bytes: &mut [u8], kind: &[u8; 4], index: usize, mutation: impl FnOnce(&mut [u8])) {
    let mut position = 8usize;
    let mut found = 0;
    while position < bytes.len() {
        let length = u32::from_be_bytes(bytes[position..position + 4].try_into().unwrap()) as usize;
        if &bytes[position + 4..position + 8] == kind {
            if found == index {
                mutation(&mut bytes[position + 8..position + 8 + length]);
                let crc = crc32fast::hash(&bytes[position + 4..position + 8 + length]);
                bytes[position + 8 + length..position + 12 + length]
                    .copy_from_slice(&crc.to_be_bytes());
                return;
            }
            found += 1;
        }
        position += length + 12;
    }
    panic!("chunk not found")
}

#[test]
fn partial_frames_source_over_previous_and_background_have_exact_pixels() {
    let bytes = apng(
        (3, 1),
        1,
        None,
        &[
            frame(0, &[R, R, R], 0, 0),
            frame(1, &[[0, 0, 255, 128]], 2, 1),
            frame(2, &[G], 1, 0),
            frame(0, &[T], 0, 0),
            frame(1, &[T], 0, 1),
        ],
    );
    let source = load_source(&bytes);
    assert_eq!(source.frame_count, Some(5));
    assert_eq!(source.loops, LoopPolicy::Finite(1));
    let mut stream = source.open(&Cancellation::default()).unwrap();
    for expected in [
        vec![R, R, R],
        vec![R, [127, 0, 128, 255], R],
        vec![R, R, G],
        vec![T, R, T],
        vec![T, R, T],
    ] {
        let frame = stream.next_frame().unwrap().unwrap();
        assert_eq!(colors(&frame.pixels), expected);
    }
    assert!(stream.next_frame().unwrap().is_none());
}

#[test]
fn source_over_uses_unassociated_alpha_and_rounded_translucent_components() {
    let source = load_source(&apng(
        (1, 1),
        1,
        None,
        &[
            frame(0, &[[255, 0, 0, 128]], 0, 0),
            frame(0, &[[0, 0, 255, 128]], 0, 1),
            frame(0, &[[90, 80, 70, 0]], 0, 0),
        ],
    ));
    let mut stream = source.open(&Cancellation::default()).unwrap();
    drop(stream.next_frame().unwrap());
    assert_eq!(
        colors(&stream.next_frame().unwrap().unwrap().pixels),
        vec![[85, 0, 170, 192]]
    );
    assert_eq!(
        colors(&stream.next_frame().unwrap().unwrap().pixels),
        vec![[90, 80, 70, 0]]
    );
}

#[test]
fn hidden_default_is_never_a_frame_and_first_previous_resets_to_transparent() {
    let fallback = frame(0, &[R, R, R], 0, 0);
    let bytes = apng(
        (3, 1),
        2,
        Some(&fallback),
        &[frame(1, &[G], 2, 1), frame(2, &[B], 0, 1)],
    );
    let loaded = load(&bytes).unwrap();
    assert_eq!(colors(&loaded.pixels), vec![T, G, T]);
    let source = loaded.animation.unwrap();
    drop(loaded.pixels);
    let mut stream = source.open(&Cancellation::default()).unwrap();
    for n in 0..4 {
        let frame = stream.next_frame().unwrap().unwrap();
        assert_eq!(frame.frame_index, n % 2 + 1);
        assert_eq!(frame.traversal, n / 2 + 1);
        assert_eq!(
            colors(&frame.pixels),
            if n % 2 == 0 {
                vec![T, G, T]
            } else {
                vec![T, T, B]
            }
        );
    }
    assert!(stream.next_frame().unwrap().is_none());
    assert!(stream.next_frame().unwrap().is_none());
}

#[test]
fn zero_denominator_fractional_delay_and_infinite_plays_are_normalized_once() {
    let mut first = frame(0, &[R], 0, 0);
    first.delay = (0, 0);
    let mut second = frame(0, &[G], 0, 0);
    second.delay = (1, 30);
    let source = load_source(&apng((1, 1), 0, None, &[first, second]));
    assert_eq!(source.loops, LoopPolicy::Infinite);
    assert_eq!(source.first_delay, Duration::from_millis(20));
    let mut stream = source.open(&Cancellation::default()).unwrap();
    for n in 0..6 {
        let frame = stream.next_frame().unwrap().unwrap();
        assert_eq!(frame.traversal, n / 2 + 1);
        assert_eq!(frame.delay_normalized, n % 2 == 0);
        assert_eq!(
            frame.delay,
            if n % 2 == 0 {
                Duration::from_millis(20)
            } else {
                Duration::from_nanos(33_333_333)
            }
        );
    }
    let mut frame = frame(0, &[R], 0, 0);
    frame.delay = (7, 0);
    assert_eq!(
        load_source(&apng((1, 1), 1, None, &[frame])).first_delay,
        Duration::from_millis(70)
    );
}

#[test]
fn rgba16_gray_alpha16_and_palette_transparency_keep_the_static_png_expansion_rules() {
    for (color, depth, raw, expected, metadata) in [
        (
            6,
            16,
            vec![0x12, 0xff, 0x20, 0x30, 0xff, 0xff, 0x40, 0x70],
            [19, 32, 255, 64],
            vec![],
        ),
        (
            4,
            16,
            vec![0x7f, 0xff, 0x80, 0x50],
            [127, 127, 127, 128],
            vec![],
        ),
        (2, 8, vec![30, 80, 120], [30, 80, 120, 255], vec![]),
        (
            3,
            8,
            vec![1],
            [10, 20, 30, 128],
            vec![
                (*b"PLTE", vec![0, 0, 0, 10, 20, 30]),
                (*b"tRNS", vec![0, 128]),
            ],
        ),
    ] {
        let mut frame = frame(0, &[R], 0, 0);
        frame.raw = raw;
        let loaded = load(&encoded(
            (1, 1),
            1,
            None,
            &[frame],
            Encoding {
                color,
                depth,
                metadata,
                interlaced: false,
            },
        ))
        .unwrap();
        assert_eq!(loaded.format, image::ImageFormat::Png);
        assert!(loaded.animation.is_some());
        assert_eq!(colors(&loaded.pixels), vec![expected]);
        if depth == 16 {
            assert!(
                loaded
                    .warnings
                    .iter()
                    .any(|warning| warning.contains("副本为 8 位"))
            );
        }
    }
}

#[test]
fn adam7_local_subframe_uses_its_own_stride_and_two_dimensional_offsets() {
    let mut first = frame(0, &[R; 16], 0, 0);
    first.width = 4;
    first.height = 4;
    let mut second = frame(1, &[G, B, B, G], 2, 0);
    second.width = 2;
    second.height = 2;
    second.y = 1;
    let third = frame(0, &[B], 0, 0);
    let source = load_source(&encoded(
        (4, 4),
        1,
        None,
        &[first, second, third],
        Encoding {
            interlaced: true,
            ..Encoding::default()
        },
    ));
    let mut stream = source.open(&Cancellation::default()).unwrap();
    assert_eq!(
        colors(&stream.next_frame().unwrap().unwrap().pixels),
        vec![R; 16]
    );
    assert_eq!(
        colors(&stream.next_frame().unwrap().unwrap().pixels),
        vec![R, R, R, R, R, G, B, R, R, B, G, R, R, R, R, R]
    );
    let mut expected = vec![R; 16];
    expected[0] = B;
    assert_eq!(
        colors(&stream.next_frame().unwrap().unwrap().pixels),
        expected
    );
}

#[test]
fn invalid_sequence_rectangles_declared_counts_and_truncated_container_are_rejected() {
    let original = apng(
        (1, 1),
        1,
        None,
        &[frame(0, &[R], 0, 0), frame(0, &[G], 0, 0)],
    );
    for (kind, index, offset, value) in [
        (b"fcTL", 1, 0, 7),
        (b"fcTL", 1, 12, 1),
        (b"acTL", 0, 0, 1),
        (b"acTL", 0, 0, 0),
    ] {
        let mut bytes = original.clone();
        mutate_chunk(&mut bytes, kind, index, |data| {
            data[offset..offset + 4].copy_from_slice(&u32::to_be_bytes(value))
        });
        assert!(load(&bytes).is_err());
    }
    let mut truncated = original;
    truncated.truncate(truncated.len() - 12);
    assert!(load(&truncated).is_err());
}

#[test]
fn corrupt_later_frame_stops_at_boundary_and_keeps_owned_visible_frame() {
    let mut bytes = apng(
        (1, 1),
        1,
        None,
        &[frame(0, &[R], 0, 0), frame(0, &[G], 0, 0)],
    );
    mutate_chunk(&mut bytes, b"fdAT", 0, |data| data[4..].fill(0xff));
    let source = load_source(&bytes);
    let mut stream = source.open(&Cancellation::default()).unwrap();
    let first = stream.next_frame().unwrap().unwrap();
    assert!(stream.next_frame().is_err());
    assert_eq!(colors(&first.pixels), vec![R]);
    assert!(stream.next_frame().unwrap().is_none());
}

#[test]
fn exactly_two_thousand_frames_can_finish_and_oversized_counts_or_canvas_fail_admission() {
    let source = load_source(&apng((1, 1), 1, None, &vec![frame(0, &[R], 0, 0); 2000]));
    let mut stream = source.open(&Cancellation::default()).unwrap();
    for n in 1..=2000 {
        assert_eq!(stream.next_frame().unwrap().unwrap().frame_index, n);
    }
    assert!(stream.next_frame().unwrap().is_none());
    for count in [2001, u32::MAX] {
        let mut bytes = apng((1, 1), 1, None, &[frame(0, &[R], 0, 0)]);
        mutate_chunk(&mut bytes, b"acTL", 0, |data| {
            data[..4].copy_from_slice(&u32::to_be_bytes(count))
        });
        assert!(load(&bytes).is_err());
    }
    let mut bytes = apng((1, 1), 1, None, &[frame(0, &[R], 0, 0)]);
    mutate_chunk(&mut bytes, b"IHDR", 0, |data| {
        data[..4].copy_from_slice(&2001u32.to_be_bytes());
        data[4..8].copy_from_slice(&2000u32.to_be_bytes());
    });
    assert!(load(&bytes).err().unwrap().to_string().contains("400 万"));
}

#[test]
fn cancellation_and_two_frame_ownership_limit_remain_enforced() {
    let source = load_source(&apng(
        (1, 1),
        0,
        None,
        &[frame(0, &[R], 0, 0), frame(0, &[G], 0, 0)],
    ));
    let cancel = Cancellation::default();
    let mut stream = source.open(&cancel).unwrap();
    let first = stream.next_frame().unwrap().unwrap();
    let second = stream.next_frame().unwrap().unwrap();
    assert!(matches!(
        stream.next_frame(),
        Err(ToolError::ResourceBusy(_))
    ));
    assert!(source.buffered_bytes() <= animation::MAX_ANIMATION_BUFFER_BYTES);
    drop(first);
    let third = stream.next_frame().unwrap().unwrap();
    assert_eq!(third.frame_index, 1);
    assert_eq!(third.traversal, 2);
    assert_eq!(third.elapsed, Duration::from_millis(60));
    assert_eq!(colors(&third.pixels), vec![R]);
    assert_eq!(colors(&second.pixels), vec![G]);
    drop(second);
    let fourth = stream.next_frame().unwrap().unwrap();
    assert_eq!(fourth.frame_index, 2);
    assert_eq!(fourth.traversal, 2);
    assert_eq!(colors(&fourth.pixels), vec![G]);
    drop((third, fourth));
    cancel.cancel();
    assert!(matches!(stream.next_frame(), Err(ToolError::Cancelled)));
}

#[test]
fn four_megapixel_canvas_and_two_retained_frames_fit_the_animation_budget() {
    let mut first = frame(0, &[R], 0, 0);
    first.width = 2000;
    first.height = 2000;
    first.raw = R.repeat(4_000_000);
    let source = load_source(&apng((2000, 2000), 1, None, &[first, frame(1, &[G], 0, 0)]));
    let mut stream = source.open(&Cancellation::default()).unwrap();
    let first = stream.next_frame().unwrap().unwrap();
    let second = stream.next_frame().unwrap().unwrap();
    assert_eq!(first.pixels.dimensions(), (2000, 2000));
    assert_eq!(second.pixels.get_pixel(1, 0).0, G);
    assert!(source.buffered_bytes() <= animation::MAX_ANIMATION_BUFFER_BYTES);
}

fn iccp(profile: &[u8]) -> ([u8; 4], Vec<u8>) {
    let mut data = b"profile\0\0".to_vec();
    data.extend(compressed(profile));
    (*b"iCCP", data)
}
#[test]
fn rgb_and_gray_icc_are_applied_per_frame_while_preserving_alpha() {
    for (profile, color, raw) in [
        (moxcms::ColorProfile::new_srgb(), 6, vec![80, 120, 160, 128]),
        (
            moxcms::ColorProfile::new_gray_with_gamma(2.2),
            4,
            vec![128, 64],
        ),
    ] {
        let mut frame = frame(0, &[R], 0, 0);
        frame.raw = raw;
        let expected_alpha = *frame.raw.last().unwrap();
        let loaded = load(&encoded(
            (1, 1),
            2,
            None,
            &[frame],
            Encoding {
                color,
                metadata: vec![iccp(&profile.encode().unwrap())],
                ..Encoding::default()
            },
        ))
        .unwrap();
        assert!(loaded.color_managed);
        assert!(loaded.color_status.contains("转换"));
        assert_eq!(loaded.pixels.get_pixel(0, 0)[3], expected_alpha);
        let source = loaded.animation.unwrap();
        drop(loaded.pixels);
        let mut stream = source.open(&Cancellation::default()).unwrap();
        drop(stream.next_frame().unwrap());
        let next = stream.next_frame().unwrap().unwrap();
        assert_eq!(next.traversal, 2);
        assert_eq!(next.pixels.get_pixel(0, 0)[3], expected_alpha);
    }
}

#[test]
fn invalid_or_over_limit_icc_is_explicitly_unmanaged() {
    for metadata in [
        iccp(b"invalid profile"),
        (*b"iCCP", b"profile\0\0invalid deflate".to_vec()),
        iccp(&vec![0; pipeline::MAX_ICC_BYTES + 1]),
    ] {
        let loaded = load(&encoded(
            (1, 1),
            1,
            None,
            &[frame(0, &[R], 0, 0)],
            Encoding {
                metadata: vec![metadata],
                ..Encoding::default()
            },
        ))
        .unwrap();
        assert!(!loaded.color_managed);
        assert!(
            loaded
                .warnings
                .iter()
                .any(|warning| warning.starts_with("ICC"))
        );
    }
}

#[test]
fn thumbnail_uses_first_animation_frame_instead_of_hidden_static_fallback() {
    let bytes = apng(
        (3, 1),
        1,
        Some(&frame(0, &[R, R, R], 0, 0)),
        &[frame(1, &[G], 0, 0)],
    );
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hidden.apng");
    fs::write(&path, bytes).unwrap();
    let preview = pipeline::thumbnail(&path, 3, &Cancellation::default()).unwrap();
    assert_eq!(colors(&preview), vec![T, G, T]);
}

#[test]
fn gray_icc_thumbnail_matches_managed_animation_first_frame() {
    let mut first = frame(0, &[R], 0, 0);
    first.raw = vec![100, 128];
    let bytes = encoded(
        (1, 1),
        1,
        None,
        &[first],
        Encoding {
            color: 4,
            metadata: vec![iccp(
                &moxcms::ColorProfile::new_gray_with_gamma(1.8)
                    .encode()
                    .unwrap(),
            )],
            ..Encoding::default()
        },
    );
    let loaded = load(&bytes).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("gray.apng");
    fs::write(&path, bytes).unwrap();
    let preview = pipeline::thumbnail(&path, 1, &Cancellation::default()).unwrap();
    assert_eq!(colors(&preview), colors(&loaded.pixels));
}
