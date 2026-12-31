//! Interpret the binary REG_MULTI_SZ, including empty delete destinations.
//! A rename (even between two other apps) can change namespace resolution, so
//! only an entire list of provably separate, plain local deletes is admissible.
use std::path::Path;

fn separate(source: &str, protected: &str) -> bool {
    if !source[..2].eq_ignore_ascii_case(&protected[..2]) {
        #[cfg(windows)]
        return distinct_volumes(Path::new(source), Path::new(protected));
        #[cfg(not(windows))]
        return false;
    }
    // Compare whole components. Never infer separation at a possible DOS alias
    // or a Unicode case mapping which ASCII folding cannot settle.
    for (left, right) in source.split('\\').zip(protected.split('\\')) {
        if !left.eq_ignore_ascii_case(right) {
            return left.is_ascii()
                && right.is_ascii()
                && !left.contains('~')
                && !right.contains('~');
        }
    }
    false
}

fn local_path(path: &str) -> bool {
    path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && path.as_bytes().get(1..3) == Some(b":\\")
        && path[3..].split('\\').all(|part| {
            !part.is_empty()
                && !part.ends_with(['.', ' '])
                && !part.contains(['/', ':', '"', '*', '?', '<', '>', '|'])
                && !part.chars().any(char::is_control)
        })
}

#[cfg(windows)]
fn volume(path: &Path) -> Option<[u16; 64]> {
    use windows_sys::Win32::Storage::FileSystem::{
        GetDriveTypeW, GetVolumeNameForVolumeMountPointW,
    };
    let root = path.to_str()?.get(..3)?;
    let root: Vec<_> = root.encode_utf16().chain([0]).collect();
    let mut name = [0u16; 64];
    // SAFETY: root is terminated and name is a writable UTF-16 output buffer.
    if unsafe { GetDriveTypeW(root.as_ptr()) } != 3
        || unsafe {
            GetVolumeNameForVolumeMountPointW(root.as_ptr(), name.as_mut_ptr(), name.len() as u32)
        } == 0
    {
        return None;
    }
    Some(name)
}

// A drive letter alone is not an identity, and a volume can have more than
// one GUID. Check the reverse mapping too, including all drive aliases.
#[cfg(windows)]
struct Mounts {
    id: [u16; 64],
    drives: Vec<u8>,
}
#[cfg(windows)]
impl Mounts {
    fn checked(id: [u16; 64], drive: u8, names: &[u16]) -> Option<Self> {
        let mut drives = Vec::new();
        for name in names.strip_suffix(&[0, 0])?.split(|&c| c == 0) {
            if name.is_empty() {
                return None;
            }
            if name.len() == 3 && name[1..] == [b':' as u16, b'\\' as u16] {
                drives.push(u8::try_from(name[0]).ok()?.to_ascii_uppercase());
            }
        }
        drives
            .contains(&drive.to_ascii_uppercase())
            .then_some(Self { id, drives })
    }

    fn disjoint(&self, other: &Self) -> bool {
        self.id != other.id
            && self
                .drives
                .iter()
                .all(|drive| !other.drives.contains(drive))
    }
}

#[cfg(windows)]
fn fixed_mounts(path: &Path) -> Option<Mounts> {
    use windows_sys::Win32::Storage::FileSystem::GetVolumePathNamesForVolumeNameW;

    let id = volume(path)?;
    let mut names = [0u16; 4096];
    let mut length = 0;
    // SAFETY: volume returned a terminated GUID path. Never use a partial list
    // (including ERROR_MORE_DATA) to establish that two drives are separate.
    if unsafe {
        GetVolumePathNamesForVolumeNameW(
            id.as_ptr(),
            names.as_mut_ptr(),
            names.len() as u32,
            &mut length,
        )
    } == 0
    {
        return None;
    }
    let drive = *path.to_str()?.as_bytes().first()?;
    Mounts::checked(id, drive, names.get(..length as usize)?)
}

