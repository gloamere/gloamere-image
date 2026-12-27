use light_image_tool::{Cancellation, pipeline};

#[test]
fn oversized_png_is_a_bounded_preview_and_never_a_full_edit_buffer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("像素.png");
    let (w, h) = (6000, 4000);
    let mut encoder = png::Encoder::new(std::fs::File::create(&path).unwrap(), w, h);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::One);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().unwrap();
    writer
        .write_image_data(&vec![0b1010_1010; (w * h / 8) as usize])
        .unwrap();
    writer.finish().unwrap();
    assert!(pipeline::validate_dimensions(w, h).is_err());
    let cancel = Cancellation::default();
    let source = std::sync::Arc::new(pipeline::read_snapshot(&path, &cancel).unwrap());
    assert!(pipeline::check_batch_input(&path, &source, &cancel).unwrap());
    drop(source);
    let image = pipeline::load(&path, &cancel).unwrap();
    assert_eq!(image.preview_source, Some([w, h]));
    assert_eq!(image.pixels.dimensions(), (3000, 2000));
    assert!(image.warnings.iter().any(|w| w.contains("预览")));
    assert_eq!(image.pixels.get_pixel(0, 0).0, [128, 128, 128, 255]);
    let thumb = pipeline::thumbnail(&path, 128, &cancel).unwrap();
    assert!(thumb.width() <= 128 && thumb.height() <= 128);
    cancel.cancel();
    assert!(matches!(
        pipeline::load(&path, &cancel),
        Err(light_image_tool::ToolError::Cancelled)
    ));
}
