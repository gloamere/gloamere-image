use light_image_tool::recognition::{Document, Layout, Line, Zone};

#[test]
fn extraction_is_unicode_safe_and_retains_spaces_and_breaks() {
    let source = Document::from_lines(vec![
        Line::plain("项目 A-01", Zone::new(2, 5, 100, 18)),
        Line::plain("总价 19.50", Zone::new(2, 30, 110, 18)),
    ]);
    let flow = source.flow(Layout::Lines);
    assert_eq!(flow.text, "项目 A-01\n总价 19.50");
    assert_eq!(flow.slice(3..7), "A-01");
    assert_eq!(flow.boxes.len(), flow.text.chars().count());
    assert_eq!(flow.hit(4., 10.), Some(0));
    assert!(flow.hit(1000., 10.).is_none());
    assert_eq!(flow.line_at(1), 0..7);
}

#[test]
fn region_uses_exclusive_right_edges_and_clips_without_overflow() {
    let r = Zone::new(6, 4, u32::MAX, 20).clipped([10, 10]).unwrap();
    assert_eq!(r, Zone::new(6, 4, 4, 6));
    assert!(Zone::new(10, 2, 7, 6).clipped([10, 10]).is_none());
    assert!(Zone::new(1, 2, 0, 2).clipped([10, 10]).is_none());
}

#[test]
fn formatting_and_corrections_keep_the_text_and_geometry_in_sync() {
    use light_image_tool::recognition::Punctuation;
    let lines = Document::from_lines(vec![
        Line::plain("价格: 19.50,", Zone::new(1, 1, 140, 20)),
        Line::plain("请核对!", Zone::new(1, 25, 90, 20)),
        Line::plain("Next", Zone::new(1, 69, 90, 20)),
        Line::plain("line", Zone::new(1, 93, 90, 20)),
    ]);
    let mut flow = lines.formatted(Layout::Paragraphs, Punctuation::Chinese);
    assert_eq!(flow.text, "价格： 19.50，请核对！\n\nNext line");
    flow.correct("新价格： 19.50，请核对！\n\nNext line");
    assert_eq!(flow.hit(8., 9.), Some(1));
    assert_eq!(flow.spans(0..1).count(), 0);
    let end = flow.boxes.len();
    assert_eq!(flow.slice(end - 4..end), "line");
    flow.correct("行");
    assert_eq!(flow.text, "行");
    assert_eq!(flow.boxes.len(), 1);
    assert_eq!(
        lines.flow(Layout::Single).text,
        "价格: 19.50,请核对!Next line"
    );
}

#[test]
fn region_copy_is_a_lossless_snapshot_including_alpha() {
    use light_image_tool::memory::Pixels;
    let image = image::RgbaImage::from_fn(5, 4, |x, y| {
        image::Rgba([x as u8, 47, y as u8, (x * y) as u8])
    });
    let src = Pixels::from_image(image.clone()).unwrap();
    let crop = Zone::new(2, 1, 10, 2).copy(&src).unwrap();
    assert_eq!(crop.dimensions(), (3, 2));
    for (x, y, p) in crop.enumerate_pixels() {
        assert_eq!(p, image.get_pixel(x + 2, y + 1));
    }
    assert_eq!(&*src, &image);
    assert!(Zone::new(7, 1, 1, 1).copy(&src).is_err());
}

#[test]
fn isolated_worker_finds_a_qr_and_barcode_without_ocr_files() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    // Independent encoder fixtures. Each bit is a module, including the
    // mandatory start, checksum, and stop symbols for Code 128.
    let qr: [u32; 21] = [
        2082175, 1065793, 1527645, 1527133, 1525085, 1069889, 2086271, 2816, 1236128, 1185864,
        518536, 1287687, 2086238, 7732, 2084003, 1071029, 1525367, 1530415, 1526045, 1067249,
        2085644,
    ];
    let bars=b"11010010000110100010001000110111010111011110100011001001000110010011100100110100010001101100011101011";
    let (w, h) = (480u32, 420u32);
    let img = image::RgbaImage::from_fn(w, h, |x, y| {
        let black = if (156..324).contains(&x) && (40..208).contains(&y) {
            qr[((y - 40) / 8) as usize] & (1 << (20 - (x - 156) / 8)) != 0
        } else {
            (270..365).contains(&y) && x >= 87 && bars.get(((x - 87) / 3) as usize) == Some(&b'1')
        };
        if black {
            image::Rgba([0, 0, 0, 255])
        } else {
            image::Rgba([255; 4])
        }
    });
    let mut worker = Command::new(env!("CARGO_BIN_EXE_gloamere-image-ui"))
        .arg("--recognition-worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = worker.stdin.take().unwrap();
    input.write_all(b"GLR1\x01").unwrap();
    input.write_all(&w.to_le_bytes()).unwrap();
    input.write_all(&h.to_le_bytes()).unwrap();
    input.write_all(img.as_raw()).unwrap();
    drop(input);
    let output = worker.wait_with_output().unwrap();
    assert!(output.status.success());
    let result: Result<Document, String> = serde_json::from_slice(&output.stdout).unwrap();
    let doc = result.unwrap();
    assert_eq!(doc.codes.len(), 2);
    assert_eq!(doc.codes[0].value, "READ-08");
    assert_eq!(doc.codes[1].value, "GL080826");
    assert!(doc.codes[1].bounds.contains(200., 280.));
    assert!(doc.lines.is_empty());
}
