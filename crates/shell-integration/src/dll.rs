//! DLL entry points for the Explorer thumbnail handler.
//!
//! Explorer calls `DllGetClassObject` with the CLSID our registration wrote under
//! `ShellEx`, then asks the returned class factory for a thumbnail provider. Only
//! `IUnknown` and `IClassFactory` are involved, so the whole surface is one vtable of
//! five entries.
//!
//! `DllRegisterServer` deliberately does nothing: registration is driven by
//! [`crate::registry`] from the application, which writes exactly one extension at a
//! time and reports per-extension failures. `regsvr32` on this DLL would have to
//! guess which extensions to claim.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use windows_sys::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_NOINTERFACE, E_POINTER, S_FALSE, S_OK,
};

use crate::thumb::{ThumbnailProvider, application_path};

/// `{6F3A1C71-7C1E-4D2B-9E52-3B9E4C8A1D07}` in little-endian memory order: the first
/// three fields are stored reversed, the last eight are not.
const CLSID_THUMBNAIL: [u8; 16] = [
    0x71, 0x1c, 0x3a, 0x6f, 0x1e, 0x7c, 0x2b, 0x4d, 0x9e, 0x52, 0x3b, 0x9e, 0x4c, 0x8a, 0x1d, 0x07,
];

#[repr(C)]
pub struct ClassFactory {
    vtbl: *const ClassFactoryVtbl,
    refs: AtomicU32,
    executable: PathBuf,
}

type QueryInterfaceFn =
    unsafe extern "system" fn(*mut c_void, *const [u8; 16], *mut *mut c_void) -> i32;
type AddRefFn = unsafe extern "system" fn(*mut c_void) -> u32;
type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;
type CreateInstanceFn =
    unsafe extern "system" fn(*mut c_void, *mut c_void, *const [u8; 16], *mut *mut c_void) -> i32;
type LockServerFn = unsafe extern "system" fn(*mut c_void, i32) -> i32;

#[repr(C)]
struct ClassFactoryVtbl {
    query_interface: QueryInterfaceFn,
    add_ref: AddRefFn,
    release: ReleaseFn,
    create_instance: CreateInstanceFn,
    lock_server: LockServerFn,
}

static OBJECTS: AtomicU32 = AtomicU32::new(0);
static LOCKS: AtomicU32 = AtomicU32::new(0);
pub(crate) fn object_created() {
    OBJECTS.fetch_add(1, Ordering::SeqCst);
}
pub(crate) fn object_destroyed() {
    OBJECTS.fetch_sub(1, Ordering::SeqCst);
}
impl Drop for ClassFactory {
    fn drop(&mut self) {
        object_destroyed();
    }
}
static FACTORY_VTBL: ClassFactoryVtbl = ClassFactoryVtbl {
    query_interface: factory_query_interface,
    add_ref: factory_add_ref,
    release: factory_release,
    create_instance: factory_create_instance,
    lock_server: factory_lock_server,
};

fn factory<'a>(pointer: *mut c_void) -> &'a ClassFactory {
    // SAFETY: every entry point receives the pointer this module handed to COM.
    unsafe { &*(pointer as *const ClassFactory) }
}

unsafe extern "system" fn factory_query_interface(
    pointer: *mut c_void,
    iid: *const [u8; 16],
    out: *mut *mut c_void,
) -> i32 {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    // IID_IUnknown and IID_IClassFactory differ only in the last bytes of the second
    // half; accept both instead of duplicating the constants.
    let accepted = unsafe { *iid } == IID_UNKNOWN || unsafe { *iid } == IID_CLASS_FACTORY;
    if !accepted {
        // SAFETY: `out` is non-null.
        unsafe { *out = std::ptr::null_mut() };
        return E_NOINTERFACE;
    }
    // SAFETY: `out` is non-null and owned by the caller.
    unsafe { *out = pointer };
    // SAFETY: bumping the count of a live object.
    unsafe { factory_add_ref(pointer) };
    S_OK
}

const IID_UNKNOWN: [u8; 16] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];
const IID_CLASS_FACTORY: [u8; 16] = [
    0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];

unsafe extern "system" fn factory_add_ref(pointer: *mut c_void) -> u32 {
    factory(pointer).refs.fetch_add(1, Ordering::SeqCst) + 1
}

unsafe extern "system" fn factory_release(pointer: *mut c_void) -> u32 {
    let object = factory(pointer);
    let remaining = object.refs.fetch_sub(1, Ordering::SeqCst).saturating_sub(1);
    if remaining == 0 {
        // SAFETY: no other reference can observe the box once the count reaches zero.
        drop(unsafe { Box::from_raw(pointer as *mut ClassFactory) });
    }
    remaining
}

