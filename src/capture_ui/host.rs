//! Keep the root eligible to create the deferred selection window while the
//! compositor leaves the viewer out of the desktop image.
use super::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Dwm::{
        DWM_CLOAKED_APP, DWMWA_CLOAK, DWMWA_CLOAKED, DwmGetWindowAttribute, DwmSetWindowAttribute,
    },
    System::Threading::GetCurrentThreadId,
    UI::WindowsAndMessaging::{
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_HIDE, SW_SHOWMINNOACTIVE,
        ShowWindow,
    },
};

pub(super) fn cloaked(hwnd: HWND) -> bool {
    let mut state = 0u32;
    // SAFETY: DWM writes one DWORD to the provided buffer for DWMWA_CLOAKED.
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&mut state as *mut u32).cast(),
            size_of::<u32>() as u32,
        ) == 0
            && state & DWM_CLOAKED_APP != 0
    }
}

fn cloak(hwnd: HWND, hidden: bool) -> bool {
    let value = i32::from(hidden);
    // SAFETY: DWM reads the BOOL synchronously. Never change capture affinity.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_CLOAK as u32,
            (&value as *const i32).cast(),
            size_of::<i32>() as u32,
        ) == 0
    }
}

pub(super) struct HiddenViewer {
    hwnd: usize,
    hidden: bool,
    minimized: bool,
}

impl HiddenViewer {
    pub(super) fn prepare(
        frame: &eframe::Frame,
        ctx: &egui::Context,
        hide: bool,
        tray: bool,
    ) -> Result<Option<Self>> {
        let Some(RawWindowHandle::Win32(window)) = frame.window_handle().ok().map(|h| h.as_raw())
        else {
            return Err(ToolError::Invalid("无法获取看图窗口，请重试".into()));
        };
        let hwnd = window.hwnd.get() as HWND;
        // SAFETY: the frame owns this root window on the UI thread.
        let hidden = tray || unsafe { IsWindowVisible(hwnd) == 0 };
        let minimized = unsafe { IsIconic(hwnd) != 0 };
        if !hide && !hidden && !minimized {
            return Ok(None);
        }
        if !cloak(hwnd, true) {
            return Err(ToolError::Invalid(
                "无法隐藏看图窗口，请关闭「截图前隐藏主窗口」后重试".into(),
            ));
        }
        let guard = Self {
            hwnd: hwnd as usize,
            hidden,
            minimized,
        };
        if !cloaked(hwnd) {
            return Err(ToolError::Invalid("看图窗口未成功隐藏，已取消截图".into()));
        }
        // A hidden/minimized eframe root only receives App::logic. Wake it
        // behind the cloak so App::ui can create the child viewport.
        if hidden {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        }
        if minimized {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        }
        ctx.request_repaint();
        Ok(Some(guard))
    }

    pub(super) fn restore(self, ctx: &egui::Context) {
        // Drop restores the native window before it can flash on screen. Keep
        // winit's cached visibility in sync for the next tray activation.
        if self.hidden {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        } else if self.minimized {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
    }

    pub(super) fn keep_open(&mut self) {
        self.hidden = false;
        self.minimized = false;
    }
}

impl Drop for HiddenViewer {
    fn drop(&mut self) {
        let hwnd = self.hwnd as HWND;
        // SAFETY: only act on the owning UI thread and restore the previous
        // state before uncloaking, including cancellation and error paths.
        unsafe {
            if GetWindowThreadProcessId(hwnd, std::ptr::null_mut()) != GetCurrentThreadId() {
                return;
            }
            if self.hidden {
                ShowWindow(hwnd, SW_HIDE);
            } else if self.minimized {
                ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
            }
        }
        cloak(hwnd, false);
    }
}
