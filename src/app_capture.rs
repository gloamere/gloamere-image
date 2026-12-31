//! Root owns all captures. Deferred windows return single-use results to the viewer.
use super::*;
use light_image_tool::{
    Result,
    capture::{self, Bounds, Options, Signal, history},
    memory::Pixels,
    recognition::Zone,
};
use std::{
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tasks::Task;
#[path = "capture_ui/host.rs"]
mod host;
#[path = "capture_ui/overlay.rs"]
mod overlay;
#[path = "capture_ui/panel.rs"]
mod panel;
#[path = "capture_ui/probe.rs"]
mod probe;
#[path = "capture_ui/retry.rs"]
mod retry;
#[path = "capture_ui/scroll.rs"]
mod scroll;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Pick,
    Display,
    Desktop,
}
struct Still {
    desktop: capture::Desktop,
    base: Bounds,
    image: Arc<Pixels>,
    mode: Scope,
}
enum Finish {
    Copy,
    Save(PathBuf),
    Pin(Option<Bounds>),
    Open,
}
enum Done {
    Cancel,
    Message(String),
    Open(Arc<Pixels>),
    Pin(Arc<Pixels>, Option<Bounds>),
    Read(Arc<Pixels>),
    CopyText(Arc<Pixels>),
    Codes(Arc<Pixels>),
    Refreshed(capture::Desktop, Arc<Pixels>),
    Roll(Bounds, Bounds),
    WithWarning(Box<Done>, String),
}

fn finish(
    pixels: Arc<Pixels>,
    action: Finish,
    history: Option<(PathBuf, u32)>,
    token: &Cancellation,
) -> Result<Done> {
    token.check()?;
    let done = match action {
        Finish::Copy => {
            tasks::copy(&pixels, token)?;
            Done::Message(format!(
                "已复制截图 · {} × {}",
                pixels.width(),
                pixels.height()
            ))
        }
        Finish::Save(path) => Done::Message(format!(
            "已另存为 {}",
            tasks::save(&pixels, path, token)?.display()
        )),
        Finish::Pin(at) => {
            pixels.prepare_display(token)?;
            Done::Pin(pixels.clone(), at)
        }
        Finish::Open => {
            pixels.prepare_display(token)?;
            Done::Open(pixels.clone())
        }
    };
    if let Some((path, days)) = history
        && let Err(e) = history::add(&path, &pixels, days)
    {
        return Ok(Done::WithWarning(
            Box::new(done),
            format!("历史记录未保存 · {e}"),
        ));
    }
    Ok(done)
}

#[derive(Default)]
struct RecentRegions(Vec<Bounds>);

impl RecentRegions {
    fn record(&mut self, area: Bounds) {
        self.0.retain(|previous| *previous != area);
        self.0.insert(0, area);
        self.0.truncate(8);
    }

    fn for_desktop(&self, base: Bounds) -> Vec<Zone> {
        self.0
            .iter()
            .filter_map(|&area| {
                let z = base.local(area)?;
                (base.crop(z) == area).then_some(z)
            })
            .collect()
    }
}

type WindowResult = (Result<Done>, Option<Bounds>);

