//! Native QA exercises the same window lifecycle and pin output using only an
//! isolated source. It never calls GetDC on the desktop or reads the clipboard.
use super::*;
use raw_window_handle::HasWindowHandle;
use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;

pub(super) struct Probe {
    main: usize,
    fixture: Arc<Pixels>,
    hidden: bool,
    pinned: bool,
}

impl Probe {
    fn visible(&self) -> bool {
        // The eframe root owns this window until after the final smoke report.
        unsafe { IsWindowVisible(self.main as _) != 0 && !host::cloaked(self.main as _) }
    }
    pub(super) fn scene(&mut self) -> Still {
        self.hidden = !self.visible();
        let (w, h) = self.fixture.dimensions();
        let base = Bounds { x: 56, y: 64, w, h };
        let desktop = capture::Desktop {
            all: base,
            screens: vec![base],
            windows: vec![],
            cursor: [100, 100],
        };
        Still {
            base,
            desktop,
            image: self.fixture.clone(),
            mode: Scope::Pick,
        }
    }
    pub(super) fn pin(&mut self, size: (u32, u32), at: Option<Bounds>) {
        let (w, h) = self.fixture.dimensions();
        self.pinned = size == (w * 3 / 4, h * 3 / 4)
            && at
                == Some(Bounds {
                    x: 56 + (w / 8) as i32,
                    y: 64 + (h / 8) as i32,
                    w: size.0,
                    h: size.1,
                });
    }
}

impl Capture {
    pub(in crate::app) fn screenshot_report(&self) -> Option<serde_json::Value> {
        self.probe.as_ref().map(|p| {
            serde_json::json!({
                "main_hidden":p.hidden,"overlay_aligned_and_pinned":p.pinned,
                "main_restored":p.visible(),"source":"isolated fixture"
            })
        })
    }
}

impl ImageApp {
    pub(in crate::app) fn probe_capture(&mut self, frame: &eframe::Frame, ctx: &egui::Context) {
        let Some(smoke) = self.smoke.as_ref().filter(|s| s.isolated_input) else {
            return;
        };
        let Some(raw_window_handle::RawWindowHandle::Win32(window)) =
            frame.window_handle().ok().map(|h| h.as_raw())
        else {
            self.error = Some("无法获取测量窗口".into());
            return;
        };
        let Some(fixture) = self.pixels.clone() else {
            return;
        };
        self.stickers.configure_smoke(smoke.directory.clone());
        self.capture.probe = Some(Probe {
            main: window.hwnd.get() as usize,
            fixture,
            hidden: false,
            pinned: false,
        });
        self.capture.schedule(ctx, Scope::Pick, 0);
    }
}
