//! Explorer thumbnail handler.
//!
//! Explorer asks an in-proc COM server for a bitmap of a given size. That server runs
//! inside `explorer.exe`, so anything it does wrong takes the desktop with it. The
//! rule here is therefore blunt: **this DLL never decodes anything**. It spawns the
//! application with `--thumbnail <path> <edge> <out.bmp>`, waits for the file, and
//! converts the result to an `HBITMAP`. A decoder crash, a hang, or a memory blow-up
//! kills a child process we can time out, not the shell.
//!
//! The COM surface is the minimum Explorer accepts for a thumbnail provider:
//! `IUnknown`, `IInitializeWithFile`, `IThumbnailProvider`. Pointer identity,
//! reference counting and vtable order are the whole game here; the layout below is
//! the one documented by `thumbcache.h`.

#![cfg(windows)]

use std::ffi::{OsString, c_void};
use std::path::{Path, PathBuf};
use std::time::Duration;

use windows_sys::Win32::Foundation::{E_NOINTERFACE, E_NOTIMPL, E_POINTER, S_OK};
use windows_sys::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, CreateDIBSection, DIB_RGB_COLORS, DeleteObject, HBITMAP,
};

/// `IID_IUnknown`.
const IID_IUNKNOWN: Guid = Guid {
    data1: 0x0000_0000,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};
/// `IID_IInitializeWithFile` — `{b7d14566-0509-4cce-a71f-0a554233bd9b}`.
///
/// Taken from `propsys.h` + `propsys.lib` in the Windows SDK rather than from memory:
/// a wrong IID makes Explorer's `QueryInterface` fail silently and the handler never
/// receives a path.
const IID_INITIALIZE_WITH_FILE: Guid = Guid {
    data1: 0xb7d1_4566,
    data2: 0x0509,
    data3: 0x4cce,
    data4: [0xa7, 0x1f, 0x0a, 0x55, 0x42, 0x33, 0xbd, 0x9b],
};
/// `IID_IThumbnailProvider` — `{e357fccd-a995-4576-b01f-234630154e96}`.
const IID_THUMBNAIL_PROVIDER: Guid = Guid {
    data1: 0xe357_fccd,
    data2: 0xa995,
    data3: 0x4576,
    data4: [0xb0, 0x1f, 0x23, 0x46, 0x30, 0x15, 0x4e, 0x96],
};

/// `WTSAT_ARGB`: the bitmap carries a real alpha channel.
const WTSAT_ARGB: u32 = 2;

/// A child that outlives this budget is killed and the thumbnail is refused.
const THUMBNAIL_TIMEOUT: Duration = Duration::from_secs(8);

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

/// One provider instance. The vtable pointer must stay first: COM casts the interface
/// pointer to the interface header, which stores its owning provider.
#[repr(C)]
pub struct ThumbnailProvider {
    initializer: Interface,
    thumbnail: Interface,
    refs: std::sync::atomic::AtomicU32,
    source: std::sync::Mutex<Option<PathBuf>>,
    executable: PathBuf,
}

type QueryInterfaceFn =
    unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32;
type AddRefFn = unsafe extern "system" fn(*mut c_void) -> u32;
type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;
type InitializeFn = unsafe extern "system" fn(*mut c_void, *const u16, u32) -> i32;
// IThumbnailProvider::GetThumbnail(UINT cx, HBITMAP *phbmp, WTS_ALPHATYPE *pdwAlpha):
// no window handle — an extra parameter here would shift every argument on x64.
type GetThumbnailFn = unsafe extern "system" fn(*mut c_void, u32, *mut HBITMAP, *mut u32) -> i32;

// The headers share a layout, but each interface has its own SDK vtable.
#[repr(C)]
struct Interface {
    vtbl: *const c_void,
    owner: *mut ThumbnailProvider,
}
#[repr(C)]
struct InitializeVtbl {
    query_interface: QueryInterfaceFn,
    add_ref: AddRefFn,
    release: ReleaseFn,
    initialize: InitializeFn,
}
#[repr(C)]
struct ThumbnailVtbl {
    query_interface: QueryInterfaceFn,
    add_ref: AddRefFn,
    release: ReleaseFn,
    get_thumbnail: GetThumbnailFn,
}
static INITIALIZE_VTBL: InitializeVtbl = InitializeVtbl {
    query_interface,
    add_ref,
    release,
    initialize,
};
static THUMBNAIL_VTBL: ThumbnailVtbl = ThumbnailVtbl {
    query_interface,
    add_ref,
    release,
    get_thumbnail,
};
fn this<'a>(pointer: *mut c_void) -> &'a ThumbnailProvider {
    // SAFETY: COM receives only headers belonging to a live provider.
    unsafe { &*(*(pointer.cast::<Interface>())).owner }
}