struct Window {
    id: egui::ViewportId,
    builder: egui::ViewportBuilder,
    content: Arc<Mutex<Content>>,
    painted: Arc<AtomicBool>,
    created: Instant,
    result: mpsc::Receiver<WindowResult>,
    tx: mpsc::SyncSender<WindowResult>,
}
enum Content {
    Still(Box<overlay::Overlay>),
    Scroll(Box<scroll::Scroll>),
    Closed,
}
fn lock<T>(data: &Mutex<T>) -> MutexGuard<'_, T> {
    data.lock().unwrap_or_else(|e| e.into_inner())
}
impl Window {
    fn new(serial: u64, content: Content, builder: egui::ViewportBuilder) -> Self {
        let (tx, result) = mpsc::sync_channel(1);
        Self {
            id: egui::ViewportId::from_hash_of(("screen", serial)),
            builder,
            content: Arc::new(Mutex::new(content)),
            painted: Arc::new(AtomicBool::new(false)),
            created: Instant::now(),
            result,
            tx,
        }
    }
    fn show(&mut self, ctx: &egui::Context) {
        // A hidden viewport may stop repainting. The root can finish placement
        // even if the picker has not received its first UI callback.
        if self.builder.visible == Some(false)
            && let Content::Still(view) = &mut *lock(&self.content)
        {
            match view.present(ctx, self.id) {
                Ok(true) => self.builder.visible = Some(true),
                Ok(false) => ctx.request_repaint_after(Duration::from_millis(4)),
                Err(e) => {
                    let _ = self.tx.try_send((Err(e), None));
                    ctx.request_repaint();
                    return;
                }
            }
        }
        let handle = Arc::downgrade(&self.content);
        let painted = self.painted.clone();
        let tx = self.tx.clone();
        ctx.show_viewport_deferred(self.id, self.builder.clone(), move |ui, class| {
            painted.store(true, Ordering::Relaxed);
            let Some(handle) = handle.upgrade() else {
                return;
            };
            let mut state = lock(&handle);
            let value = if class == egui::ViewportClass::EmbeddedWindow {
                Err(ToolError::Invalid("此环境不支持独立截图窗口".into()))
            } else {
                match &mut *state {
                    Content::Still(view) => view.frame(ui),
                    Content::Scroll(scroll) => scroll.frame(ui),
                    Content::Closed => return,
                }
            };
            let result = match value {
                Ok(None) => return,
                Ok(Some(done)) => Ok(done),
                Err(e) => Err(e),
            };
            let area = match &*state {
                Content::Still(view)
                    if result.as_ref().is_ok_and(|d| !matches!(d, Done::Cancel)) =>
                {
                    view.selected_bounds()
                }
                _ => None,
            };
            *state = Content::Closed;
            let _ = tx.try_send((result, area));
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Visible(false));
            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        });
    }
}
#[derive(Default)]
pub(super) struct Capture {
    options: Options,
    draft: Options,
    path: Option<PathBuf>,
    warning: String,
    listener: Option<capture::Listener>,
    events: Option<mpsc::Receiver<Signal>>,
    pending: Option<(Scope, Instant)>,
    temporarily_hidden: Option<host::HiddenViewer>,
    probe: Option<probe::Probe>,
    pub(super) overlay_preview: Option<Box<overlay::Preview>>,
    shot: Option<Task<Still>>,
    other: Option<Task<Done>>,
    window: Option<Window>,
    roll_preview: Option<scroll::Scroll>,
    serial: u64,
    panel: Option<panel::Page>,
    history: panel::History,
    recent: RecentRegions,
    held: Option<retry::Held>,
    pub tray_minimized: bool,
    pub tray_probe: Option<Arc<std::sync::atomic::AtomicU8>>,
}
impl Capture {
    pub(super) fn uses_key(&self, key: &str) -> bool {
        self.listener.is_some() && self.options.active_keys().iter().any(|k| k.label() == key)
    }
    pub(super) fn shortcut_hint(&self, bindings: &settings::bindings::Bindings) -> String {
        let local = bindings.named(settings::bindings::Action::Capture, "窗口内截图");
        if self.options.shortcuts && self.listener.is_some() {
            format!("{local}    ·    全局截图  {}", self.options.keys[0].label())
        } else if self.options.shortcuts {
            format!("{local}    ·    全局快捷键注册失败，请在偏好中更换")
        } else {
            format!("{local}    ·    可在偏好中启用全局截图")
        }
    }
    pub(super) fn registration_error(&self) -> Option<&str> {
        (self.options.shortcuts && self.listener.is_none() && !self.warning.is_empty())
            .then_some(self.warning.as_str())
    }