#[cfg(windows)]
fn distinct_volumes(source: &Path, protected: &Path) -> bool {
    // The leaf of a queued deletion may already be gone. Require the
    // containing directory and reject junctions anywhere on either path.
    if super::storage::plain_path(source).is_err()
        || super::storage::plain_path(protected).is_err()
        || !source.parent().is_some_and(Path::is_dir)
        || !protected.is_dir()
    {
        return false;
    }
    let (Some(left), Some(right)) = (fixed_mounts(source), fixed_mounts(protected)) else {
        return false;
    };
    left.disjoint(&right)
}

// An unrelated application's files may live on another local volume behind
// a directory junction. Verify that the mapped path cannot return to this
// volume. This never changes the no-reparse rule on our own directories.
#[cfg(windows)]
fn independent_path(source: &Path) -> bool {
    use std::os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FileAttributeTagInfo,
        GetFileInformationByHandleEx,
    };

    let mut prefix = std::path::PathBuf::new();
    for part in source.components() {
        prefix.push(part);
        // A drive prefix without its root would refer to a per-drive cwd.
        if !prefix.is_absolute() {
            continue;
        }
        let info = match std::fs::symlink_metadata(&prefix) {
            Ok(info) => info,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
            Err(_) => return false,
        };
        if info.file_attributes() & 0x400 == 0 {
            continue;
        }
        if info.file_attributes() & FILE_ATTRIBUTE_DIRECTORY == 0 || prefix == source {
            return false;
        }
        let Ok(pin) = std::fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&prefix)
        else {
            return false;
        };
        const MOUNT_POINT: u32 = 0xa0000003;
        let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
        if unsafe {
            GetFileInformationByHandleEx(
                pin.as_raw_handle(),
                FileAttributeTagInfo,
                (&raw mut tag).cast(),
                std::mem::size_of_val(&tag) as u32,
            )
        } == 0
            || tag.ReparseTag != MOUNT_POINT
        {
            return false;
        }
        let Ok(target) = std::fs::read_link(&prefix) else {
            return false;
        };
        let Some(target) = target.to_str() else {
            return false;
        };
        let target = target.strip_prefix(r"\\?\").unwrap_or(target);
        if !local_path(target) {
            return false;
        }
        let target = Path::new(target);
        let (Some(from), Some(to)) = (volume(source), volume(target)) else {
            return false;
        };
        if from == to {
            return false;
        }
        let Ok(rest) = source.strip_prefix(&prefix) else {
            return false;
        };
        return super::storage::plain_path(&target.join(rest)).is_ok()
            && target.is_dir()
            && prefix.canonicalize().is_ok_and(|actual| {
                target
                    .canonicalize()
                    .is_ok_and(|expected| actual == expected)
            });
    }
    true
}

