//! The Win32 side of shell integration: `HKCU\Software\Classes` only.
//!
//! Everything here runs as the current user. Writing associations under
//! `HKEY_CURRENT_USER` instead of `HKEY_CLASSES_ROOT` is what keeps this feature
//! free of elevation prompts, and it is also what makes it reversible: deleting the
//! key we created restores whatever the machine-level default was.
//!
//! The planner in [`crate::assoc`] decides *what* to change; this module only knows
//! how to read one extension's current owner and how to apply a [`Plan`].

use crate::assoc::{self, ExtensionState, Owner, PROGID_PREFIX, Plan};
use std::ffi::c_void;
use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_INVALID_DATA, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_DWORD, REG_SZ, RegCloseKey,
    RegCreateKeyW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW,
};

const CLASSES_ROOT: &str = r"Software\Classes";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryError {
    pub code: u32,
    pub context: &'static str,
}

impl std::fmt::Display for RegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}失败（Win32 错误 {}）", self.context, self.code)
    }
}

impl std::error::Error for RegistryError {}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ApplyReport {
    pub claimed: Vec<String>,
    pub released: Vec<String>,
    /// Windows refuses some writes while Explorer holds the key open; partial success
    /// is reported instead of failing the whole batch.
    pub failures: Vec<(String, RegistryError)>,
}

impl ApplyReport {
    pub fn fully_succeeded(&self) -> bool {
        self.failures.is_empty()
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Read the state of one extension, normalizing the name first.
pub fn read_state(extension: &str) -> Option<ExtensionState> {
    let extension = assoc::normalize(extension)?;
    Some(ExtensionState {
        open_with: read_owner(&extension),
        extension,
    })
}

/// Read the default value of `Software\Classes\.ext`.
pub fn read_owner(extension: &str) -> Owner {
    let path = wide(&format!(r"{CLASSES_ROOT}\{extension}"));
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: `path` is NUL-terminated and outlives the call; `key` is a valid out
    // pointer. A non-success result leaves `key` unwritten, which we never use.
    let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_READ, &mut key) };
    if status != ERROR_SUCCESS {
        // A missing key and an unreadable key mean the same thing to the planner:
        // we do not own this extension.
        return Owner::Unset;
    }
    let mut buffer = [0u16; 512];
    let mut length = (buffer.len() * 2) as u32;
    let mut kind = 0u32;
    // SAFETY: the buffer is owned and its byte length is passed explicitly; the
    // registry writes at most `length` bytes.
    let status = unsafe {
        RegQueryValueExW(
            key,
            std::ptr::null(),
            std::ptr::null(),
            &mut kind,
            buffer.as_mut_ptr().cast::<u8>(),
            &mut length,
        )
    };
    // SAFETY: the key came from a successful open and is closed exactly once.
    unsafe { RegCloseKey(key) };
    if status != ERROR_SUCCESS || kind != REG_SZ || length < 2 {
        return Owner::Unset;
    }
    let chars = (length as usize / 2).saturating_sub(1).min(buffer.len());
    let value = String::from_utf16_lossy(&buffer[..chars]);
    if value.starts_with(PROGID_PREFIX) {
        Owner::Us
    } else if value.is_empty() {
        Owner::Unset
    } else {
        Owner::Other(value)
    }
}

/// Write a string into the default value of `Software\Classes\<subkey>`.
fn write_default(subkey: &str, value: &str) -> Result<(), RegistryError> {
    let path = wide(&format!(r"{CLASSES_ROOT}\{subkey}"));
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: `path` is NUL-terminated; `key` is a valid out pointer. A non-success
    // result leaves `key` unwritten, which is never used.
    let status = unsafe { RegCreateKeyW(HKEY_CURRENT_USER, path.as_ptr(), &mut key) };
    if status != ERROR_SUCCESS {
        return Err(RegistryError {
            code: status,
            context: "创建注册表项",
        });
    }
    let data = wide(value);
    // SAFETY: `data` is a NUL-terminated UTF-16 buffer whose byte length is passed.
    let status = unsafe {
        RegSetValueExW(
            key,
            std::ptr::null(),
            0,
            REG_SZ,
            data.as_ptr().cast::<u8>(),
            (data.len() * 2) as u32,
        )
    };
    // SAFETY: the key came from a successful create and is closed exactly once.
    unsafe { RegCloseKey(key) };
    if status != ERROR_SUCCESS {
        return Err(RegistryError {
            code: status,
            context: "写入注册表值",
        });
    }
    Ok(())
}