unsafe extern "system" fn query_interface(
    pointer: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `out` is non-null and the caller owns the slot.
    unsafe { *out = std::ptr::null_mut() };
    if iid.is_null() {
        return E_POINTER;
    }
    // SAFETY: `iid` is non-null by the check above.
    let requested = unsafe { iid.read_unaligned() };
    if requested != IID_IUNKNOWN
        && requested != IID_INITIALIZE_WITH_FILE
        && requested != IID_THUMBNAIL_PROVIDER
    {
        return E_NOINTERFACE;
    }
    unsafe { add_ref(pointer) };
    let provider = this(pointer);
    let interface = if requested == IID_THUMBNAIL_PROVIDER {
        &provider.thumbnail
    } else {
        &provider.initializer
    };
    // SAFETY: interface headers stay at stable addresses until the last release.
    unsafe { *out = std::ptr::from_ref(interface).cast_mut().cast() };
    S_OK
}

unsafe extern "system" fn add_ref(pointer: *mut c_void) -> u32 {
    this(pointer)
        .refs
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        + 1
}

unsafe extern "system" fn release(pointer: *mut c_void) -> u32 {
    let provider = this(pointer);
    let remaining = provider
        .refs
        .fetch_sub(1, std::sync::atomic::Ordering::SeqCst)
        .saturating_sub(1);
    if remaining == 0 {
        // SAFETY: the count reached zero, so no other reference can observe the box.
        drop(unsafe { Box::from_raw((*(pointer.cast::<Interface>())).owner) });
    }
    remaining
}

unsafe extern "system" fn initialize(pointer: *mut c_void, path: *const u16, _mode: u32) -> i32 {
    if path.is_null() {
        return E_POINTER;
    }
    // SAFETY: the shell passes a NUL-terminated path; read it once and copy.
    let source = wide_to_path(path);
    let provider = this(pointer);
    *provider
        .source
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(source);
    S_OK
}

unsafe extern "system" fn get_thumbnail(
    pointer: *mut c_void,
    edge: u32,
    out: *mut HBITMAP,
    alpha: *mut u32,
) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `out` is non-null and owned by the caller.
    unsafe { *out = std::ptr::null_mut() };
    let provider = this(pointer);
    let source = provider
        .source
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    let Some(source) = source else {
        return E_NOTIMPL;
    };
    let Some(bitmap) = render_thumbnail(&provider.executable, &source, edge.clamp(16, 256)) else {
        return E_NOTIMPL;
    };
    // SAFETY: same slot as above; we own it now.
    unsafe { *out = bitmap };
    if !alpha.is_null() {
        // SAFETY: checked non-null; the shell uses this to decide on a shadow.
        unsafe { *alpha = WTSAT_ARGB };
    }
    S_OK
}

/// Run the application headless and turn its BMP into an `HBITMAP`.
fn render_thumbnail(executable: &Path, source: &Path, edge: u32) -> Option<HBITMAP> {
    let directory = tempfile::tempdir().ok()?;
    let scratch = directory.path().join("thumbnail.bmp");
    let mut arguments: Vec<OsString> = vec![
        OsString::from("--thumbnail"),
        source.as_os_str().to_os_string(),
        OsString::from(edge.to_string()),
        scratch.as_os_str().to_os_string(),
    ];
    arguments.shrink_to_fit();
    use std::os::windows::process::CommandExt;
    let mut child = std::process::Command::new(executable)
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .args(&arguments)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + THUMBNAIL_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                break;
            }
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    use std::io::Read;
    let maximum = 54 + 4 * u64::from(edge).pow(2);
    let mut bytes = Vec::new();
    std::fs::File::open(&scratch)
        .ok()?
        .take(maximum + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > maximum {
        return None;
    }
    bitmap_from_bmp(&bytes)
}

