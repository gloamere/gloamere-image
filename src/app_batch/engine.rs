use super::*;
use light_image_tool::{Result, pipeline};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, path::Path, sync::Mutex};

#[derive(Clone, PartialEq)]
pub(super) struct Recipe {
    pub rename: bool,
    pub format: ExportFormat,
    pub quality: u8,
    pub matte: [u8; 3],
    pub resize: bool,
    pub edge: u32,
    pub allow_preview: bool,
    pub stamp: Option<light_image_tool::studio::watermark::Stamp>,
    pub numbered: bool,
    pub prefix: String,
    pub start: u32,
    pub digits: usize,
    pub destination: Option<PathBuf>,
}
impl Default for Recipe {
    fn default() -> Self {
        Self {
            rename: false,
            format: ExportFormat::Png,
            quality: 88,
            matte: [255; 3],
            resize: false,
            edge: 1920,
            allow_preview: false,
            stamp: None,
            numbered: false,
            prefix: "图片-".into(),
            start: 1,
            digits: 3,
            destination: None,
        }
    }
}

pub(super) struct Row {
    pub source: PathBuf,
    pub target: Option<PathBuf>,
    digest: String,
    pub error: Option<String>,
    pub done: bool,
    pub preview: bool,
}

pub(super) fn follow_renames(db: Option<&Path>, rows: &[Row]) -> Result<()> {
    let Some(path) = db else { return Ok(()) };
    if !rows.iter().any(|r| r.done) || !path.try_exists()? {
        return Ok(());
    }
    let changes = rows
        .iter()
        .filter(|r| r.done)
        .filter_map(|r| r.target.as_ref().map(|dst| (&r.source, dst)))
        .map(|(src, dst)| Ok((std::path::absolute(src)?, std::path::absolute(dst)?)))
        .collect::<std::io::Result<Vec<_>>>()?;
    light_image_tool::library::Store::open(path)?.retarget_many(
        changes
            .iter()
            .map(|(src, dst)| (src.as_path(), dst.as_path())),
    )
}

/// Each destination has a one-shot publication token. Cancellation must also stop
/// the next item if the current file already won its atomic commit.
#[derive(Clone, Default)]
pub(super) struct Stop {
    all: Cancellation,
    active: Arc<Mutex<Cancellation>>,
}
impl Stop {
    pub fn cancel(&self) {
        self.all.cancel();
        self.active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cancel();
    }
    pub fn cancelled(&self) -> bool {
        self.all.check().is_err()
    }
    fn item(&self) -> Result<Cancellation> {
        let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        self.all.check()?;
        *active = Cancellation::default();
        Ok(active.clone())
    }
}

impl Recipe {
    pub(super) fn target(&self, path: &Path, index: usize) -> Result<PathBuf> {
        let stem = if self.numbered || self.rename {
            let n = self
                .start
                .checked_add(index as u32)
                .ok_or_else(|| ToolError::Invalid("编号溢出".into()))?;
            format!(
                "{}{:0width$}",
                self.prefix,
                n,
                width = self.digits.clamp(1, 8)
            )
        } else {
            format!(
                "{}-副本",
                path.file_stem().unwrap_or_default().to_string_lossy()
            )
        };
        if self.rename {
            return rename_fs::rename_target(path, &stem);
        }
        let dir = self
            .destination
            .as_ref()
            .ok_or_else(|| ToolError::Invalid("请选择输出目录".into()))?;
        let extension = self.format.extension();
        rename_fs::rename_target(&dir.join("placeholder").with_extension(extension), &stem)
    }
}

pub(super) fn check(
    files: &[PathBuf],
    recipe: &Recipe,
    current: Option<&(PathBuf, String)>,
    stop: &Stop,
    mut progress: impl FnMut(usize),
) -> Result<Vec<Row>> {
    if files.is_empty() || files.len() > browsing::MAX_DIRECTORY_IMAGES {
        return Err(ToolError::Invalid(format!(
            "请选择 1 到 {} 个文件",
            browsing::MAX_DIRECTORY_IMAGES
        )));
    }
    if !recipe.rename && !recipe.destination.as_ref().is_some_and(|p| p.is_dir()) {
        return Err(ToolError::Invalid("输出目录不存在或无法访问".into()));
    }
    let mut names = HashSet::new();
    let mut rows = Vec::with_capacity(files.len());
    for (i, source) in files.iter().enumerate() {
        stop.all.check()?;
        let mut row = Row {
            source: source.clone(),
            target: None,
            digest: String::new(),
            error: None,
            done: false,
            preview: false,
        };
        let result = (|| -> Result<()> {
            if !browsing::supported(source) || !source.is_file() {
                return Err(ToolError::Invalid("源文件不可用或格式不受支持".into()));
            }
            let target = recipe.target(source, i)?;
            row.target = Some(target.clone());
            if target.try_exists()? || !names.insert(target.to_string_lossy().to_lowercase()) {
                return Err(ToolError::Invalid(
                    "目标已存在或与列表内其他文件同名".into(),
                ));
            }
            let snapshot = Arc::new(pipeline::read_snapshot(source, &stop.all)?);
            if !recipe.rename {
                row.preview = pipeline::check_batch_input(source, &snapshot, &stop.all)?;
                if row.preview && !recipe.allow_preview {
                    return Err(ToolError::Invalid("未勾选允许使用超大图的缩小预览".into()));
                }
            }
            let mut hash = Sha256::new();
            for block in snapshot.chunks(65536) {
                stop.all.check()?;
                hash.update(block);
            }
            row.digest = format!("{:x}", hash.finalize());
            if let Some((path, digest)) = current
                && path == source
                && digest != &row.digest
            {
                return Err(ToolError::Invalid(
                    "当前图片已被外部修改，请重新载入".into(),
                ));
            }
            Ok(())
        })();
        stop.all.check()?;
        row.error = result.err().map(|e| e.to_string());
        rows.push(row);
        progress(i + 1);
    }
    Ok(rows)
}