    pub(super) fn auto_read(&self) -> bool {
        self.options.pick_text
    }
    pub(super) fn modal(&self) -> bool {
        self.panel.is_some() || self.held.is_some()
    }
    pub(super) fn escape(&mut self) {
        self.panel = None;
        self.history = Default::default();
    }
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
            || self.shot.is_some()
            || self.window.is_some()
            || self.other.is_some()
    }
    pub(super) fn hide_on_close(&self) -> bool {
        self.options.tray && self.listener.is_some() && !self.tray_minimized
    }
    fn check_keys(options: &Options, bindings: &settings::bindings::Bindings) -> Result<()> {
        options.validate()?;
        for key in options.active_keys() {
            let chord = key.label();
            if let Some(action) = bindings.action(&chord) {
                return Err(ToolError::Invalid(format!(
                    "{chord} 已用于「{}」，请换一个组合",
                    action.title()
                )));
            }
            if !settings::bindings::valid_chord(&chord) {
                return Err(ToolError::Invalid(format!(
                    "{chord} 是保留按键，请换一个组合"
                )));
            }
        }
        Ok(())
    }
    pub(super) fn initialize(
        &mut self,
        ctx: &egui::Context,
        path: Option<&std::path::Path>,
        bindings: &settings::bindings::Bindings,
    ) {
        self.path = path.map(|p| p.with_file_name("capture.json"));
        if let Some(path) = &self.path {
            match Options::load(path) {
                Ok(o) => self.options = o,
                Err(e) => {
                    self.options.shortcuts = false;
                    self.warning = e.to_string();
                }
            }
        }
        if let Err(e) = Self::check_keys(&self.options, bindings) {
            // Profiles can be copied separately. Do not let one profile steal
            // another viewer command or rewrite either file at startup.
            self.options.shortcuts = false;
            self.warning = format!("全局快捷键已暂停。{e}");
        }
        if let Err(e) = self.subscribe(ctx) {
            self.warning = e.to_string();
        }
        if self.options.history
            && let Some((p, days)) = self.archive()
            && let Err(e) = history::change(&p, history::Change::Expire(days))
        {
            self.warning = format!("{} 截图历史清理失败。{e}", self.warning)
                .trim()
                .to_owned();
        }
    }
    fn subscribe(&mut self, ctx: &egui::Context) -> Result<()> {
        self.listener = None;
        self.events = None;
        if !self.options.shortcuts && !self.options.tray {
            return Ok(());
        }
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        let commands = [
            Signal::Start,
            Signal::PinClipboard,
            Signal::TogglePins,
            Signal::RecoverPins,
        ];
        let keys = self
            .options
            .active_keys()
            .iter()
            .copied()
            .zip(commands)
            .collect();
        self.listener = Some(capture::listen(keys, self.options.tray, tx, move || {
            wake.request_repaint_of(egui::ViewportId::ROOT)
        })?);
        self.events = Some(rx);
        Ok(())
    }
    fn archive(&self) -> Option<(PathBuf, u32)> {
        self.path
            .as_ref()
            .filter(|_| self.options.history)
            .map(|p| (p.with_file_name("screens.sqlite"), self.options.days))
    }
    fn schedule(&mut self, ctx: &egui::Context, scope: Scope, delay: u32) {
        if self.busy() {
            return;
        }
        self.escape();
        self.pending = Some((scope, Instant::now() + Duration::from_secs(delay.into())));
        ctx.request_repaint();
    }

    fn start_shot(&mut self, ctx: &egui::Context, scope: Scope) {
        self.pending = None;
        let probe = self.probe.as_mut().map(probe::Probe::scene);
        let hidden = self.temporarily_hidden.is_some();
        self.shot = Some(Task::spawn(ctx, move |t| {
            if hidden {
                capture::wait_for_compositor()?;
            }
            t.check()?;
            if let Some(scene) = probe {
                scene.image.prepare_display(t)?;
                return Ok(scene);
            }
            let desktop = capture::desktop()?;
            let base = if scope == Scope::Display
                || scope == Scope::Pick && desktop.all.checked_bytes().is_err()
            {
                desktop.screen(desktop.cursor)
            } else {
                desktop.all
            };
            let image = Arc::new(capture::grab(base)?);
            image.prepare_display_with_alpha(t, Some(false))?;
            Ok(Still {
                desktop,
                base,
                image,
                mode: scope,
            })
        }));
    }

    fn poll(&mut self, ctx: &egui::Context) -> Result<Option<Done>> {
        if let Some((_, at)) = self.pending {
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.pending = None;
                return Ok(Some(Done::Cancel));
            }
            let remaining = at.saturating_duration_since(Instant::now());
            if !remaining.is_zero() {
                if remaining > Duration::from_millis(270) {
                    egui::Area::new("timer".into())
                        .anchor(egui::Align2::CENTER_TOP, Vec2::new(0., 55.))
                        .show(ctx, |ui| {
                            egui::Frame::popup(ui.style()).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(format!(
                                        "{} 秒后截图",
                                        remaining.as_secs_f32().ceil() as u32
                                    ));
                                    if ui.button("取消").clicked() {
                                        self.pending = None;
                                    }
                                });
                            });
                        });
                }
                ctx.request_repaint_after(remaining.min(Duration::from_millis(95)));
            } else {
                // Only logic has the native window handle to prepare a capture.
                ctx.request_repaint();
            }
            return Ok(None);
        }
        if let Some(task) = &self.other
            && let Some(value) = task.poll(ctx)
        {
            self.other = None;
            return value.map(Some);
        }
        if let Some(task) = &self.shot {
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.shot = None;
                return Ok(Some(Done::Cancel));
            }
            let Some(value) = task.poll(ctx) else {
                ctx.request_repaint_after(Duration::from_millis(6));
                return Ok(None);
            };
            self.shot = None;
            self.serial += 1;
            let still = value?;
            let recent = self.recent.for_desktop(still.base);
            let mut overlay = overlay::Overlay::new(
                ctx,
                still,
                &self.options,
                self.archive().map(|v| v.0),
                self.serial,
            )?;
            overlay.recent = recent;
            if self.probe.is_some() {
                overlay.pin_after_placement();
            }
            let builder = overlay.builder(ctx.pixels_per_point());
            self.window = Some(Window::new(
                self.serial,
                Content::Still(Box::new(overlay)),
                builder,
            ));
        }
        if let Some(w) = &mut self.window {
            if let Ok((done, area)) = w.result.try_recv() {
                if let Some(area) = area {
                    self.recent.record(area);
                }
                ctx.send_viewport_cmd_to(w.id, egui::ViewportCommand::Close);
                self.window = None;
                ctx.request_repaint();
                match done? {
                    Done::Roll(bounds, monitor) => {
                        self.serial += 1;
                        let roll = scroll::Scroll::new(bounds, monitor, self.archive());
                        let builder = roll.builder(ctx.pixels_per_point());
                        self.window = Some(Window::new(
                            self.serial,
                            Content::Scroll(Box::new(roll)),
                            builder,
                        ));
                    }
                    done => return Ok(Some(done)),
                }
            } else {
                // A deferred viewport gets its native window on the next event.
                // Nothing else may wake the event loop while the viewer is cloaked.
                if w.builder.visible == Some(false) || !w.painted.load(Ordering::Relaxed) {
                    if w.created.elapsed() >= Duration::from_secs(5) {
                        ctx.send_viewport_cmd_to(w.id, egui::ViewportCommand::Close);
                        self.window = None;
                        return Err(ToolError::Invalid("截图窗口未能启动，请重试".into()));
                    }
                    ctx.request_repaint_after(Duration::from_millis(16));
                }
                w.show(ctx);
            }
        }
        Ok(None)
    }
    fn pin_clipboard(&mut self, ctx: &egui::Context) {
        if self.busy() {
            return;
        }
        self.other = Some(Task::spawn(ctx, move |t| {
            let input = light_image_tool::clipboard::ClipboardAdapter::new()
                .read_image_or_file()
                .map_err(|e| ToolError::Invalid(e.to_string()))?;
            match input {
                light_image_tool::clipboard::ClipboardInput::Pixels(img) => {
                    finish(img.pixels, Finish::Pin(None), None, t)
                }
                light_image_tool::clipboard::ClipboardInput::File(path) => {
                    let image = light_image_tool::pipeline::load(&path, t)?;
                    finish(image.pixels, Finish::Pin(None), None, t)
                }
            }
        }));
    }
}