/// Build an `HBITMAP` from a 32-bit bottom-up BMP produced by
/// [`gloamere_image::thumbnail`](..).
///
/// Only the one layout we emit is accepted: `BITMAPINFOHEADER`, 32 bits per pixel,
/// positive height. Anything else returns `None` instead of guessing.
pub fn bitmap_from_bmp(bytes: &[u8]) -> Option<HBITMAP> {
    if bytes.len() < 54 || &bytes[0..2] != b"BM" {
        return None;
    }
    let header_size = u32::from_le_bytes(bytes[14..18].try_into().ok()?) as usize;
    if header_size != 40 {
        return None;
    }
    let width = i32::from_le_bytes(bytes[18..22].try_into().ok()?);
    let height = i32::from_le_bytes(bytes[22..26].try_into().ok()?);
    let bits = u16::from_le_bytes(bytes[28..30].try_into().ok()?);
    let offset = u32::from_le_bytes(bytes[10..14].try_into().ok()?) as usize;
    if width <= 0 || height <= 0 || bits != 32 {
        return None;
    }
    let pixels = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if offset < 54
        || bytes[26..28] != 1u16.to_le_bytes()
        || bytes[30..34] != 0u32.to_le_bytes()
        || pixels > u32::MAX as usize
        || bytes.len() < offset.checked_add(pixels)?
    {
        return None;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: 40,
            biWidth: width,
            biHeight: height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: 0, // BI_RGB
            biSizeImage: pixels as u32,
            ..unsafe { std::mem::zeroed() }
        },
        ..unsafe { std::mem::zeroed() }
    };
    let mut bits = std::ptr::null_mut();
    // SAFETY: GDI allocates a 32-bit DIB section of the validated size, preserving alpha.
    let bitmap = unsafe {
        CreateDIBSection(
            std::ptr::null_mut(),
            &info,
            DIB_RGB_COLORS,
            &mut bits,
            std::ptr::null_mut(),
            0,
        )
    };
    if bitmap.is_null() {
        return None;
    }
    // SAFETY: the DIB owns `pixels` writable bytes and the input length was checked.
    unsafe { std::ptr::copy_nonoverlapping(bytes[offset..].as_ptr(), bits.cast(), pixels) };
    Some(bitmap)
}

/// Release a bitmap obtained from [`bitmap_from_bmp`].
///
/// # Safety
/// `bitmap` must come from [`bitmap_from_bmp`] and must not be released twice.
pub unsafe fn delete_bitmap(bitmap: HBITMAP) {
    // SAFETY: the handle came from `CreateDIBSection` and is released exactly once.
    unsafe {
        DeleteObject(bitmap);
    }
}

fn wide_to_path(pointer: *const u16) -> PathBuf {
    let mut length = 0usize;
    // SAFETY: COM passes a NUL-terminated string; the loop stops at the first NUL.
    while unsafe { *pointer.add(length) } != 0 {
        length += 1;
    }
    // SAFETY: `length` counts the characters before the terminator.
    let slice = unsafe { std::slice::from_raw_parts(pointer, length) };
    PathBuf::from(String::from_utf16_lossy(slice))
}

/// Installed launchers are intentionally immutable. The matching runtime knows
/// the latest formats. A flat developer build also supports the launcher entry.
pub fn application_path(dll: &Path) -> PathBuf {
    let runtime = dll.with_file_name("runtime").join("gloamere-image-ui.exe");
    if runtime.is_file() {
        runtime
    } else {
        dll.with_file_name("gloamere-image.exe")
    }
}

impl ThumbnailProvider {
    /// Allocate one provider with a single reference, as COM expects.
    pub fn new(executable: PathBuf) -> Box<Self> {
        let mut provider = Box::new(Self {
            initializer: Interface {
                vtbl: std::ptr::from_ref(&INITIALIZE_VTBL).cast(),
                owner: std::ptr::null_mut(),
            },
            thumbnail: Interface {
                vtbl: std::ptr::from_ref(&THUMBNAIL_VTBL).cast(),
                owner: std::ptr::null_mut(),
            },
            refs: std::sync::atomic::AtomicU32::new(1),
            source: std::sync::Mutex::new(None),
            executable,
        });
        let owner = std::ptr::from_mut(&mut *provider);
        provider.initializer.owner = owner;
        provider.thumbnail.owner = owner;
        crate::dll::object_created();
        provider
    }
}

impl Drop for ThumbnailProvider {
    fn drop(&mut self) {
        crate::dll::object_destroyed();
    }
}

/// Forward a raw 16-byte IID to the provider's `QueryInterface`.
///
/// # Safety
/// `provider` must point at a live [`ThumbnailProvider`] and `iid`/`out` must be
/// readable respectively writable for the duration of the call.
pub unsafe fn query_interface_for(
    provider: *mut c_void,
    iid: *const [u8; 16],
    out: *mut *mut c_void,
) -> i32 {
    // SAFETY: the caller guarantees both pointers; a GUID and this array have the same
    // 16-byte layout, which is why the cast is valid.
    unsafe { query_interface(provider, iid.cast::<Guid>(), out) }
}