fn convert(row: &Row, recipe: &Recipe, token: &Cancellation) -> Result<PathBuf> {
    let destination = row
        .target
        .as_ref()
        .ok_or_else(|| ToolError::Invalid("缺少目标".into()))?;
    if recipe.rename {
        return rename_fs::rename_file(&row.source, destination, &row.digest, token);
    }
    let source = pipeline::load(&row.source, token)?;
    if source.source_sha256 != row.digest {
        return Err(ToolError::Invalid("预览后源文件已改变，请重新检查".into()));
    }
    if source.animation.is_some()
        || source.pdf.is_some()
        || source.raw.is_some()
        || source.tiff.as_ref().is_some_and(|t| t.entries.len() > 1)
        || source.icon.as_ref().is_some_and(|d| d.entries.len() > 1)
    {
        return Err(ToolError::Invalid(
            "请单独打开并选择需要的页、尺寸或帧".into(),
        ));
    }
    if !source.color_managed {
        return Err(ToolError::Invalid("ICC 未完整处理，跳过导出".into()));
    }
    if source.preview_source.is_some() && !recipe.allow_preview {
        return Err(ToolError::Invalid(
            "超大图只有缩小预览，未授权使用预览像素".into(),
        ));
    }
    let (w, h) = source.pixels.dimensions();
    let longest = w.max(h);
    let resized;
    let pixels = if recipe.resize && recipe.edge < longest {
        let scale = |side: u32| {
            ((u64::from(side) * u64::from(recipe.edge) + u64::from(longest / 2))
                / u64::from(longest))
            .max(1) as u32
        };
        resized = edit::apply(
            &source.pixels,
            &EditOp::Resize {
                width: scale(w),
                height: scale(h),
            },
            token,
        )?;
        &resized
    } else {
        &*source.pixels
    };
    let stamped = recipe
        .stamp
        .as_ref()
        .map(|stamp| stamp.apply(pixels, token))
        .transpose()?;
    let pixels = stamped.as_ref().unwrap_or(pixels);
    export::save_new(
        pixels,
        &row.source,
        &ExportOptions {
            destination: destination.clone(),
            format: recipe.format,
            quality: recipe.quality,
            matte: recipe.matte,
        },
        token,
    )
}

