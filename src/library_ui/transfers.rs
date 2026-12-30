//! The on-volume recovery folder and manual moves use the same verified
//! no-replace file handle as batch rename. A failed restore is retryable.
use super::*;
use std::path::Path;

fn invalid(s: &str) -> ToolError {
    ToolError::Invalid(s.to_owned())
}
const BIN: &str = ".gloamere-recycle";
pub(super) fn plan(path: PathBuf, sha: String, directory: Option<PathBuf>) -> Result<Transfer> {
    let path = std::path::absolute(path)?;
    let parent = path.parent().ok_or_else(|| invalid("原文件目录无效"))?;
    if !browsing::supported(&path) || parent.ends_with(BIN) {
        return Err(invalid("请先恢复回收站中的图片，再移动它"));
    }
    let recycled = directory.is_none();
    let name = path.file_name().ok_or_else(|| invalid("文件名无效"))?;
    let target = if let Some(dir) = directory {
        std::path::absolute(dir)?.join(name)
    } else {
        let tick = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let mut entry = std::ffi::OsString::from(format!("{tick:x}-"));
        entry.push(name);
        parent.join(BIN).join(entry)
    };
    if target == path {
        return Err(invalid("当前文件已经在此目录中"));
    }
    Ok(Transfer {
        id: 0,
        origin: path,
        target,
        digest: sha,
        recycled,
    })
}
#[cfg(windows)]
fn check_dir(path: &Path) -> Result<()> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(invalid("请选择普通文件夹，不支持链接目录"));
    }
    Ok(())
}
#[cfg(windows)]
pub(super) fn perform(
    db: &Path,
    entry: Transfer,
    undo: bool,
    t: &Cancellation,
) -> Result<Transfer> {
    let mut store = Store::open(db)?;
    let (src, dst) = if undo {
        (&entry.target, &entry.origin)
    } else {
        (&entry.origin, &entry.target)
    };
    if !browsing::supported(src)
        || src.extension() != dst.extension()
        || !src.is_absolute()
        || !dst.is_absolute()
        || entry.digest.len() != 64
    {
        return Err(invalid("恢复记录不完整，未更改文件"));
    }
    let parent = dst.parent().ok_or_else(|| invalid("目标目录无效"))?;
    if entry.recycled
        && entry.target.parent() != entry.origin.parent().map(|p| p.join(BIN)).as_deref()
    {
        return Err(invalid("回收目录与原始路径不符"));
    }
    if undo
        && (!entry.recycled && src.file_name() != dst.file_name()
            || entry.recycled
                && !src
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .ends_with(&format!(
                        "-{}",
                        dst.file_name().unwrap_or_default().to_string_lossy()
                    )))
    {
        return Err(invalid("记录中的文件名不符，无法恢复"));
    }
    let file = rename_fs::verified_source(src, &entry.digest, t)?;
    if entry.recycled && !undo && !parent.try_exists()? {
        std::fs::create_dir(parent)?;
    }
    check_dir(parent)?;
    check_dir(src.parent().ok_or_else(|| invalid("原目录无效"))?)?;
    if dst.try_exists()? {
        return Err(invalid("目标已存在同名图片，请处理冲突后再试"));
    }
    let id = if undo {
        entry.id
    } else {
        store.remember(&entry)?
    };
    let result = rename_fs::rename_open_file(&file, dst, t);
    if let Err(e) = result {
        if !undo {
            let _ = store.forget(id);
        }
        return Err(match e {
            ToolError::Io(ref err) if err.raw_os_error() == Some(17) => {
                invalid("仅支持同磁盘移动，请选择另一文件夹")
            }
            e => e,
        });
    }
    drop(file);
    // File system publication won. Report its real outcome even if a later
    // catalog update fails. The recorded target remains manually discoverable.
    if undo && store.forget(id).is_err() {
        log::warn!("Recovered an image, but could not clear its recovery record.");
    }
    if store.retarget(src, dst).is_err() {
        log::warn!("Image was moved, but its catalog record could not be updated.");
    }
    Ok(Transfer {
        id,
        origin: src.clone(),
        target: dst.clone(),
        digest: entry.digest,
        recycled: entry.recycled && !undo,
    })
}
#[cfg(not(windows))]
pub(super) fn perform(_: &Path, _: Transfer, _: bool, _: &Cancellation) -> Result<Transfer> {
    Err(invalid("此平台暂不支持可恢复移动"))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    #[test]
    fn recovery_checks_identity_and_never_overwrites() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("state.sqlite");
        let src = tmp.path().join("原图.png");
        let dir = tmp.path().join("新文件夹");
        std::fs::create_dir(&dir).unwrap();
        image::RgbaImage::new(30, 44).save(&src).unwrap();
        let bytes = std::fs::read(&src).unwrap();
        let sha = format!("{:x}", Sha256::digest(&bytes));
        for dest in [Some(dir.clone()), None] {
            let entry = plan(src.clone(), sha.clone(), dest).unwrap();
            let t = Cancellation::default();
            t.cancel();
            assert!(perform(&db, entry.clone(), false, &t).is_err());
            assert!(src.exists());
            let entry = perform(&db, entry, false, &Cancellation::default()).unwrap();
            assert!(!src.exists() && entry.target.exists());
            assert_eq!(Store::open(&db).unwrap().list().unwrap().moves.len(), 1);
            std::fs::write(&src, b"other").unwrap();
            assert!(perform(&db, entry.clone(), true, &Cancellation::default()).is_err());
            assert_eq!(std::fs::read(&src).unwrap(), b"other");
            std::fs::remove_file(&src).unwrap();
            std::fs::write(&entry.target, b"replaced").unwrap();
            assert!(perform(&db, entry.clone(), true, &Cancellation::default()).is_err());
            std::fs::write(&entry.target, &bytes).unwrap();
            perform(&db, entry, true, &Cancellation::default()).unwrap();
            assert_eq!(std::fs::read(&src).unwrap(), bytes);
            assert!(Store::open(&db).unwrap().list().unwrap().moves.is_empty());
        }
    }
}