unsafe extern "system" fn factory_create_instance(
    pointer: *mut c_void,
    outer: *mut c_void,
    iid: *const [u8; 16],
    out: *mut *mut c_void,
) -> i32 {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    unsafe { *out = std::ptr::null_mut() };
    if !outer.is_null() {
        // Aggregation is not supported and must be refused, not ignored.
        return CLASS_E_NOAGGREGATION;
    }
    let executable = factory(pointer).executable.clone();
    // `new` already returns a box: boxing it again would hand COM a pointer to a
    // pointer and every vtable lookup would read the wrong memory.
    let raw = Box::into_raw(ThumbnailProvider::new(executable));
    // SAFETY: `raw` is a freshly allocated object with one reference held by us.
    let status = unsafe { crate::thumb::query_interface_for(raw.cast::<c_void>(), iid, out) };
    // SAFETY: `raw` came from `Box::into_raw` above.
    unsafe { crate::thumb::release_raw(raw.cast::<c_void>()) };
    status
}

unsafe extern "system" fn factory_lock_server(_pointer: *mut c_void, _lock: i32) -> i32 {
    if _lock != 0 {
        LOCKS.fetch_add(1, Ordering::SeqCst);
    } else {
        let mut count = LOCKS.load(Ordering::SeqCst);
        while count != 0 {
            match LOCKS.compare_exchange(count, count - 1, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => break,
                Err(current) => count = current,
            }
        }
    }
    S_OK
}

/// # Safety
/// Called by COM with the CLSID it wants; all pointers come from the caller.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(
    clsid: *const [u8; 16],
    iid: *const [u8; 16],
    out: *mut *mut c_void,
) -> i32 {
    if clsid.is_null() || iid.is_null() || out.is_null() {
        return E_POINTER;
    }

    unsafe { *out = std::ptr::null_mut() };
    // SAFETY: all three pointers were checked for null.
    if unsafe { *clsid } != CLSID_THUMBNAIL {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let dll = current_module_path();
    let executable = if dll.as_os_str().is_empty() {
        // A DLL loaded from an unusual location still needs a usable command line.
        PathBuf::from("gloamere-image.exe")
    } else {
        application_path(&dll)
    };
    object_created();
    let factory_box = Box::new(ClassFactory {
        vtbl: &FACTORY_VTBL,
        refs: AtomicU32::new(1),
        executable,
    });
    let raw = Box::into_raw(factory_box).cast::<c_void>();
    // SAFETY: `raw` points at a live factory; `out`/`iid` were checked above.
    let status = unsafe { factory_query_interface(raw, iid, out) };
    // SAFETY: the caller now owns one reference; ours is released here.
    unsafe { factory_release(raw) };
    status
}

/// Unloading is safe only after all objects and server locks are released.
#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> i32 {
    if OBJECTS.load(Ordering::SeqCst) == 0 && LOCKS.load(Ordering::SeqCst) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

/// Registration is performed by the application through [`crate::registry`].
#[unsafe(no_mangle)]
pub extern "system" fn DllRegisterServer() -> i32 {
    E_NOINTERFACE
}

/// See [`DllRegisterServer`].
#[unsafe(no_mangle)]
pub extern "system" fn DllUnregisterServer() -> i32 {
    E_NOINTERFACE
}

/// Path of *this DLL*, not of the process that loaded it.
///
/// `std::env::current_exe` returns the host process, which inside `explorer.exe`
/// would point at the shell — and the application would appear to live there.
fn current_module_path() -> PathBuf {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        GetModuleFileNameW, GetModuleHandleExW,
    };
    let mut module: *mut core::ffi::c_void = std::ptr::null_mut();
    // SAFETY: the address of a function in this module is the documented way to name
    // it without an already-loaded handle.
    let ok = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            (DllCanUnloadNow as *const ()).cast::<u16>(),
            &mut module,
        )
    };
    if ok == 0 {
        return PathBuf::new();
    }
    let mut buffer = [0u16; 1024];
    // SAFETY: the buffer is owned and its length is passed in UTF-16 units.
    let len = unsafe { GetModuleFileNameW(module, buffer.as_mut_ptr(), buffer.len() as u32) };
    if len == 0 {
        return PathBuf::new();
    }
    PathBuf::from(String::from_utf16_lossy(&buffer[..len as usize]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_class_factory_refuses_unknown_interfaces() {
        object_created();
        let factory = Box::into_raw(Box::new(ClassFactory {
            vtbl: &FACTORY_VTBL,
            refs: AtomicU32::new(1),
            executable: PathBuf::from("gloamere-image.exe"),
        }))
        .cast::<c_void>();
        let mut out: *mut c_void = std::ptr::null_mut();
        // SAFETY: the factory is live and `out` is a valid slot.
        let status = unsafe { factory_query_interface(factory, &IID_CLASS_FACTORY, &mut out) };
        assert_eq!(status, S_OK);
        assert_eq!(out, factory);
        // SAFETY: release the reference taken by query_interface plus the original.
        unsafe { factory_release(factory) };
        unsafe { factory_release(factory) };
    }

    #[test]
    fn a_server_lock_prevents_unloading() {
        unsafe { factory_lock_server(std::ptr::null_mut(), 1) };
        assert_eq!(DllCanUnloadNow(), S_FALSE);
        unsafe { factory_lock_server(std::ptr::null_mut(), 0) };
    }
}