pub(super) fn unrelated_deletions(bytes: &[u8], protected: &[&Path]) -> bool {
    let (pairs, remainder) = bytes.as_chunks::<2>();
    if bytes.len() > 65536 || !remainder.is_empty() || protected.is_empty() {
        return false;
    }
    if bytes.iter().all(|byte| *byte == 0) {
        return true;
    }
    let units: Vec<_> = pairs.iter().copied().map(u16::from_le_bytes).collect();
    let Ok(value) = String::from_utf16(&units) else {
        return false;
    };
    let Some(mut pairs) = value.strip_suffix('\0') else {
        return false;
    };
    while !pairs.is_empty() {
        let Some((encoded, tail)) = pairs.split_once('\0') else {
            return false;
        };
        // Require an explicit empty destination as well as the list terminator.
        let Some(rest) = tail.strip_prefix('\0') else {
            return false;
        };
        pairs = rest;
        let Some(source) = [r"\??\", r"*1\??\", r"*2\??\"]
            .into_iter()
            .find_map(|prefix| encoded.strip_prefix(prefix))
        else {
            return false;
        };
        if !local_path(source)
            || !protected.iter().all(|root| {
                root.to_str()
                    .is_some_and(|s| local_path(s) && separate(source, s))
            })
        {
            return false;
        }
        #[cfg(windows)]
        if !independent_path(Path::new(source)) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accepts(text: &str) -> bool {
        let bytes: Vec<_> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        unrelated_deletions(
            &bytes,
            &[
                Path::new(r"C:\Test\Programs\LightImageTool"),
                Path::new(r"C:\Test\LightImageTool"),
                Path::new(r"C:\Start\Programs"),
            ],
        )
    }
    #[test]
    fn delete_list_keeps_empty_destinations() {
        assert!(accepts("\0\0"));
        assert!(accepts(
            "*2\\??\\C:\\Test\\Other\\a.js\0\0*1\\??\\C:\\Test\\Other\\b.dll\0\0\0"
        ));
        assert!(accepts("\\??\\C:\\Test\\LightImageTool2\\old.exe\0\0\0"));
        assert!(!accepts(
            "\\??\\C:\\Test\\Other\\a\0\0\\??\\C:\\tEst\\LightImageTool\\a\0\0\0"
        ));
    }

    #[cfg(windows)]
    #[test]
    fn distinct_letters_need_complete_nonoverlapping_mount_evidence() {
        let mounts = |id, drive, list: &str| {
            Mounts::checked([id; 64], drive, &list.encode_utf16().collect::<Vec<_>>())
        };
        let system = mounts(1, b'C', "C:\\\0X:\\\0\0").unwrap();
        assert!(system.disjoint(&mounts(2, b'd', "D:\\\0\0").unwrap()));
        assert!(!system.disjoint(&mounts(1, b'D', "D:\\\0\0").unwrap()));
        assert!(!system.disjoint(&mounts(2, b'D', "D:\\\0x:\\\0\0").unwrap()));
        assert!(mounts(2, b'D', "D:\\mounted\\\0\0").is_none());
        assert!(mounts(2, b'D', "D:\\\0").is_none());
        assert!(mounts(2, b'D', "D:\\\0\0X:\\\0\0").is_none());
    }

    #[cfg(windows)]
    #[test]
    fn separate_fixed_drive_accepts_only_verified_unrelated_deletes() {
        let temp = tempfile::tempdir().unwrap();
        let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let other = temp.path().join("obsolete.tmp");
        let accepts = |file: &Path, destination: &str, protected: &[&Path]| {
            let value = format!("\\??\\{}\0{destination}\0\0", file.display());
            let bytes: Vec<_> = value.encode_utf16().flat_map(u16::to_le_bytes).collect();
            unrelated_deletions(&bytes, protected)
        };
        assert!(!accepts(&other, "", &[temp.path()]));
        if system.components().next() != temp.path().components().next() {
            // On a multi-volume runner the parent exists, but a scheduled
            // delete may refer to a file which was already removed.
            assert!(accepts(&other, "", &[&system]));
            std::fs::write(&other, b"fixture").unwrap();
            assert!(accepts(&other, "", &[&system]));
            assert!(!accepts(&other, "", &[&system, temp.path()]));
            assert!(!accepts(&other, r"\??\C:\new", &[&system]));
            assert!(!accepts(
                &temp.path().join("missing").join("file"),
                "",
                &[&system]
            ));
        }
    }

    #[test]
    fn pending_replacements_aliases_and_protected_paths_defer() {
        for name in [
            r"C:\Test",
            r"C:\Test\programs\LIGHTIMAGETOOL",
            r"C:\Start\Programs\app.lnk",
            r"C:\Test\LIGHTI~1\d",
            r"C:\Test\Programs\Other\..\x",
            r"C:\Test.\Other",
            r"C:\Test\Other:d",
            r"\Device\HarddiskVolume1\foo",
            r"D:\Other\file",
            r"C:\\Test\Other",
            r"C:\Test\LıghtImageTool\a",
            r"C:\a/b",
        ] {
            assert!(!accepts(&format!("\\??\\{name}\0\0\0")), "{name}");
        }
        for text in [
            "\\??\\C:\\Test\\Other\0\\??\\C:\\Second\0\0",
            "\\??\\C:\\Test\\Other\0\0",
            "\\??\\C:\\Test\\Other\0",
            "*3\\??\\C:\\Test\\Other\0\0\0",
            "other\0\0\0",
            "\0x\0\0\0",
        ] {
            assert!(!accepts(text));
        }
        let root = Path::new(r"C:\Test");
        assert!(!unrelated_deletions(&[0], &[root]));
        assert!(!unrelated_deletions(&[0, 216, 0, 0], &[root]));
        assert!(!unrelated_deletions(&vec![0; 65538], &[root]));
    }
}