fn delete_tree(subkey: &str) -> Result<(), RegistryError> {
    let path = wide(&format!(r"{CLASSES_ROOT}\{subkey}"));
    // SAFETY: `path` is NUL-terminated; deleting a missing key reports "not found",
    // which is treated as success by the caller.
    let status = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, path.as_ptr()) };
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(RegistryError {
            code: status,
            context: "删除注册表项",
        })
    }
}

/// Bind `extension` to this application: the ProgID default value plus the ProgID's
/// own open command, so double-click works immediately.
pub fn claim(extension: &str, executable: &str) -> Result<(), RegistryError> {
    let normalized = assoc::normalize(extension).ok_or(RegistryError {
        code: 0,
        context: "扩展名不合法",
    })?;
    let prog_id = assoc::prog_id(&normalized).expect("normalized extension yields a ProgID");
    write_default(&normalized, &prog_id)?;
    write_default(&format!(r"{prog_id}\DefaultIcon"), executable)?;
    write_default(
        &format!(r"{prog_id}\shell\open\command"),
        &format!("\"{executable}\" \"%1\""),
    )
}

/// Remove our binding for `extension`, leaving a foreign owner untouched.
pub fn release(extension: &str) -> Result<(), RegistryError> {
    let normalized = assoc::normalize(extension).ok_or(RegistryError {
        code: 0,
        context: "扩展名不合法",
    })?;
    if read_owner(&normalized) != Owner::Us {
        return Ok(());
    }
    let prog_id = assoc::prog_id(&normalized).expect("normalized extension yields a ProgID");
    delete_tree(&normalized)?;
    delete_tree(&prog_id)?;
    Ok(())
}

/// Apply a plan. Per-extension failures are collected rather than aborting, because
/// one locked key must not leave the rest of the selection unapplied.
pub fn apply(plan: &Plan, executable: &str) -> ApplyReport {
    let mut report = ApplyReport::default();
    for (extension, _displaced) in &plan.claim {
        match claim(extension, executable) {
            Ok(()) => report.claimed.push(extension.clone()),
            Err(error) => report.failures.push((extension.clone(), error)),
        }
    }
    for extension in &plan.release {
        match release(extension) {
            Ok(()) => report.released.push(extension.clone()),
            Err(error) => report.failures.push((extension.clone(), error)),
        }
    }
    if !report.claimed.is_empty() || !report.released.is_empty() {
        notify_shell();
    }
    report
}

/// Explorer's thumbnail-handler value name under `ShellEx`.
const THUMBNAIL_HANDLER: &str = "{E357FCCD-A995-4576-B01F-234630154E96}";

fn write_named(subkey: &str, name: &str, value: &str) -> Result<(), RegistryError> {
    if name.is_empty() {
        return write_default(subkey, value);
    }
    let path = wide(&format!(r"{CLASSES_ROOT}\{subkey}"));
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: `path` is NUL-terminated; `key` is a valid out pointer.
    let status = unsafe { RegCreateKeyW(HKEY_CURRENT_USER, path.as_ptr(), &mut key) };
    if status != ERROR_SUCCESS {
        return Err(RegistryError {
            code: status,
            context: "创建注册表项",
        });
    }
    let name = wide(name);
    let data = wide(value);
    // SAFETY: both buffers are NUL-terminated and their lengths are passed in bytes.
    let status = unsafe {
        RegSetValueExW(
            key,
            name.as_ptr(),
            0,
            REG_SZ,
            data.as_ptr().cast::<u8>(),
            (data.len() * 2) as u32,
        )
    };
    // SAFETY: the key came from a successful create and is closed exactly once.
    unsafe { RegCloseKey(key) };
    if status != ERROR_SUCCESS {
        return Err(RegistryError {
            code: status,
            context: "写入注册表值",
        });
    }
    Ok(())
}

/// CLSID currently handling thumbnails for `extension`, if any.
pub fn thumbnail_owner(extension: &str) -> Result<Owner, RegistryError> {
    let normalized = assoc::normalize(extension).ok_or(RegistryError {
        code: 0,
        context: "扩展名不合法",
    })?;
    read_thumbnail_owner(
        HKEY_CURRENT_USER,
        &format!(r"{CLASSES_ROOT}\{normalized}\ShellEx\{THUMBNAIL_HANDLER}"),
    )
}

