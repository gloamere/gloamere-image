//! A hidden top-level owner receives Shell callbacks on the same STA-free
//! message loop as RegisterHotKey. It owns neither pixels nor viewer state.
use super::*;
use std::ptr::null;
use windows_sys::Win32::{
    Foundation::{HINSTANCE, LRESULT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
    },
};
const CLICK: u32 = WM_APP + 31;
pub(super) const COMMAND: u32 = WM_APP + 32;
const CLASS: *const u16 = windows_sys::w!("GloamereImageCaptureTray");
const ITEMS: [(usize, &str); 8] = [
    (1, "打开看图窗口"),
    (2, "开始截图"),
    (3, "贴出剪贴板图片"),
    (0, ""),
    (4, "隐藏或显示全部贴图"),
    (5, "恢复贴图和主窗口"),
    (0, ""),
    (6, "退出应用"),
];
pub(super) fn signal(code: usize) -> Option<Signal> {
    match code {
        1 => Some(Signal::Show),
        2 => Some(Signal::Start),
        3 => Some(Signal::PinClipboard),
        4 => Some(Signal::TogglePins),
        5 => Some(Signal::RecoverPins),
        6 => Some(Signal::Quit),
        _ => None,
    }
}
fn restarted() -> u32 {
    static ID: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *ID.get_or_init(|| unsafe { RegisterWindowMessageW(windows_sys::w!("TaskbarCreated")) })
}
fn notify(window: HWND, command: u32) -> bool {
    // SAFETY: this callback and its owner run on one thread and the shared
    // icon resource lives in the executable until process exit.
    unsafe {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: window,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: CLICK,
            hIcon: LoadIconW(GetModuleHandleW(null()), std::ptr::without_provenance(1)),
            ..Default::default()
        };
        let mut tooltip = [0u16; 128];
        for (c, v) in tooltip
            .iter_mut()
            .zip("gloamere-image · 截图与贴图".encode_utf16())
        {
            *c = v;
        }
        data.szTip = tooltip;
        Shell_NotifyIconW(command, &data) != 0
    }
}
fn popup(window: HWND) -> usize {
    // SAFETY: popup and strings are owned for the duration of their use.
    unsafe {
        let mut at = POINT::default();
        if GetCursorPos(&mut at) == 0 {
            return 0;
        }
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return 0;
        }
        for (id, title) in ITEMS {
            let wide: Vec<u16> = title.encode_utf16().chain([0]).collect();
            AppendMenuW(
                menu,
                if id == 0 { MF_SEPARATOR } else { MF_STRING },
                id,
                wide.as_ptr(),
            );
        }
        SetForegroundWindow(window);
        let action = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            at.x,
            at.y,
            0,
            window,
            null(),
        ) as usize;
        DestroyMenu(menu);
        PostMessageW(window, WM_NULL, 0, 0);
        action
    }
}
unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == CLICK {
        let action = match l as u32 {
            WM_LBUTTONUP => 1,
            WM_RBUTTONUP => popup(window),
            _ => 0,
        };
        if action != 0 {
            unsafe {
                PostThreadMessageW(GetCurrentThreadId(), COMMAND, action, 0);
            }
        }
        return 0;
    }
    if message != 0 && message == restarted() {
        if !notify(window, NIM_ADD) {
            // If Explorer cannot restore the icon, never strand a hidden UI.
            unsafe {
                PostThreadMessageW(GetCurrentThreadId(), COMMAND, 1, 0);
            }
        }
        return 0;
    }
    // SAFETY: remaining messages are passed on unchanged.
    unsafe { DefWindowProcW(window, message, w, l) }
}
pub(super) struct Tray {
    pub window: HWND,
    instance: HINSTANCE,
}
impl Tray {
    pub(super) fn start() -> Result<Self> {
        // SAFETY: the class is private to the one listener in this process.
        // All destruction and unregistration happens on this same thread.
        unsafe {
            let instance = GetModuleHandleW(null());
            let class = WNDCLASSW {
                hInstance: instance,
                lpszClassName: CLASS,
                lpfnWndProc: Some(procedure),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            let window = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                CLASS,
                CLASS,
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if window.is_null() {
                let err = std::io::Error::last_os_error();
                UnregisterClassW(CLASS, instance);
                return Err(err.into());
            }
            let owner = Self { window, instance };
            if !notify(window, NIM_ADD) {
                return Err(ToolError::Invalid(
                    "系统托盘暂不可用，主窗口仍可正常退出".into(),
                ));
            }
            Ok(owner)
        }
    }
}
impl Drop for Tray {
    fn drop(&mut self) {
        notify(self.window, NIM_DELETE);
        unsafe {
            DestroyWindow(self.window);
            UnregisterClassW(CLASS, self.instance);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menu_choices_have_distinct_commands_and_cancel_produces_no_command() {
        assert_eq!(signal(0), None);
        assert_eq!(signal(999), None);
        let actions = ITEMS
            .iter()
            .filter_map(|(id, _)| signal(*id))
            .collect::<Vec<_>>();
        assert_eq!(
            actions,
            vec![
                Signal::Show,
                Signal::Start,
                Signal::PinClipboard,
                Signal::TogglePins,
                Signal::RecoverPins,
                Signal::Quit
            ]
        );
    }
}
