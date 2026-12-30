//! Session search, with explicit save, load and erase. No graphics are cached.
//! Reopening a match verifies the original digest before it can be highlighted.
use super::{Layout, Mode, Result, Source, Stream, Zone, invalid};
use crate::{Cancellation, ToolError, browsing, pipeline};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

const MAX_FILES: usize = 500;
const MAX_PAGES: usize = 2000;
const MAX_TEXT: usize = 12 * 1024 * 1024;
const MAX_BYTES: u64 = 32 * 1024 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Page {
    pub path: PathBuf,
    pub page: Option<u32>,
    pub sha: String,
    pub text: String,
    pub partial: bool,
}
impl Page {
    pub fn title(&self) -> String {
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        self.page
            .map_or_else(|| name.to_string(), |n| format!("{name}  ·  第 {n} 页"))
    }
    pub fn snippet(&self, query: &str) -> Option<String> {
        let q = query.trim().to_ascii_lowercase();
        let offset = if q.is_empty() {
            0
        } else if let Some(i) = self.text.to_ascii_lowercase().find(&q) {
            i
        } else if self.title().to_ascii_lowercase().contains(&q) {
            0
        } else {
            return None;
        };
        let start = self.text[..offset]
            .char_indices()
            .rev()
            .nth(20)
            .map_or(0, |(i, _)| i);
        let text = self.text[start..]
            .chars()
            .take(108)
            .collect::<String>()
            .replace(['\r', '\n', '\t'], " ");
        Some(if text.is_empty() {
            "未检出文字".into()
        } else if start > 0 {
            format!("…{text}")
        } else {
            text
        })
    }
}
#[derive(Default, Debug, Serialize, Deserialize)]
pub struct Book {
    pub pages: Vec<Page>,
    #[serde(skip)]
    pub issues: Vec<String>,
}
impl Book {
    pub fn plain(&self) -> String {
        self.pages
            .iter()
            .map(|p| format!("## {}\n{}", p.title(), p.text))
            .collect::<Vec<_>>()
            .join("\n\n")
    }
    fn validate(&self) -> Result<()> {
        if self.pages.len() > MAX_PAGES
            || self.pages.iter().map(|p| p.text.len()).sum::<usize>() > MAX_TEXT
            || self.pages.iter().any(|p| {
                !p.path.is_absolute()
                    || p.path.as_os_str().len() > 32768
                    || p.page == Some(0)
                    || p.sha.len() != 64
                    || !p.sha.bytes().all(|b| b.is_ascii_hexdigit())
            })
        {
            return Err(invalid("索引内容不完整，请重新识别"));
        }
        Ok(())
    }
}
pub enum Input {
    Files(Vec<PathBuf>),
    Folder(PathBuf),
}
pub fn folder(dir: &Path, cancel: &Cancellation) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for (i, entry) in fs::read_dir(dir)?.enumerate() {
        cancel.check()?;
        if i > 50_000 {
            return Err(invalid("目录过大，请改为选择文件"));
        }
        let entry = entry?;
        if !entry.file_type()?.is_file() || !browsing::supported(&entry.path()) {
            continue;
        }
        if files.len() == MAX_FILES {
            return Err(invalid("目录内图片超过 500 张，请分批选择文件"));
        }
        files.push(entry.path());
    }
    files.sort();
    Ok(files)
}
pub fn build(
    input: Input,
    mut progress: impl FnMut(usize, usize, u32, u32),
    cancel: &Cancellation,
) -> Result<Book> {
    let files = match input {
        Input::Files(files) => files,
        Input::Folder(dir) => folder(&dir, cancel)?,
    };
    let mut stream = Stream::default();
    scan(
        files,
        |pixels, cancel| {
            let bounds = Zone::new(0, 0, pixels.width(), pixels.height());
            let text = stream.read(Source::Image(pixels), bounds, Mode::Text, cancel)?;
            Ok((text.flow(Layout::Lines).text, text.truncated))
        },
        &mut progress,
        cancel,
    )
}

