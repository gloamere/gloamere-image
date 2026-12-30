//! Win32 boundary. Keep all desktop coordinates physical, including negative monitor origins.
use super::{Bounds, Desktop, Hotkey, Signal};
use crate::{
    Result, ToolError,
    memory::{self, Pixels},
};
use std::{ptr::null_mut, sync::mpsc, thread};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, POINT, RECT},
    Graphics::{Dwm::*, Gdi::*},
    System::Threading::GetCurrentThreadId,
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

struct Dpi(DPI_AWARENESS_CONTEXT);
impl Dpi {
    fn physical() -> Result<Self> {
        let old =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if old.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(Self(old))
    }
}
impl Drop for Dpi {
    fn drop(&mut self) {
        unsafe {
            SetThreadDpiAwarenessContext(self.0);
        }
    }
}

fn bounds(r: RECT) -> Bounds {
    Bounds {
        x: r.left,
        y: r.top,
        w: r.right.saturating_sub(r.left).max(0) as u32,
        h: r.bottom.saturating_sub(r.top).max(0) as u32,
    }
}

unsafe extern "system" fn monitor(_: HMONITOR, _: HDC, rect: *mut RECT, param: LPARAM) -> i32 {
    // EnumDisplayMonitors invokes callbacks synchronously on this thread.
    unsafe {
        (&mut *(param as *mut Vec<Bounds>)).push(bounds(*rect));
    }
    1
}
unsafe extern "system" fn window(hwnd: HWND, param: LPARAM) -> i32 {
    unsafe {
        let list = &mut *(param as *mut Vec<Bounds>);
        if list.len() >= 512
            || IsWindowVisible(hwnd) == 0
            || IsIconic(hwnd) != 0
            || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT != 0
        {
            return 1;
        }
        let mut hidden = 0u32;
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&mut hidden as *mut u32).cast(),
            4,
        );
        if hidden != 0 {
            return 1;
        }
        let mut rect = RECT::default();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&mut rect as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        ) != 0
            && GetWindowRect(hwnd, &mut rect) == 0
        {
            return 1;
        }
        let b = bounds(rect);
        if b.w >= 8 && b.h >= 8 {
            list.push(b);
        }
    }
    1
}

pub fn desktop() -> Result<Desktop> {
    let _dpi = Dpi::physical()?;
    let mut screens = Vec::<Bounds>::new();
    let mut windows = Vec::<Bounds>::new();
    let mut cursor = POINT::default();
    unsafe {
        if EnumDisplayMonitors(
            null_mut(),
            std::ptr::null(),
            Some(monitor),
            (&mut screens as *mut Vec<Bounds>) as isize,
        ) == 0
            || screens.is_empty()
        {
            return Err(ToolError::Invalid("无法读取显示器范围".into()));
        }
        GetCursorPos(&mut cursor);
        EnumWindows(Some(window), (&mut windows as *mut Vec<Bounds>) as isize);
    }
    let all = screens.iter().copied().reduce(Bounds::union).unwrap();
    Ok(Desktop {
        all,
        screens,
        windows,
        cursor: [cursor.x, cursor.y],
    })
}

pub fn grab(b: Bounds) -> Result<Pixels> {
    let _dpi = Dpi::physical()?;
    // The desktop DC is acquired and released by the same calling thread.
    unsafe {
        let screen = GetDC(null_mut());
        if screen.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        let result = copy_area(screen, b);
        ReleaseDC(null_mut(), screen);
        result
    }
}

// Caller owns a valid device context for the entire synchronous copy.
unsafe fn copy_area(screen: HDC, b: Bounds) -> Result<Pixels> {
    let bytes = b.checked_bytes()?;
    let mut permit = memory::reserve(bytes * 2)?;
    let mut img = image::RgbaImage::new(b.w, b.h);
    unsafe {
        let dc = CreateCompatibleDC(screen);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: b.w as i32,
                biHeight: -(b.h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut ptr = null_mut();
        let bitmap = CreateDIBSection(screen, &info, DIB_RGB_COLORS, &mut ptr, null_mut(), 0);
        let ok = if dc.is_null() || bitmap.is_null() || ptr.is_null() {
            false
        } else {
            let old = SelectObject(dc, bitmap);
            let copied = !old.is_null()
                && BitBlt(
                    dc,
                    0,
                    0,
                    b.w as i32,
                    b.h as i32,
                    screen,
                    b.x,
                    b.y,
                    SRCCOPY | CAPTUREBLT,
                ) != 0
                && GdiFlush() != 0;
            if !old.is_null() {
                SelectObject(dc, old);
            }
            if copied {
                // Top-down 32bpp DIB has a DWORD-aligned stride with no padding.
                std::ptr::copy_nonoverlapping(ptr.cast::<u8>(), img.as_mut_ptr(), bytes as usize);
            }
            copied
        };
        if !bitmap.is_null() {
            DeleteObject(bitmap);
        }
        if !dc.is_null() {
            DeleteDC(dc);
        }
        if !ok {
            return Err(ToolError::Invalid(
                "无法截取此桌面，请检查显示器和窗口权限".into(),
            ));
        }
    }
    for p in img.pixels_mut() {
        p.0.swap(0, 2);
        p[3] = 255;
    }
    Pixels::from_reserved(img, &mut permit)
}

fn own_window(name: &str) -> Option<HWND> {
    let title: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let mut pid = 0;
    // A title alone cannot establish window ownership.
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
        (!hwnd.is_null()
            && GetWindowThreadProcessId(hwnd, &mut pid) != 0
            && pid == std::process::id())
        .then_some(hwnd)
    }
}

