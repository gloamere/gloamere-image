#![cfg(windows)]
#[path = "../crates/pdf-worker/tests/common/mod.rs"]
mod common;
use light_image_tool::{Cancellation, pipeline};

#[test]
#[ignore = "requires cargo build --workspace to stage the companion worker"]
fn real_pdf_load_thumbnail_navigate_reload_and_export() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("两个 页面.pdf");
    common::write_pdf(&path);
    let cancel = Cancellation::default();
    let first = pipeline::load(&path, &cancel).unwrap();
    assert_eq!(first.pdf.unwrap().pages, 2);
    assert_eq!(first.pdf.unwrap().page, 1);
    assert_eq!(first.format, pipeline::InputFormat::Pdf);
    assert_eq!(first.pixels.get_pixel(8, 8).0, [255, 0, 0, 255]);
    let second = pipeline::load_pdf_page(&path, 2, false, &cancel).unwrap();
    assert_eq!(second.pdf.unwrap().page, 2);
    assert!(
        second.color_managed,
        "the UI must permit current-page export"
    );
    assert_eq!(second.pixels.get_pixel(8, 8).0, [0, 0, 255, 255]);
    assert_eq!(second.pixels.width() * 2, second.pixels.height());
    assert!(pipeline::load_pdf_page(&path, 3, false, &cancel).is_err());
    assert_eq!(
        pipeline::load_pdf_page(&path, 3, true, &cancel)
            .unwrap()
            .pdf
            .unwrap()
            .page,
        1
    );
    let thumb = pipeline::thumbnail(&path, 128, &cancel).unwrap();
    assert_eq!(thumb.dimensions(), (128, 64));
    assert_eq!(thumb.get_pixel(32, 32).0, [255, 0, 0, 255]);
    let output = dir.path().join("page-2.png");
    use light_image_tool::export::{ExportFormat, ExportOptions, save_new};
    save_new(
        &second.pixels,
        &path,
        &ExportOptions {
            destination: output.clone(),
            format: ExportFormat::Png,
            quality: 92,
            matte: [255; 3],
        },
        &Cancellation::default(),
    )
    .unwrap();
    assert_eq!(
        pipeline::load(&output, &cancel)
            .unwrap()
            .pixels
            .get_pixel(8, 8)
            .0,
        [0, 0, 255, 255]
    );
    cancel.cancel();
    assert!(matches!(
        pipeline::load_pdf_page(&path, 1, false, &cancel),
        Err(light_image_tool::ToolError::Cancelled)
    ));
}
