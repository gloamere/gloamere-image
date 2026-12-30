//! Build a minimal, metadata-free PDF. Pixel streams are written directly to
//! the unpublished file. Every page has its own length and image resource.
use super::*;
use flate2::{Compression, write::ZlibEncoder};
use std::{
    io::{Seek, Write},
    path::{Path, PathBuf},
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Paper {
    #[default]
    Image,
    A4,
    Letter,
}
#[derive(Debug, Default, Clone, Copy)]
pub struct Options {
    pub paper: Paper,
    pub margin: u32,
}
impl Options {
    fn geometry(self, w: u32, h: u32) -> [f64; 6] {
        let (w, h) = (w as f64, h as f64);
        let margin = self.margin.min(96) as f64;
        let (mut pw, mut ph) = match self.paper {
            Paper::Image => {
                let scale = (14000. / w.max(h)).min(0.75);
                (
                    (w * scale).max(4.) + 2. * margin,
                    (h * scale).max(4.) + 2. * margin,
                )
            }
            Paper::A4 => (595.276, 841.890),
            Paper::Letter => (612., 792.),
        };
        if self.paper != Paper::Image && w > h {
            std::mem::swap(&mut pw, &mut ph);
        }
        let scale = ((pw - 2. * margin) / w).min((ph - 2. * margin) / h);
        [
            pw,
            ph,
            w * scale,
            h * scale,
            (pw - w * scale) * 0.5,
            (ph - h * scale) * 0.5,
        ]
    }
}
fn write_document(
    file: &mut std::fs::File,
    paths: &[PathBuf],
    options: Options,
    progress: impl Fn(usize),
    t: &Cancellation,
) -> Result<()> {
    let mut offsets = Vec::with_capacity(4 * paths.len() + 2);
    let mut object = |file: &mut std::fs::File, n: usize| -> Result<()> {
        let pos = file.stream_position()?;
        if pos > crate::pipeline::MAX_INPUT_BYTES {
            return Err(invalid("PDF 超过 64 MiB，请先压缩或分批合成"));
        }
        offsets.push(pos);
        writeln!(file, "{n} 0 obj")?;
        Ok(())
    };
    file.write_all(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")?;
    object(file, 1)?;
    writeln!(file, "<< /Type /Catalog /Pages 2 0 R >>\nendobj")?;
    object(file, 2)?;
    let kids = (0..paths.len())
        .map(|i| format!("{} 0 R", 3 + i * 4))
        .collect::<Vec<_>>()
        .join(" ");
    writeln!(
        file,
        "<< /Type /Pages /Count {} /Kids [{kids}] >>\nendobj",
        paths.len()
    )?;
    for (i, path) in paths.iter().enumerate() {
        t.check()?;
        progress(i + 1);
        let pixels = super::compose::still(path, t)?;
        let (w, h) = pixels.dimensions();
        let [pw, ph, dx, dy, x, y] = options.geometry(w, h);
        let page = 3 + 4 * i;
        object(file, page)?;
        writeln!(
            file,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw:.4} {ph:.4}] /Resources << /XObject << /Im0 {} 0 R >> >> /Contents {} 0 R >>\nendobj",
            page + 2,
            page + 1
        )?;
        let content = format!("q\n{dx:.4} 0 0 {dy:.4} {x:.4} {y:.4} cm\n/Im0 Do\nQ\n");
        object(file, page + 1)?;
        writeln!(
            file,
            "<< /Length {} >>\nstream\n{content}endstream\nendobj",
            content.len()
        )?;
        object(file, page + 2)?;
        writeln!(
            file,
            "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode /Length {} 0 R >>\nstream",
            page + 3
        )?;
        let start = file.stream_position()?;
        let mut rgb = Vec::with_capacity((w * 3) as usize);
        let mut writer = ZlibEncoder::new(&mut *file, Compression::fast());
        for row in pixels.rows() {
            t.check()?;
            rgb.clear();
            for p in row {
                let a = p[3] as u32;
                for c in &p.0[..3] {
                    rgb.push(((u32::from(*c) * a + 255 * (255 - a) + 127) / 255) as u8);
                }
            }
            writer.write_all(&rgb)?;
            if start + writer.total_out() > crate::pipeline::MAX_INPUT_BYTES {
                return Err(invalid("PDF 超过 64 MiB，请先压缩或分批合成"));
            }
        }
        writer.finish()?;
        let len = file.stream_position()? - start;
        writeln!(file, "\nendstream\nendobj")?;
        object(file, page + 3)?;
        writeln!(file, "{len}\nendobj")?;
    }
    let xref = file.stream_position()?;
    let n = offsets.len() + 1;
    writeln!(file, "xref\n0 {n}\n0000000000 65535 f ")?;
    for offset in offsets {
        writeln!(file, "{offset:010} 00000 n ")?;
    }
    writeln!(
        file,
        "trailer\n<< /Size {n} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF"
    )?;
    if file.stream_position()? > crate::pipeline::MAX_INPUT_BYTES {
        return Err(invalid("PDF 超过 64 MiB，请先压缩或分批合成"));
    }
    file.sync_all()?;
    Ok(())
}