fn read_thumbnail_owner(root: HKEY, path: &str) -> Result<Owner, RegistryError> {
    let path = wide(path);
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: `path` is NUL-terminated; `key` is a valid out pointer.
    let status = unsafe { RegOpenKeyExW(root, path.as_ptr(), 0, KEY_READ, &mut key) };
    if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        return Ok(Owner::Unset);
    }
    if status != ERROR_SUCCESS {
        return Err(RegistryError {
            code: status,
            context: "读取缩略图注册项",
        });
    }
    let mut buffer = [0u16; 128];
    let mut length = (buffer.len() * 2) as u32;
    let mut kind = 0u32;
    // SAFETY: the buffer is owned and its byte length is passed explicitly.
    let status = unsafe {
        RegQueryValueExW(
            key,
            std::ptr::null(),
            std::ptr::null(),
            &mut kind,
            buffer.as_mut_ptr().cast::<u8>(),
            &mut length,
        )
    };
    // SAFETY: the key came from a successful open and is closed exactly once.
    unsafe { RegCloseKey(key) };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(Owner::Unset);
    }
    if status != ERROR_SUCCESS {
        return Err(RegistryError {
            code: status,
            context: "读取缩略图注册值",
        });
    }
    if kind != REG_SZ || length < 2 || length as usize > std::mem::size_of_val(&buffer) {
        return Err(RegistryError {
            code: ERROR_INVALID_DATA,
            context: "缩略图注册值格式无效",
        });
    }
    let chars = (length as usize / 2).saturating_sub(1).min(buffer.len());
    let value = String::from_utf16_lossy(&buffer[..chars]);
    if value.eq_ignore_ascii_case(assoc::THUMBNAIL_CLSID) {
        Ok(Owner::Us)
    } else if value.is_empty() {
        Ok(Owner::Unset)
    } else {
        Ok(Owner::Other(value))
    }
}

/// Point Explorer's thumbnail handler for `extension` at our in-proc server.
pub fn register_thumbnail(extension: &str, dll: &str) -> Result<(), RegistryError> {
    let normalized = assoc::normalize(extension).ok_or(RegistryError {
        code: 0,
        context: "扩展名不合法",
    })?;
    if !assoc::needs_thumbnail_handler(&normalized) {
        return Err(RegistryError {
            code: ERROR_INVALID_DATA,
            context: "此格式没有可用的缩略图解码器",
        });
    }
    // The registration may have changed since the settings page was opened.
    if matches!(thumbnail_owner(&normalized)?, Owner::Other(_)) {
        return Err(RegistryError {
            code: ERROR_INVALID_DATA,
            context: "其他程序已提供缩略图，已保留原设置",
        });
    }
    register_thumbnail_class(&format!(r"CLSID\{}", assoc::THUMBNAIL_CLSID), dll)?;
    write_default(
        &format!(r"{normalized}\ShellEx\{THUMBNAIL_HANDLER}"),
        assoc::THUMBNAIL_CLSID,
    )
}

fn register_thumbnail_class(class: &str, dll: &str) -> Result<(), RegistryError> {
    write_named(class, "", "gloamere-image thumbnail provider")?;
    write_named(&format!(r"{class}\InprocServer32"), "", dll)?;
    write_named(
        &format!(r"{class}\InprocServer32"),
        "ThreadingModel",
        "Apartment",
    )?;
    // File-only initialization needs the SDK-documented in-process activation.
    // Image decoding still runs exclusively in our disposable child process.
    let path = wide(&format!(r"{CLASSES_ROOT}\{class}"));
    let mut key = std::ptr::null_mut();
    // SAFETY: the class key was created above and all buffers are terminated.
    let status =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_SET_VALUE, &mut key) };
    if status != ERROR_SUCCESS {
        return Err(RegistryError {
            code: status,
            context: "打开缩略图类注册项",
        });
    }
    let name = wide("DisableProcessIsolation");
    let value = 1u32.to_le_bytes();
    // SAFETY: four bytes encode one REG_DWORD; the key is owned and closed once.
    let status = unsafe {
        RegSetValueExW(
            key,
            name.as_ptr(),
            0,
            REG_DWORD,
            value.as_ptr(),
            value.len() as u32,
        )
    };
    unsafe { RegCloseKey(key) };
    if status != ERROR_SUCCESS {
        return Err(RegistryError {
            code: status,
            context: "设置缩略图文件初始化",
        });
    }
    Ok(())
}

/// Remove our thumbnail handler for `extension`, leaving a foreign one alone.
pub fn unregister_thumbnail(extension: &str) -> Result<(), RegistryError> {
    let Some(normalized) = assoc::normalize(extension) else {
        return Ok(());
    };
    if thumbnail_owner(&normalized)? != Owner::Us {
        return Ok(());
    }
    remove_owned_handler(&format!(r"{normalized}\ShellEx\{THUMBNAIL_HANDLER}"))
}

