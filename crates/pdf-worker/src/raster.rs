//! WinRT rasterization for the disposable worker process, never the viewer thread.

use crate::{Job, validate_output};
use std::path::Path;
use windows::{
    Data::Pdf::{PdfDocument, PdfPage, PdfPageRenderOptions},
    Graphics::Imaging::{
        BitmapAlphaMode, BitmapDecoder, BitmapPixelFormat, BitmapTransform, ColorManagementMode,
        ExifOrientationMode,
    },
    Storage::{StorageFile, Streams::InMemoryRandomAccessStream},
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::{Error, HSTRING, Result},
};

pub struct Raster {
    pub page: u32,
    pub pages: u32,
    pub width: u32,
    pub height: u32,
    /// Top-down BGRA8 with straight alpha.
    pub bgra: Vec<u8>,
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: constructed only after successful RoInitialize on this thread.
        unsafe { RoUninitialize() };
    }
}
struct Page(PdfPage);
impl Drop for Page {
    fn drop(&mut self) {
        let _ = self.0.Close();
    }
}

fn invalid(message: impl AsRef<str>) -> Error {
    Error::new(windows::core::HRESULT(0x80070057u32 as i32), message)
}

/// Blocking is intentional: the parent enforces a hard process deadline.
pub fn render(source: &Path, job: Job) -> Result<Raster> {
    render_page(source, job, false)
}

pub fn render_page(source: &Path, job: Job, reload: bool) -> Result<Raster> {
    let job = Job::new(job.page, job.edge).map_err(|error| invalid(error.to_string()))?;
    // SAFETY: this worker owns its MTA; every successful call is balanced by Drop.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }?;
    let _apartment = Apartment;
    let source = std::path::absolute(source).map_err(|error| invalid(error.to_string()))?;
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(source.as_os_str()))?.join()?;
    let document = PdfDocument::LoadFromFileAsync(&file)?.join()?;
    let pages = document.PageCount()?;
    let selected = if reload && job.page > pages {
        1
    } else {
        job.page
    };
    if selected > pages {
        return Err(invalid("PDF 页码超出范围"));
    }
    let page = Page(document.GetPage(selected - 1)?);
    let size = page.0.Size()?;
    if !size.Width.is_finite()
        || !size.Height.is_finite()
        || size.Width <= 0.0
        || size.Height <= 0.0
    {
        return Err(invalid("PDF 页面尺寸无效"));
    }
    let scale = f64::from(job.edge) / f64::from(size.Width.max(size.Height));
    let width = (f64::from(size.Width) * scale).round().max(1.0) as u32;
    let height = (f64::from(size.Height) * scale).round().max(1.0) as u32;
    let expected = u64::from(width) * u64::from(height) * 4;
    validate_output(width, height, expected).map_err(|error| invalid(error.to_string()))?;
    let options = PdfPageRenderOptions::new()?;
    options.SetDestinationWidth(width)?;
    options.SetDestinationHeight(height)?;
    let stream = InMemoryRandomAccessStream::new()?;
    page.0
        .RenderWithOptionsToStreamAsync(&stream, &options)?
        .join()?;
    stream.Seek(0)?;
    let decoder = BitmapDecoder::CreateAsync(&stream)?.join()?;
    if decoder.PixelWidth()? != width || decoder.PixelHeight()? != height {
        return Err(invalid("PDF 输出尺寸与请求不符"));
    }
    let pixels = decoder
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Bgra8,
            BitmapAlphaMode::Straight,
            &BitmapTransform::new()?,
            ExifOrientationMode::IgnoreExifOrientation,
            ColorManagementMode::ColorManageToSRgb,
        )?
        .join()?
        .DetachPixelData()?;
    validate_output(width, height, pixels.len() as u64)
        .map_err(|error| invalid(error.to_string()))?;
    Ok(Raster {
        page: selected,
        pages,
        width,
        height,
        bgra: pixels.to_vec(),
    })
}

/// Wire layout: two little-endian u32 dimensions, followed by top-down BGRA8.
pub fn write_output(path: &Path, raster: &Raster) -> std::io::Result<()> {
    write_page(path, raster, false)
}

pub fn write_page(path: &Path, raster: &Raster, page_info: bool) -> std::io::Result<()> {
    use std::io::Write;
    validate_output(raster.width, raster.height, raster.bgra.len() as u64)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    // A failed job must not leave an output that the parent can mistake for success.
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    let result = (|| {
        let mut file = file;
        file.write_all(&raster.width.to_le_bytes())?;
        file.write_all(&raster.height.to_le_bytes())?;
        if page_info {
            file.write_all(&raster.page.to_le_bytes())?;
            file.write_all(&raster.pages.to_le_bytes())?;
        }
        file.write_all(&raster.bgra)?;
        file.sync_all()
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(path);
    }
    result
}