/// The controller may overlap a full-screen scroll target. Older Windows
/// versions render an excluded window as a black block, so use the move-away
/// fallback unless the OS and this particular top-level window support it.
pub fn exclude_scroll_controls(name: &str) -> bool {
    use windows_sys::{
        Wdk::System::SystemServices::RtlGetVersion,
        Win32::System::SystemInformation::OSVERSIONINFOW,
    };
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    let Some(hwnd) = own_window(name) else {
        return false;
    };
    unsafe {
        let mut composition = 0;
        if RtlGetVersion(&mut version) != 0
            || version.dwBuildNumber < 19041
            || DwmIsCompositionEnabled(&mut composition) != 0
            || composition == 0
        {
            return false;
        }
        SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) != 0
    }
}

pub fn scroll(
    b: Bounds,
    target: &mut Option<usize>,
    horizontal: bool,
    controller: &str,
) -> Result<bool> {
    let _dpi = Dpi::physical()?;
    let mut pt = POINT::default();
    unsafe {
        if GetCursorPos(&mut pt) == 0 || !b.contains([pt.x, pt.y]) {
            return Ok(false);
        }
        let window = WindowFromPoint(pt);
        if let Some(owner) = own_window(controller)
            && GetAncestor(window, GA_ROOT) == owner
        {
            return Ok(false);
        }
        if window.is_null() || target.is_some_and(|id| id != window as usize) {
            return Err(ToolError::Invalid("目标窗口已变化，自动滚动已暂停".into()));
        }
        let direction = if horizontal { 120i16 } else { -120 };
        let msg = if horizontal {
            WM_MOUSEHWHEEL
        } else {
            WM_MOUSEWHEEL
        };
        let coords = (pt.x as u16 as isize) | ((pt.y as u16 as isize) << 16);
        if PostMessageW(window, msg, (direction as u16 as usize) << 16, coords) == 0 {
            return Err(ToolError::Invalid(
                "此窗口不响应自动滚动，请改用手动滚动".into(),
            ));
        }
        *target = Some(window as usize);
    }
    Ok(true)
}

/// Correct the logical sizing done by winit when the overlay spans monitors with different scales.
pub fn place_overlay(name: &str, b: Bounds) -> Result<bool> {
    let _dpi = Dpi::physical()?;
    let Some(hwnd) = own_window(name) else {
        return Ok(false);
    };
    unsafe {
        let mut r = RECT::default();
        if GetWindowRect(hwnd, &mut r) != 0 && bounds(r) == b {
            return Ok(true);
        }
        if SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            b.x,
            b.y,
            b.w as i32,
            b.h as i32,
            SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        ) == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(false)
    }
}

mod tray;
pub struct Listener {
    window: usize,
    id: u32,
    join: Option<thread::JoinHandle<()>>,
}
impl Drop for Listener {
    fn drop(&mut self) {
        if self.window != 0 {
            unsafe {
                PostMessageW(self.window as HWND, WM_CANCELMODE, 0, 0);
            }
        }
        if unsafe { PostThreadMessageW(self.id, WM_QUIT, 0, 0) } != 0
            && let Some(join) = self.join.take()
        {
            let _ = join.join();
        }
    }
}