/// Drop one reference held by raw pointer.
///
/// # Safety
/// `provider` must come from [`ThumbnailProvider::new`] and be live.
pub unsafe fn release_raw(provider: *mut c_void) {
    // SAFETY: guaranteed by the caller contract.
    unsafe {
        release(provider);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bmp(width: i32, height: i32) -> Vec<u8> {
        let pixels = width as usize * height as usize * 4;
        let mut bytes = Vec::with_capacity(54 + pixels);
        bytes.extend_from_slice(b"BM");
        bytes.extend_from_slice(&((54 + pixels) as u32).to_le_bytes());
        bytes.extend_from_slice(&[0, 0, 0, 0]);
        bytes.extend_from_slice(&54u32.to_le_bytes());
        bytes.extend_from_slice(&40u32.to_le_bytes());
        bytes.extend_from_slice(&width.to_le_bytes());
        bytes.extend_from_slice(&height.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&32u16.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&(pixels as u32).to_le_bytes());
        bytes.extend_from_slice(&[0; 16]);
        bytes.extend(std::iter::repeat_n(0x80u8, pixels));
        bytes
    }

    #[test]
    fn guid_layout_matches_the_wire_format() {
        let thumbnails = IID_THUMBNAIL_PROVIDER;
        assert_eq!(thumbnails.data1, 0xe357_fccd);
        assert_eq!(thumbnails.data2, 0xa995);
        assert_eq!(thumbnails.data3, 0x4576);
        assert_eq!(thumbnails.data4[0], 0xb0);
        assert_eq!(thumbnails.data4[7], 0x96);
    }

    #[test]
    fn the_provider_accepts_the_three_interfaces_explorer_queries() {
        let provider = ThumbnailProvider::new(PathBuf::from("gloamere-image.exe"));
        let raw = Box::into_raw(provider).cast::<c_void>();
        for iid in [
            IID_IUNKNOWN,
            IID_INITIALIZE_WITH_FILE,
            IID_THUMBNAIL_PROVIDER,
        ] {
            let mut out: *mut c_void = std::ptr::null_mut();
            // SAFETY: `raw` came from `ThumbnailProvider::new` and stays live.
            let status = unsafe { query_interface(raw, &iid, &mut out) };
            assert_eq!(status, S_OK, "interface rejected: {iid:?}");
            assert!(!out.is_null());
            assert!(std::ptr::eq(this(out), this(raw)));
            // SAFETY: drop the reference taken by query_interface.
            unsafe { release_raw(raw) };
        }
        // An unrelated IID must be refused, not silently accepted.
        let bogus = Guid {
            data1: 1,
            data2: 2,
            data3: 3,
            data4: [0; 8],
        };
        let mut out: *mut c_void = std::ptr::null_mut();
        // SAFETY: as above.
        let status = unsafe { query_interface(raw, &bogus, &mut out) };
        assert_ne!(status, S_OK);
        assert!(out.is_null());
        // SAFETY: release the object's own reference.
        unsafe { release_raw(raw) };
    }

    #[test]
    fn a_malformed_bmp_is_refused_instead_of_guessed() {
        assert!(bitmap_from_bmp(b"").is_none());
        assert!(
            bitmap_from_bmp(b"not a bitmap at all, but long enough to look like one").is_none()
        );
        let mut truncated = bmp(4, 4);
        truncated.truncate(60);
        assert!(bitmap_from_bmp(&truncated).is_none());
        let mut wrong_depth = bmp(4, 4);
        wrong_depth[28] = 24;
        assert!(bitmap_from_bmp(&wrong_depth).is_none());
        let mut top_down = bmp(4, 4);
        top_down[22..26].copy_from_slice(&(-4i32).to_le_bytes());
        assert!(bitmap_from_bmp(&top_down).is_none());
    }

    #[test]
    fn a_well_formed_bmp_becomes_a_bitmap_and_is_released() {
        let bytes = bmp(4, 3);
        let bitmap = bitmap_from_bmp(&bytes).expect("GDI accepts a 32-bit top-down DIB");
        // SAFETY: the handle came from `bitmap_from_bmp` and is released once.
        unsafe { delete_bitmap(bitmap) };
    }

    #[test]
    fn the_application_path_sits_beside_the_dll() {
        let dll = Path::new(r"C:\Program Files\Gloamere\shell-thumb.dll");
        assert_eq!(
            application_path(dll),
            PathBuf::from(r"C:\Program Files\Gloamere\gloamere-image.exe")
        );
    }
}