impl ImageApp {
    fn receive(&mut self, ctx: &egui::Context, done: Done) -> Result<()> {
        match done {
            Done::Open(pixels) => {
                if self.capture.tray_minimized {
                    self.restore_viewer(ctx);
                }
                self.open_result("截图".into(), pixels, ctx);
            }
            Done::Pin(pixels, location) => {
                if let Some(probe) = &mut self.capture.probe {
                    probe.pin(pixels.dimensions(), location);
                }
                self.stickers.spawn_at = location;
                let r = self.pin_pixels("截图".into(), pixels.clone(), ctx);
                self.stickers.spawn_at = None;
                if let Err(e) = r {
                    self.keep_capture(ctx, pixels, location, e.to_string());
                }
            }
            Done::Message(message) => self.toast(ctx, message),
            Done::WithWarning(done, w) => {
                self.receive(ctx, *done)?;
                self.toast(ctx, w);
            }
            _ => {}
        }
        Ok(())
    }
    pub(super) fn capture_logic(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let signal = self.capture.events.as_ref().and_then(|s| s.try_recv().ok());
        if let Some(event) = signal {
            ctx.request_repaint();
            match event {
                Signal::Quit => {
                    self.restore_viewer(ctx);
                    if !self.dialog_open() && !self.capture.busy() {
                        self.request_intent(PendingIntent::Close, ctx);
                    } else {
                        self.toast(ctx, "请先完成当前操作，再退出应用");
                    }
                }
                Signal::Show => self.restore_viewer(ctx),
                Signal::RecoverPins => {
                    self.restore_viewer(ctx);
                    self.stickers.recover();
                }
                Signal::TogglePins => self.stickers.toggle_hidden(),
                Signal::Start if !self.dialog_open() => self.capture.schedule(ctx, Scope::Pick, 0),
                Signal::PinClipboard if !self.dialog_open() => self.capture.pin_clipboard(ctx),
                _ => self.toast(ctx, "请先处理当前对话框"),
            }
        }
        if self.capture.temporarily_hidden.is_some() {
            return;
        }
        let guard = if let Some((_, at)) = self.capture.pending {
            let remaining = at.saturating_duration_since(Instant::now());
            if !remaining.is_zero() {
                ctx.request_repaint_after(remaining);
                return;
            }
            host::HiddenViewer::prepare(
                frame,
                ctx,
                self.capture.options.hide_viewer,
                self.capture.tray_minimized,
            )
        } else if self.capture.other.is_some() && self.capture.tray_minimized {
            host::HiddenViewer::prepare(frame, ctx, false, true)
        } else {
            return;
        };
        match guard {
            Ok(guard) => {
                self.capture.temporarily_hidden = guard;
                if let Some((scope, _)) = self.capture.pending {
                    self.capture.start_shot(ctx, scope);
                }
            }
            Err(e) => {
                self.capture.pending = None;
                self.capture.other = None;
                self.restore_viewer(ctx);
                self.error = Some(e.to_string());
                ctx.request_repaint();
            }
        }
    }

