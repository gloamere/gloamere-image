use super::*;
use gloamere_pdf_worker::{Job, supervisor, validate_output};
use std::io::Write;

const PAGE_EDGE: u32 = 2560;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PdfPage {
    /// Both the UI and the wire format use one-based page numbers.
    pub page: u32,
    pub pages: u32,
}

pub fn load_pdf_page(
    path: &Path,
    page: u32,
    reload: bool,
    cancel: &Cancellation,
) -> Result<LoadedImage> {
    cancel.check()?;
    let mut file = File::open(path)?;
    load_open_file_selected(
        path,
        &mut file,
        ContainerSelection::Pdf(page, reload),
        cancel,
    )
}

fn worker_path() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let mut base = exe
        .parent()
        .ok_or_else(|| ToolError::Invalid("无法定位 PDF 组件".into()))?;
    // Cargo puts both debug and release test executables one level below the workers.
    if (base.ends_with("debug/deps") || base.ends_with("release/deps"))
        && exe
            .file_stem()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                name.rsplit_once('-').is_some_and(|(_, hash)| {
                    hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit())
                })
            })
    {
        base = base.parent().unwrap_or(base);
    }
    const NAME: &str = "gloamere-pdf-worker.exe";
    [base.join(NAME), base.join("runtime").join(NAME)]
        .into_iter()
        .find(|path| path.is_file())
        .ok_or_else(|| ToolError::Invalid("缺少 PDF 渲染组件，请使用完整安装包".into()))
}

fn read_page(
    mut file: File,
    job: Job,
    reload: bool,
    cancel: &Cancellation,
) -> Result<(RgbaImage, PdfPage)> {
    let invalid = || ToolError::Invalid("PDF 组件返回的页码或图像数据无效".into());
    let size = file.metadata()?.len().checked_sub(16).ok_or_else(invalid)?;
    let mut header = [[0; 4]; 4];
    file.read_exact(header.as_flattened_mut())?;
    let [w, h, page, pages] = header.map(u32::from_le_bytes);
    if w.max(h) != job.edge
        || page == 0
        || page > pages
        || !(page == job.page || (reload && job.page > pages && page == 1))
    {
        return Err(invalid());
    }
    validate_dimensions(w, h)?;
    validate_output(w, h, size).map_err(|_| invalid())?;
    let mut data = vec![0; size as usize];
    for chunk in data.chunks_mut(READ_CHECK_BYTES) {
        cancel.check()?;
        file.read_exact(chunk)?;
        for pixel in chunk.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
    }
    if file.read(&mut [0])? != 0 {
        return Err(invalid());
    }
    Ok((
        RgbaImage::from_raw(w, h, data).ok_or_else(invalid)?,
        PdfPage { page, pages },
    ))
}

fn render(
    bytes: &[u8],
    page: u32,
    reload: bool,
    edge: u32,
    cancel: &Cancellation,
) -> Result<(RgbaImage, PdfPage)> {
    cancel.check()?;
    let job = Job::new(page, edge).map_err(|e| ToolError::Invalid(e.to_string()))?;
    let worker = worker_path()?;
    // The path in Explorer can change while a page is being rasterised. Give the
    // disposable worker only the bounded snapshot that the viewer actually hashed.
    let directory = tempfile::tempdir()?;
    let input = directory.path().join("document.pdf");
    let output = supervisor::output_path(directory.path(), page);
    let mut file = File::create_new(&input)?;
    for block in bytes.chunks(READ_CHECK_BYTES) {
        cancel.check()?;
        file.write_all(block)?;
    }
    drop(file);
    #[cfg(windows)]
    let attach = crate::modern_formats::windows_job::Job::assign;
    #[cfg(not(windows))]
    let attach = |_: &std::process::Child| Ok(());
    let args = [
        input.into_os_string(),
        page.to_string().into(),
        edge.to_string().into(),
        output.clone().into_os_string(),
        if reload { "--reload" } else { "--page-info" }.into(),
    ];
    let outcome =
        supervisor::run_controlled(&worker, &args, supervisor::DEFAULT_TIMEOUT, attach, || {
            cancel.check().is_err()
        });
    cancel.check()?;
    match outcome.map_err(|e| ToolError::Invalid(e.to_string()))? {
        supervisor::RunOutcome::TimedOut => {
            Err(ToolError::Invalid("PDF 渲染超时，已停止该页任务".into()))
        }
        supervisor::RunOutcome::Exited(status) if !status.success() => Err(ToolError::Invalid(
            format!("PDF 第 {page} 页无法打开，请检查页码、文件是否损坏或加密"),
        )),
        supervisor::RunOutcome::Exited(_) => read_page(File::open(output)?, job, reload, cancel),
    }
}

pub(super) fn thumbnail(bytes: &[u8], edge: u32, cancel: &Cancellation) -> Result<RgbaImage> {
    let _reservation = crate::memory::reserve(crate::memory::rgba_bytes(256, 256) * 2)?;
    let (image, _) = render(bytes, 1, false, edge.max(16), cancel)?;
    Ok(if edge < 16 {
        DynamicImage::ImageRgba8(image)
            .thumbnail(edge, edge)
            .into_rgba8()
    } else {
        image
    })
}

pub(super) fn decode(
    bytes: &[u8],
    path: &Path,
    selection: ContainerSelection,
    cancel: &Cancellation,
    started: Instant,
) -> Result<LoadedImage> {
    let (page, reload) = match selection {
        ContainerSelection::Pdf(page, reload) => (page, reload),
        ContainerSelection::IconIndex(_) | ContainerSelection::TiffIndex(_) => {
            return Err(ToolError::Invalid("当前文件为 PDF 文档".into()));
        }
        _ => (1, false),
    };
    let mut reservation = crate::memory::reserve(crate::memory::rgba_bytes(PAGE_EDGE, PAGE_EDGE))?;
    let (rgba, pdf) = render(bytes, page, reload, PAGE_EDGE, cancel)?;
    let has_alpha = rgba.pixels().any(|pixel| pixel[3] < 255);
    Ok(LoadedImage {
        animation: None,
        icon: None,
        tiff: None,
        raw: None,
        preview_source: None,
        pdf: Some(pdf),
        path: path.to_owned(),
        pixels: Arc::new(crate::memory::Pixels::from_reserved(
            rgba,
            &mut reservation,
        )?),
        format: InputFormat::Pdf,
        file_bytes: bytes.len() as u64,
        has_alpha,
        orientation: 1,
        color_status: "PDF 页面渲染 · sRGB 显示".into(),
        color_managed: true,
        source_sha256: source_hash(bytes, cancel)?,
        warnings: vec![],
        load_ms: started.elapsed().as_millis(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_mismatched_page_counts_and_lengths_before_allocating() {
        for fields in [
            [16, 16, 1, 0],
            [16, 16, 3, 4],
            [16, 16, 1, 1],
            [u32::MAX, 5, 1, 1],
        ] {
            let mut file = tempfile::tempfile().unwrap();
            for field in fields {
                file.write_all(&field.to_le_bytes()).unwrap();
            }
            file.rewind().unwrap();
            assert!(
                read_page(
                    file,
                    Job::new(1, 16).unwrap(),
                    false,
                    &Cancellation::default()
                )
                .is_err()
            );
        }
    }
}
