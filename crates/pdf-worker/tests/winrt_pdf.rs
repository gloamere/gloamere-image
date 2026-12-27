#![cfg(windows)]

use gloamere_pdf_worker::{Job, supervisor, validate_output};
use std::path::Path;
use std::time::Duration;

mod common;
use common::write_pdf;

fn run(input: &Path, page: u32, output: &Path) -> supervisor::RunOutcome {
    let job = Job::new(page, 96).unwrap();
    supervisor::run(
        Path::new(env!("CARGO_BIN_EXE_gloamere-pdf-worker")),
        &[
            input.to_string_lossy().into_owned(),
            job.arguments()[0].clone(),
            job.arguments()[1].clone(),
            output.to_string_lossy().into_owned(),
        ],
        Duration::from_secs(20),
    )
    .unwrap()
}

#[test]
fn worker_renders_real_pdf_pages_as_bgra_with_aspect_ratio() {
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("two pages.pdf");
    write_pdf(&input);
    for (page, width, height, pixel) in
        [(1, 96, 48, [0, 0, 255, 255]), (2, 48, 96, [255, 0, 0, 255])]
    {
        let output = supervisor::output_path(directory.path(), page);
        assert!(
            matches!(run(&input, page, &output), supervisor::RunOutcome::Exited(status) if status.success())
        );
        let bytes = std::fs::read(output).unwrap();
        assert_eq!(u32::from_le_bytes(bytes[..4].try_into().unwrap()), width);
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), height);
        validate_output(width, height, (bytes.len() - 8) as u64).unwrap();
        assert_eq!(&bytes[8..12], pixel);
        assert_eq!(&bytes[bytes.len() - 4..], pixel);
    }
}

#[test]
fn worker_rejects_invalid_documents_and_out_of_range_pages_without_output() {
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("sample.pdf");
    let output = directory.path().join("output.bgra");
    write_pdf(&input);
    assert!(
        matches!(run(&input, 3, &output), supervisor::RunOutcome::Exited(status) if !status.success())
    );
    assert!(!output.exists());
    std::fs::write(&input, b"not a PDF").unwrap();
    assert!(
        matches!(run(&input, 1, &output), supervisor::RunOutcome::Exited(status) if !status.success())
    );
    assert!(!output.exists());
}