    pub(super) fn capture_tick(&mut self, ctx: &egui::Context) {
        let ready = self.capture.poll(ctx);
        if (!self.capture.busy() || ready.is_err())
            && let Some(guard) = self.capture.temporarily_hidden.take()
        {
            guard.restore(ctx);
            ctx.request_repaint();
        }
        let result = ready.and_then(|v| v.map_or(Ok(()), |d| self.receive(ctx, d)));
        if let Err(e) = result {
            if self.capture.tray_minimized {
                self.restore_viewer(ctx);
            }
            self.error = Some(e.to_string());
            ctx.request_repaint();
        }
    }
    pub(super) fn probe_tray(&mut self, frame: &eframe::Frame, ctx: &egui::Context) {
        use raw_window_handle::HasWindowHandle;
        use std::sync::atomic::{AtomicU8, Ordering};
        use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;
        if self.smoke.as_ref().is_none_or(|s| !s.isolated_input) {
            return;
        }
        let Some(raw_window_handle::RawWindowHandle::Win32(window)) =
            frame.window_handle().ok().map(|h| h.as_raw())
        else {
            return;
        };
        let hwnd = window.hwnd.get() as usize;
        let (tx, rx) = mpsc::channel();
        self.capture.events = Some(rx);
        self.capture.tray_minimized = true;
        let signal = Arc::new(AtomicU8::new(0));
        self.capture.tray_probe = Some(signal.clone());
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        let wake = ctx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(510));
            // Isolated smoke: the handle is the worker's own root window.
            let shown = unsafe { IsWindowVisible(hwnd as _) != 0 };
            signal.store(if shown { 2 } else { 1 }, Ordering::Release);
            if tx.send(Signal::Show).is_ok() {
                wake.request_repaint_of(egui::ViewportId::ROOT);
            }
        });
    }
    fn restore_viewer(&mut self, ctx: &egui::Context) {
        if let Some(guard) = &mut self.capture.temporarily_hidden {
            guard.keep_open();
        }
        self.capture.tray_minimized = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }
    pub(super) fn start_capture(&mut self, ctx: &egui::Context) {
        self.capture.schedule(ctx, Scope::Pick, 0);
    }
}

#[cfg(test)]
mod preference_tests {
    use super::*;

    #[test]
    fn immediate_capture_does_not_add_a_countdown_or_pad_a_timed_capture() {
        let ctx = egui::Context::default();
        for delay in [0, 3] {
            let mut c = Capture::default();
            c.schedule(&ctx, Scope::Pick, delay);
            let deadline = c.pending.unwrap().1;
            assert!(deadline <= Instant::now() + Duration::from_secs(delay.into()));
        }
    }

    #[test]
    fn independent_profiles_never_register_a_conflicting_global_key_at_startup() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("capture.json");
        let mut options = Options {
            shortcuts: true,
            ..Default::default()
        };
        let bindings = settings::bindings::Bindings::default();
        Capture::check_keys(&options, &bindings).unwrap();
        options.keys[0].key = b'L';
        options.save(&config).unwrap();
        let mut capture = Capture::default();
        capture.initialize(
            &egui::Context::default(),
            Some(&dir.path().join("settings.json")),
            &bindings,
        );
        assert!(capture.listener.is_none() && !capture.options.shortcuts);
        assert!(capture.warning.contains("Ctrl+Shift+L"));
        assert_eq!(Options::load(&config).unwrap(), options);
        options.keys[0].key = b'K';
        options.keys[0].shift = false;
        assert!(Capture::check_keys(&options, &bindings).is_err());
    }
}
