//! One name policy and no-replacement protocol for single and batch renames.
use light_image_tool::{Cancellation, ToolError};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

fn valid_stem(stem: &str) -> light_image_tool::Result<()> {
    if stem.trim().is_empty() || stem == "." || stem == ".." {
        return Err(ToolError::Invalid("文件主名不能为空".into()));
    }
    if stem.ends_with([' ', '.']) {
        return Err(ToolError::Invalid("文件名不能以空格或句点结尾".into()));
    }
    if stem
        .chars()
        .any(|c| c <= '\u{1f}' || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'))
    {
        return Err(ToolError::Invalid(
            "文件名不能包含路径分隔符、控制字符或 <>:\"|?*".into(),
        ));
    }
    let base = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    let numbered_device = ["COM", "LPT"].iter().any(|prefix| {
        base.strip_prefix(*prefix).is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    });
    if numbered_device
        || matches!(
            base.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
        )
    {
        return Err(ToolError::Invalid("此文件名是 Windows 保留名称".into()));
    }
    Ok(())
}

pub(super) fn rename_target(source: &Path, stem: &str) -> light_image_tool::Result<PathBuf> {
    valid_stem(stem)?;
    if source.file_name().is_none() {
        return Err(ToolError::Invalid("当前路径没有可重命名的文件".into()));
    }
    let mut name = OsString::from(stem);
    if let Some(extension) = source.extension() {
        name.push(".");
        name.push(extension);
    }
    #[cfg(windows)]
    let units = {
        use std::os::windows::ffi::OsStrExt;
        name.encode_wide().count()
    };
    #[cfg(not(windows))]
    let units = name.to_string_lossy().encode_utf16().count();
    if units > 255 {
        return Err(ToolError::Invalid(
            "文件名与扩展名合计不能超过 255 个 UTF-16 单元".into(),
        ));
    }
    Ok(source.with_file_name(name))
}

#[cfg(windows)]
pub(super) fn rename_file(
    source: &Path,
    target: &Path,
    expected_sha256: &str,
    cancel: &Cancellation,
) -> light_image_tool::Result<PathBuf> {
    cancel.check()?;
    if source.parent() != target.parent() || source.extension() != target.extension() {
        return Err(ToolError::Invalid("重命名必须保留原目录和扩展名".into()));
    }
    let file = verified_source(source, expected_sha256, cancel)?;
    rename_open_file(&file, target, cancel)
}

#[cfg(windows)]
fn rename_error(error: std::io::Error) -> ToolError {
    match error.raw_os_error() {
        Some(80 | 183) => {
            ToolError::Invalid("同目录已存在同名文件，请换一个名称；未覆盖任何文件".into())
        }
        Some(32 | 33) => {
            ToolError::Invalid("图片正被其他程序占用，请关闭占用后重试；原文件名未改变".into())
        }
        Some(5) => {
            ToolError::Invalid("无法重命名：文件被占用或没有写入权限；原文件名未改变".into())
        }
        Some(2 | 3) => ToolError::Invalid("原文件已移动或删除，请刷新目录后重试".into()),
        _ => ToolError::Io(error),
    }
}

#[cfg(windows)]
pub(super) fn verified_source(
    source: &Path,
    expected_sha256: &str,
    cancel: &Cancellation,
) -> light_image_tool::Result<std::fs::File> {
    use sha2::{Digest, Sha256};
    use std::{
        io::Read,
        os::windows::fs::{MetadataExt, OpenOptionsExt},
    };
    use windows_sys::Win32::{
        Foundation::GENERIC_READ,
        Storage::FileSystem::{
            DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        },
    };
    cancel.check()?;
    // Keep this handle through commit. Denying write/delete sharing blocks both
    // in-place writers and namespace replacement after the snapshot check.
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .access_mode(GENERIC_READ | DELETE)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(source)
        .map_err(rename_error)?;
    let before = file.metadata()?;
    if !before.is_file() || before.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(ToolError::Invalid(
            "当前路径不是普通图片文件，暂不支持重命名".into(),
        ));
    }
    if before.len() > light_image_tool::pipeline::MAX_INPUT_BYTES {
        return Err(ToolError::Invalid(
            "原文件内容已变化或超过输入上限，请重新载入后再重命名".into(),
        ));
    }
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut bytes = 0u64;
    loop {
        cancel.check()?;
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        bytes += count as u64;
        if bytes > light_image_tool::pipeline::MAX_INPUT_BYTES {
            return Err(ToolError::Invalid(
                "原文件内容已变化，请重新载入后再重命名".into(),
            ));
        }
        hash.update(&buffer[..count]);
    }
    let after = file.metadata()?;
    if before.len() != after.len()
        || before.modified().ok() != after.modified().ok()
        || !format!("{:x}", hash.finalize()).eq_ignore_ascii_case(expected_sha256)
    {
        return Err(ToolError::Invalid(
            "原文件内容已变化，请重新载入后再重命名；未修改文件名".into(),
        ));
    }
    cancel.check()?;
    Ok(file)
}

#[cfg(windows)]
pub(super) fn rename_open_file(
    file: &std::fs::File,
    target: &Path,
    cancel: &Cancellation,
) -> light_image_tool::Result<PathBuf> {
    use std::os::windows::{ffi::OsStrExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_RENAME_INFO, FileRenameInfo, SetFileInformationByHandle,
    };
    let absolute = std::path::absolute(target)?;
    let mut name: Vec<u16> = absolute.as_os_str().encode_wide().collect();
    if name.len() > 32767 || name.contains(&0) {
        return Err(ToolError::Invalid("文件路径包含无效字符".into()));
    }
    let name_bytes = name
        .len()
        .checked_mul(2)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| ToolError::Invalid("文件路径过长".into()))?;
    name.push(0);
    let bytes = std::mem::offset_of!(FILE_RENAME_INFO, FileName) + name.len() * 2;
    // u64 storage supplies FILE_RENAME_INFO's native alignment on 32/64-bit Windows.
    let mut storage = vec![0u64; bytes.div_ceil(std::mem::size_of::<u64>())];
    let info = storage.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    unsafe {
        (*info).Anonymous.ReplaceIfExists = false;
        (*info).RootDirectory = std::ptr::null_mut();
        (*info).FileNameLength = name_bytes;
        std::ptr::copy_nonoverlapping(
            name.as_ptr(),
            std::ptr::addr_of_mut!((*info).FileName).cast::<u16>(),
            name.len(),
        );
    }
    cancel.publish(|| {
        // The source is the verified handle; the kernel also rejects a destination
        // created after confirmation. No path-based reopen and no replacement flag.
        if unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle().cast(),
                FileRenameInfo,
                info.cast(),
                bytes as u32,
            )
        } == 0
        {
            return Err(rename_error(std::io::Error::last_os_error()));
        }
        Ok(target.to_path_buf())
    })
}

#[cfg(not(windows))]
pub(super) fn rename_file(
    _source: &Path,
    _target: &Path,
    _expected_sha256: &str,
    cancel: &Cancellation,
) -> light_image_tool::Result<PathBuf> {
    cancel.check()?;
    Err(ToolError::Invalid(
        "当前平台暂不支持安全重命名，请使用文件管理器".into(),
    ))
}