fn remove_owned_handler(subkey: &str) -> Result<(), RegistryError> {
    let path = format!(r"{CLASSES_ROOT}\{subkey}");
    if read_thumbnail_owner(HKEY_CURRENT_USER, &path)? != Owner::Us {
        return Ok(());
    }
    let mut key = std::ptr::null_mut();
    let path = wide(&path);
    // SAFETY: the subkey is NUL-terminated and the returned handle is closed once.
    let status =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_SET_VALUE, &mut key) };
    if status != ERROR_SUCCESS {
        return Err(RegistryError {
            code: status,
            context: "无法打开缩略图注册项",
        });
    }
    // Delete only our default value. A third party can own sibling values and subkeys.
    let status = unsafe { RegDeleteValueW(key, std::ptr::null()) };
    unsafe { RegCloseKey(key) };
    if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
        return Err(RegistryError {
            code: status,
            context: "无法移除缩略图注册值",
        });
    }
    Ok(())
}

/// Tell Explorer that associations changed without forcing a restart.
pub fn notify_shell() {
    use windows_sys::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
    // SAFETY: the association-changed notification takes no item list; the null
    // pointers are the documented form for this event.
    unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED as i32,
            SHCNF_IDLIST,
            std::ptr::null::<c_void>(),
            std::ptr::null::<c_void>(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_registry_read_failure_is_not_reported_as_an_absent_handler() {
        let result =
            read_thumbnail_owner(std::ptr::null_mut(), r"Software\Classes\does-not-matter");
        assert!(
            result.is_err(),
            "invalid registry handles must remain errors"
        );
        assert!(thumbnail_owner("invalid/extension").is_err());
    }

    #[test]
    fn uninstall_only_removes_a_matching_provider_value_from_an_isolated_key() {
        let key = format!(
            "GloamereImage.Test.{}.{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        struct Cleanup(String);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                delete_tree(&self.0).unwrap();
            }
        }
        let _cleanup = Cleanup(key.clone());
        let path = format!(r"{CLASSES_ROOT}\{key}");
        write_default(&key, "unrelated").unwrap();
        remove_owned_handler(&key).unwrap();
        assert_eq!(
            read_thumbnail_owner(HKEY_CURRENT_USER, &path).unwrap(),
            Owner::Other("unrelated".into())
        );
        write_default(&key, assoc::THUMBNAIL_CLSID).unwrap();
        write_default(&format!(r"{key}\other"), "preserved").unwrap();
        remove_owned_handler(&key).unwrap();
        assert_eq!(
            read_thumbnail_owner(HKEY_CURRENT_USER, &path).unwrap(),
            Owner::Unset
        );
        assert_eq!(
            read_thumbnail_owner(HKEY_CURRENT_USER, &format!(r"{path}\other")).unwrap(),
            Owner::Other("preserved".into())
        );
    }

    #[test]
    fn threading_model_does_not_overwrite_the_dll_default_value() {
        let key = format!(
            "GloamereImage.Test.{}.{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        struct Cleanup(String);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                delete_tree(&self.0).expect("remove isolated test key");
            }
        }
        let _cleanup = Cleanup(key.clone());
        register_thumbnail_class(&key, r"F:\example\gloamere_shell.dll").unwrap();
        let path = format!(r"{key}\InprocServer32");
        write_named(&path, "", r"F:\example\gloamere_shell.dll").unwrap();
        write_named(&path, "ThreadingModel", "Apartment").unwrap();
        let path = wide(&format!(r"{CLASSES_ROOT}\{path}"));
        let mut handle = std::ptr::null_mut();
        assert_eq!(
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_READ, &mut handle) },
            ERROR_SUCCESS
        );
        let mut buffer = [0u16; 256];
        let mut length = std::mem::size_of_val(&buffer) as u32;
        let status = unsafe {
            RegQueryValueExW(
                handle,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut length,
            )
        };
        unsafe { RegCloseKey(handle) };
        assert_eq!(status, ERROR_SUCCESS);
        assert_eq!(
            String::from_utf16_lossy(&buffer[..length as usize / 2 - 1]),
            r"F:\example\gloamere_shell.dll"
        );
        let path = wide(&format!(r"{CLASSES_ROOT}\{key}"));
        assert_eq!(
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_READ, &mut handle) },
            ERROR_SUCCESS
        );
        let mut value = 0u32;
        let mut length = 4;
        let mut kind = 0;
        let name = wide("DisableProcessIsolation");
        let status = unsafe {
            RegQueryValueExW(
                handle,
                name.as_ptr(),
                std::ptr::null(),
                &mut kind,
                std::ptr::from_mut(&mut value).cast(),
                &mut length,
            )
        };
        unsafe { RegCloseKey(handle) };
        assert_eq!(
            status, ERROR_SUCCESS,
            "file initialization requires the documented isolation opt-out"
        );
        assert_eq!(kind, REG_DWORD);
        assert_eq!(value, 1);
    }
}