pub fn save(
    paths: &[PathBuf],
    destination: &Path,
    options: Options,
    progress: impl Fn(usize),
    cancel: &Cancellation,
) -> Result<()> {
    cancel.check()?;
    if !(1..=150).contains(&paths.len()) {
        return Err(invalid("请选择 1 到 150 张图片"));
    }
    if !destination
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
        || destination.try_exists()?
    {
        return Err(invalid("请选择新的 .pdf 文件名，保留已有文件"));
    }
    let dir = destination
        .parent()
        .ok_or_else(|| invalid("输出路径无效"))?;
    let mut temp = tempfile::Builder::new()
        .prefix(".gloamere-")
        .suffix(".pdf")
        .tempfile_in(dir)?;
    write_document(temp.as_file_mut(), paths, options, progress, cancel)?;
    cancel.check()?;
    // Perform the same isolated render used by the viewer, before publishing.
    let count = paths.len() as u32;
    let last = crate::pipeline::load_pdf_page(temp.path(), count, false, cancel)?;
    if last.pdf.is_none_or(|p| p.pages != count || p.page != count) {
        return Err(invalid("PDF 回读页数不符，已取消保存"));
    }
    cancel.publish(|| {
        temp.persist_noclobber(destination).map_err(|e| e.error)?;
        Ok(())
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn auto_landscape_margin_and_geometry() {
        let [w, h, iw, ih, x, y] = Options {
            paper: Paper::A4,
            margin: 24,
        }
        .geometry(1240, 860);
        assert!(w > h && x > 23.9 && y > 23.9);
        assert!((iw / ih - 124. / 86.).abs() < 0.00001);
    }
    #[test]
    fn page_tree_xref_cancel_and_no_clobber() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = [(64, 128), (128, 64)].map(|(w, h)| {
            let path = tmp.path().join(format!("{w}.png"));
            RgbaImage::from_pixel(w, h, Rgba([w as u8, 10, 50, 255]))
                .save(&path)
                .unwrap();
            path
        });
        let pdf = tmp.path().join("doc.pdf");
        let t = Cancellation::default();
        let mut file = tempfile::tempfile().unwrap();
        write_document(&mut file, &paths, Options::default(), |_| {}, &t).unwrap();
        file.rewind().unwrap();
        let mut bytes = vec![];
        std::io::Read::read_to_end(&mut file, &mut bytes).unwrap();
        let marker = bytes.windows(6).position(|w| w == b"\nxref\n").unwrap() + 1;
        let xref = std::str::from_utf8(&bytes[marker..]).unwrap();
        for (i, line) in xref.lines().skip(3).take(10).enumerate() {
            let offset = line[..10].parse::<usize>().unwrap();
            assert!(bytes[offset..].starts_with(format!("{} 0 obj", i + 1).as_bytes()));
        }
        assert!(xref.contains(&format!("startxref\n{marker}\n")));
        assert!(save(&paths, &pdf, Options::default(), |_| t.cancel(), &t).is_err());
        assert!(!pdf.exists());
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 2);
        #[cfg(windows)]
        if std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("gloamere-pdf-worker.exe")
            .is_file()
        {
            let token = Cancellation::default();
            save(&paths, &pdf, Options::default(), |_| {}, &token).unwrap();
            let first = crate::pipeline::load(&pdf, &token).unwrap();
            assert_eq!(first.pdf.unwrap().pages, 2);
            assert!(first.pixels.height() > first.pixels.width());
            let last = crate::pipeline::load_pdf_page(&pdf, 2, false, &token).unwrap();
            assert!(last.pixels.width() > last.pixels.height());
            assert!(
                save(
                    &paths,
                    &pdf,
                    Options::default(),
                    |_| {},
                    &Cancellation::default()
                )
                .is_err()
            );
        }
    }
}
