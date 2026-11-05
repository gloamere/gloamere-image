#![cfg(windows)]

use gloamere_pdf_worker::{Job, supervisor, validate_output};
use std::path::Path;
use std::time::Duration;

fn write_pdf(path: &Path) {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Count 2 /Kids [3 0 R 5 0 R] >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << >> /Contents 4 0 R >>"
            .to_owned(),
        "<< /Length 27 >>\nstream\n1 0 0 rg 0 0 200 100 re f\n\nendstream".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 200] /Resources << >> /Contents 6 0 R >>"
            .to_owned(),
        "<< /Length 27 >>\nstream\n0 0 1 rg 0 0 100 200 re f\n\nendstream".to_owned(),
    ];
    let mut bytes = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(bytes.len());
        bytes.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", index + 1).as_bytes());
    }
    let xref = bytes.len();
    bytes.extend_from_slice(b"xref\n0 7\n0000000000 65535 f \n");
    for offset in offsets {
        bytes.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    bytes.extend_from_slice(
        format!("trailer\n<< /Size 7 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    std::fs::write(path, bytes).unwrap();
}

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