pub(super) fn run(
    mut rows: Vec<Row>,
    recipe: &Recipe,
    stop: &Stop,
    mut progress: impl FnMut(usize),
) -> Vec<Row> {
    for (index, row) in rows.iter_mut().enumerate() {
        let Ok(token) = stop.item() else { break };
        if row.error.is_none() {
            match convert(row, recipe, &token) {
                Ok(_) => row.done = true,
                Err(ToolError::Cancelled) => break,
                Err(e) => row.error = Some(e.to_string()),
            }
        }
        progress(index + 1);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    fn fixture(path: &std::path::Path, v: u8) {
        RgbaImage::from_pixel(12, 8, Rgba([v, 50, 30, 180]))
            .save(path)
            .unwrap();
    }

    #[test]
    fn batch_never_overwrites_and_reports_each_file() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("一.png");
        let b = dir.path().join("二.png");
        let bad = dir.path().join("三.png");
        fixture(&a, 4);
        fixture(&b, 5);
        std::fs::write(&bad, b"bad").unwrap();
        let before = std::fs::read(&a).unwrap();
        let recipe = Recipe {
            destination: Some(dir.path().to_owned()),
            format: ExportFormat::Jpeg,
            resize: true,
            edge: 6,
            numbered: true,
            prefix: "产品-".into(),
            start: 9,
            ..Default::default()
        };
        let token = Stop::default();
        let rows = check(&[a.clone(), b, bad], &recipe, None, &token, |_| {}).unwrap();
        assert_eq!(
            rows[0].target.as_ref().unwrap(),
            &dir.path().join("产品-009.jpg")
        );
        assert!(
            rows[2].error.is_some(),
            "bad headers must fail before execution"
        );
        let protected = rows[1].target.as_ref().unwrap().clone();
        std::fs::write(&protected, b"existing").unwrap();
        let report = run(rows, &recipe, &token, |_| {});
        assert_eq!(report.iter().filter(|r| r.done).count(), 1);
        assert!(report[1].error.is_some() && report[2].error.is_some());
        assert_eq!(std::fs::read(a).unwrap(), before);
        assert_eq!(std::fs::read(protected).unwrap(), b"existing");
        assert_eq!(
            image::image_dimensions(report[0].target.as_ref().unwrap()).unwrap(),
            (6, 4)
        );
    }

    #[test]
    fn preflight_separates_unsupported_exports_from_safe_renames() {
        let dir = tempfile::tempdir().unwrap();
        let files = ["图标.ico", "文档.pdf", "不完整.raw.png"].map(|p| dir.path().join(p));
        std::fs::write(&files[0], include_bytes!("../../assets/gloamere-image.ico")).unwrap();
        std::fs::write(&files[1], b"%PDF-1.4\n").unwrap();
        std::fs::write(&files[2], b"broken").unwrap();
        let mut recipe = Recipe {
            destination: Some(dir.path().to_owned()),
            ..Default::default()
        };
        let rows = check(&files, &recipe, None, &Stop::default(), |_| {}).unwrap();
        assert!(rows.iter().all(|row| row.error.is_some()));
        assert!(rows[0].error.as_ref().unwrap().contains("ICO"));
        assert!(rows[1].error.as_ref().unwrap().contains("PDF"));
        recipe.rename = true;
        let rows = check(&files, &recipe, None, &Stop::default(), |_| {}).unwrap();
        assert!(rows.iter().all(|row| row.error.is_none() && !row.done));
        assert!(files.iter().all(|path| path.is_file()));
    }

    #[test]
    fn cancelled_batch_retains_only_committed_copies_and_rejects_conflicting_names() {
        let dir = tempfile::tempdir().unwrap();
        let files = ["a.png", "b.png", "c.png"].map(|n| dir.path().join(n));
        for path in &files {
            fixture(path, 1);
        }
        let recipe = Recipe {
            destination: Some(dir.path().to_owned()),
            ..Default::default()
        };
        let stop = Stop::default();
        let rows = check(&files, &recipe, None, &stop, |_| {}).unwrap();
        let report = run(rows, &recipe, &stop, |finished| {
            if finished == 1 {
                stop.cancel()
            }
        });
        assert!(report[0].done);
        assert!(!report[1].done && !report[2].done);
        assert!(!report[1].target.as_ref().unwrap().exists());
        assert!(
            check(&files, &recipe, None, &Stop::default(), |_| {}).unwrap()[0]
                .error
                .is_some()
        );
        let invalid = Recipe {
            prefix: "../".into(),
            numbered: true,
            ..recipe
        };
        assert!(
            check(&files, &invalid, None, &Stop::default(), |_| {})
                .unwrap()
                .iter()
                .all(|r| r.error.is_some())
        );
    }

    #[cfg(windows)]
    #[test]
    fn rename_verifies_the_previewed_source_and_preserves_extension() {
        use light_image_tool::library::{Label, Store};
        let dir = tempfile::tempdir().unwrap();
        let paths = ["A.PNG", "B.PNG"].map(|n| dir.path().join(n));
        let db = dir.path().join("library.sqlite");
        let mut store = Store::open(&db).unwrap();
        let mark = Label {
            favorite: true,
            rating: 5,
            color: 2,
        };
        for p in &paths {
            fixture(p, 7);
            store.set(p, mark).unwrap();
        }
        let recipe = Recipe {
            rename: true,
            prefix: "摄影-".into(),
            ..Default::default()
        };
        let token = Stop::default();
        let rows = check(&paths, &recipe, None, &token, |_| {}).unwrap();
        fixture(&paths[1], 9);
        let report = run(rows, &recipe, &token, |_| {});
        assert!(report[0].done && !paths[0].exists());
        assert!(dir.path().join("摄影-001.PNG").exists());
        assert!(report[1].error.is_some() && paths[1].exists());
        assert!(!dir.path().join("摄影-002.PNG").exists());
        follow_renames(Some(&db), &report).unwrap();
        assert_eq!(store.get(&paths[0]).unwrap(), Label::default());
        assert_eq!(store.get(&paths[1]).unwrap(), mark);
        assert_eq!(store.get(&dir.path().join("摄影-001.PNG")).unwrap(), mark);
        assert_eq!(
            store.get(&dir.path().join("摄影-002.PNG")).unwrap(),
            Label::default()
        );
        let absent = dir.path().join("untracked.sqlite");
        follow_renames(Some(&absent), &report).unwrap();
        assert!(!absent.exists());
    }
}