fn scan(
    files: Vec<PathBuf>,
    mut read: impl FnMut(Arc<crate::memory::Pixels>, &Cancellation) -> Result<(String, bool)>,
    progress: &mut impl FnMut(usize, usize, u32, u32),
    cancel: &Cancellation,
) -> Result<Book> {
    if files.is_empty() || files.len() > MAX_FILES {
        return Err(invalid("请选择 1 到 500 张图片或 PDF"));
    }
    let mut book = Book::default();
    let mut used = 0;
    let mut count = 0;
    'file: for (i, path) in files.iter().enumerate() {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let mut pages = 1;
        let mut page = 1;
        let mut digest = None;
        while page <= pages {
            cancel.check()?;
            if count >= MAX_PAGES {
                book.issues.push("已达 2000 页上限，其余文件未识别".into());
                break 'file;
            }
            count += 1;
            progress(i + 1, files.len(), page, pages);
            let loaded = if page == 1 {
                pipeline::load(path, cancel)
            } else {
                pipeline::load_pdf_page(path, page, false, cancel)
            };
            match loaded {
                Ok(img) => {
                    if digest.as_ref().is_some_and(|sha| sha != &img.source_sha256) {
                        book.issues
                            .push(format!("{name}  ·  文件已变化，停止读取后续页面"));
                        break;
                    }
                    digest = Some(img.source_sha256.clone());
                    let number = img.pdf.as_ref().map(|pdf| {
                        pages = pdf.pages;
                        pdf.page
                    });
                    match read(img.pixels, cancel) {
                        Ok((text, truncated)) => {
                            used += text.len();
                            if used > MAX_TEXT {
                                book.issues.push("文字已达 12 MiB 上限，请分批识别".into());
                                break 'file;
                            }
                            book.pages.push(Page {
                                path: path.clone(),
                                page: number,
                                text,
                                sha: img.source_sha256,
                                partial: truncated || img.preview_source.is_some(),
                            });
                        }
                        Err(ToolError::Cancelled) => return Err(ToolError::Cancelled),
                        Err(e) => book.issues.push(format!("{name}  ·  第 {page} 页  ·  {e}")),
                    }
                }
                Err(ToolError::Cancelled) => return Err(ToolError::Cancelled),
                Err(e) => book.issues.push(format!("{name}  ·  第 {page} 页  ·  {e}")),
            }
            page += 1;
        }
    }
    cancel.check()?;
    Ok(book)
}
pub fn location() -> Result<PathBuf> {
    crate::settings::user_settings_path()
        .map(|p| p.with_file_name("ocr-index.json"))
        .ok_or_else(|| invalid("找不到索引目录"))
}
#[derive(Serialize, Deserialize)]
struct Storage<T> {
    gloamere_ocr: u32,
    book: T,
}
pub fn restore(file: &Path) -> Result<Book> {
    let meta = fs::symlink_metadata(file).map_err(|_| invalid("没有可用的本地索引"))?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Err(invalid("本地索引越界，已保留原文件"));
    }
    let stored: Storage<Book> = serde_json::from_reader(fs::File::open(file)?.take(MAX_BYTES + 1))
        .map_err(|_| invalid("无法读取索引，已保留原文件"))?;
    if stored.gloamere_ocr != 1 {
        return Err(invalid("索引版本不受支持，已保留原文件"));
    }
    stored.book.validate()?;
    Ok(stored.book)
}
pub fn save(file: &Path, book: &Book) -> Result<()> {
    book.validate()?;
    if file.try_exists()? {
        restore(file)?;
    }
    let parent = file.parent().ok_or_else(|| invalid("索引路径无效"))?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(
        &mut tmp,
        &Storage {
            gloamere_ocr: 1,
            book,
        },
    )
    .map_err(|_| invalid("无法写入索引"))?;
    tmp.flush()?;
    if tmp.as_file().metadata()?.len() > MAX_BYTES {
        return Err(invalid("索引超过 32 MiB，请分批识别"));
    }
    tmp.as_file().sync_all()?;
    crate::settings::persist_profile_file(tmp, file)?;
    Ok(())
}
pub fn erase(file: &Path) -> Result<()> {
    if file.try_exists()? {
        restore(file)?;
        fs::remove_file(file)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn page_failures_are_isolated_and_disk_storage_is_explicit() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("样图.png");
        image::RgbaImage::new(11, 9).save(&path).unwrap();
        let file = root.path().join("index.json");
        let bad = root.path().join("broken.png");
        fs::write(bad, b"broken").unwrap();
        let t = Cancellation::default();
        let book = scan(
            folder(root.path(), &t).unwrap(),
            |_, _| Ok(("甲乙ABC\n记录".into(), false)),
            &mut |_, _, _, _| {},
            &t,
        )
        .unwrap();
        assert_eq!(book.issues.len(), 1);
        assert_eq!(book.pages.len(), 1);
        assert_eq!(book.pages[0].snippet("abc").unwrap(), "甲乙ABC 记录");
        assert!(book.pages[0].snippet("别处").is_none());
        assert!(!file.exists());
        save(&file, &book).unwrap();
        assert_eq!(restore(&file).unwrap().pages, book.pages);
        erase(&file).unwrap();
        assert!(!file.exists());
        fs::write(&file, "{\"gloamere_ocr\":3,\"book\":{\"pages\":[]}}").unwrap();
        assert!(save(&file, &book).is_err());
        assert!(erase(&file).is_err());
        assert!(file.is_file());
        t.cancel();
        assert!(matches!(folder(root.path(), &t), Err(ToolError::Cancelled)));
    }
}