pub fn listen(
    keys: Vec<(Hotkey, Signal)>,
    with_tray: bool,
    tx: mpsc::Sender<Signal>,
    wake: impl Fn() + Send + 'static,
) -> Result<Listener> {
    let (ready, rx) = mpsc::sync_channel(1);
    let join = thread::Builder::new()
        .name("screen-commands".into())
        .spawn(move || unsafe {
            let mut msg = MSG::default();
            PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
            let owner = if with_tray {
                match tray::Tray::start() {
                    Ok(owner) => Some(owner),
                    Err(e) => {
                        let _ = ready.send(Err(e));
                        return;
                    }
                }
            } else {
                None
            };
            let mut registered = 0;
            for (i, (hotkey, _)) in keys.iter().enumerate() {
                let modifiers = MOD_NOREPEAT
                    | if hotkey.ctrl { MOD_CONTROL } else { 0 }
                    | if hotkey.alt { MOD_ALT } else { 0 }
                    | if hotkey.shift { MOD_SHIFT } else { 0 };
                if RegisterHotKey(null_mut(), (i + 1) as i32, modifiers, hotkey.key as u32) == 0 {
                    for id in 1..=registered {
                        UnregisterHotKey(null_mut(), id);
                    }
                    let _ = ready.send(Err(ToolError::Invalid(format!(
                        "{} 已被占用，请更换快捷键",
                        hotkey.label()
                    ))));
                    return;
                }
                registered += 1;
            }
            let handle = owner.as_ref().map_or(0, |t| t.window as usize);
            if ready.send(Ok((GetCurrentThreadId(), handle))).is_ok() {
                while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                    let action = match msg.message {
                        WM_HOTKEY => keys.get(msg.wParam.wrapping_sub(1)).map(|k| k.1),
                        tray::COMMAND => tray::signal(msg.wParam),
                        _ => {
                            TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                            None
                        }
                    };
                    if let Some(action) = action {
                        if tx.send(action).is_err() {
                            break;
                        }
                        wake();
                    }
                }
            }
            for id in 1..=registered {
                UnregisterHotKey(null_mut(), id);
            }
        })?;
    let (id, window) = rx
        .recv()
        .map_err(|_| ToolError::Invalid("无法启动截图快捷键".into()))??;
    Ok(Listener {
        window,
        id,
        join: Some(join),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an interactive Win32 desktop with Ctrl+Alt+Shift+F23 and F24 free"]
    fn native_listener_routes_private_messages_rolls_back_conflicts_and_unregisters() {
        // Reserve unusual test chords only for the duration of this test. No
        // simulated keyboard input, tray, app setting change or capture occurs.
        let chord = |key| Hotkey {
            ctrl: true,
            alt: true,
            shift: true,
            key,
        };
        let one = (chord(VK_F24 as u8), Signal::Start);
        let two = (chord(VK_F23 as u8), Signal::PinClipboard);
        let (tx, rx) = mpsc::channel();
        let owner = listen(vec![one], false, tx.clone(), || {}).unwrap();
        assert!(listen(vec![two, one], false, tx.clone(), || {}).is_err());
        let next = listen(vec![two], false, tx.clone(), || {}).unwrap();
        let timeout = std::time::Duration::from_secs(2);
        for (listener, expected) in [(&owner, one.1), (&next, two.1)] {
            // SAFETY: listener owns this thread and its queue until drop.
            assert_ne!(
                unsafe { PostThreadMessageW(listener.id, WM_HOTKEY, 1, 0) },
                0
            );
            assert_eq!(rx.recv_timeout(timeout).unwrap(), expected);
        }
        drop(owner);
        drop(next);
        let combined = listen(vec![one, two], false, tx, || {}).unwrap();
        assert_ne!(
            unsafe { PostThreadMessageW(combined.id, WM_HOTKEY, 2, 0) },
            0
        );
        assert_eq!(rx.recv_timeout(timeout).unwrap(), two.1);
        drop(combined);
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn native_screen_copy_preserves_origin_orientation_and_rgb_from_an_owned_memory_dc() {
        // Only the memory bitmap created below is read. No user desktop pixels are accessed.
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            assert!(!dc.is_null());
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: 40,
                    biHeight: -32,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut ptr = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut ptr, null_mut(), 0);
            assert!(!bitmap.is_null() && !ptr.is_null());
            let old = SelectObject(dc, bitmap);
            assert!(!old.is_null());
            for y in 0..32 {
                for x in 0..40 {
                    let color = x as u32 | (y as u32) << 8 | 0xab0000;
                    assert_ne!(SetPixelV(dc, x, y, color), 0);
                }
            }
            GdiFlush();
            let area = Bounds {
                x: 7,
                y: 11,
                w: 17,
                h: 10,
            };
            let result = copy_area(dc, area);
            SelectObject(dc, old);
            DeleteObject(bitmap);
            DeleteDC(dc);
            let pixels = result.unwrap();
            assert_eq!(pixels.dimensions(), (17, 10));
            for (x, y, p) in pixels.enumerate_pixels() {
                assert_eq!(p.0, [x as u8 + 7, y as u8 + 11, 171, 255]);
            }
        }
    }
    #[test]
    fn native_overlay_placement_only_accepts_our_owned_hidden_window() {
        let name = format!("gloamere-capture-test-{}", std::process::id());
        let title: Vec<u16> = name.encode_utf16().chain([0]).collect();
        assert!(!exclude_scroll_controls(&name));
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                windows_sys::w!("STATIC"),
                title.as_ptr(),
                WS_POPUP,
                10,
                10,
                70,
                65,
                null_mut(),
                null_mut(),
                null_mut(),
                std::ptr::null(),
            );
            assert!(!hwnd.is_null());
            let bounds = Bounds {
                x: 28,
                y: 22,
                w: 346,
                h: 203,
            };
            let first = place_overlay(&name, bounds);
            let second = place_overlay(&name, bounds);
            let shown = IsWindowVisible(hwnd);
            let excluded = exclude_scroll_controls(&name);
            DestroyWindow(hwnd);
            assert!(!first.unwrap());
            assert!(second.unwrap());
            assert_eq!(shown, 0);
            eprintln!("Windows scroll controller supports display exclusion = {excluded}");
        }
    }
}
