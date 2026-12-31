//! A reading session belongs to one immutable image, page or animation frame.
//! The viewer and each detached sticker own their own session.
use super::*;
use light_image_tool::{
    clipboard::{ClipboardAdapter, SelectionText},
    recognition::{self, Document, Flow, Layout, Mode, Punctuation, Source, Zone},
};
use std::{ops::Range, time::Duration};
#[path = "recognition_ui/canvas.rs"]
mod canvas;
#[path = "recognition_ui/panel.rs"]
mod panel;
use controls::{Style, button};
#[path = "recognition_ui/search.rs"]
mod search;

/// Drag across “素材” in the shared 1440 × 920 test image, then click
/// the floating copy button. Only used in isolated viewer smoke tests.
pub(super) fn selection_gesture(
    rect: Rect,
    popup: Option<Rect>,
    step: u8,
) -> Option<gloamere_ui_probe::Command> {
    use gloamere_ui_probe::Command;
    let at = |x: f32| rect.min + rect.size() * Vec2::new(x / 1440., 149. / 920.);
    let start = at(377.);
    let end = at(341.);
    Some(match step {
        0 => Command::MoveTo(start.x, start.y),
        1 => Command::Pointer {
            x: start.x,
            y: start.y,
            pressed: true,
        },
        2 => Command::MoveTo(end.x, end.y),
        3 => Command::Pointer {
            x: end.x,
            y: end.y,
            pressed: false,
        },
        _ => {
            let popup = popup?;
            let button = popup.left_center() + Vec2::new(56., 0.);
            if step == 4 {
                Command::MoveTo(button.x, button.y)
            } else {
                Command::ClickAt(button.x, button.y)
            }
        }
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Action {
    Text,
    Region,
    Codes,
}
impl Action {
    pub(super) fn shortcut(ctx: &egui::Context) -> Option<Self> {
        ctx.input(|i| {
            i.events.iter().find_map(|event| match event {
                egui::Event::Key {
                    key,
                    modifiers,
                    pressed: true,
                    repeat: false,
                    ..
                } if modifiers.shift_only() => match key {
                    egui::Key::C => Some(Self::Text),
                    egui::Key::X => Some(Self::Region),
                    egui::Key::D => Some(Self::Codes),
                    _ => None,
                },
                _ => None,
            })
        })
    }
}

enum Output {
    Report(Document),
    Copied(String),
}
struct Task {
    cancel: Cancellation,
    rx: mpsc::Receiver<light_image_tool::Result<Output>>,
    reading: bool,
}
impl Drop for Task {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

// Keep the other tab only for this exact region. Switching between text
// and barcodes must not discard a user's corrections or rerun inference.
struct Tab {
    mode: Mode,
    report: Document,
    flow: Flow,
    baseline: String,
    code_index: usize,
}

#[derive(Default)]
pub(super) struct Reader {
    pixels: Option<Source>,
    task: Option<Task>,
    mode: Option<Mode>,
    bounds: Option<Zone>,
    region: bool,
    previous_bounds: Option<Zone>,
    other_tab: Option<Tab>,
    reset_editor: bool,
    anchor: Option<Pos2>,
    drag: Option<usize>,
    selection: Option<Range<usize>>,
    sync_cursor: bool,
    floating: bool,
    collapsed: bool,
    direct: bool,
    pub(super) copied_for_test: Option<String>,
    reveal: bool,
    report: Option<Document>,
    flow: Flow,
    find: search::Find,
    edited: String,
    baseline: String,
    layout: Layout,
    punctuation: Punctuation,
    code_index: usize,
    error: Option<String>,
    notice: Option<(String, Instant)>,
    isolated: bool,
    copy_receipt: Option<(usize, [u32; 2])>,
    copy_after_read: bool,
    copied: bool,
    pub(super) popup: Option<Rect>,
}

impl Reader {
    pub(super) fn for_tools(
        &self,
        pixels: &Arc<light_image_tool::memory::Pixels>,
    ) -> Option<(Document, String)> {
        if self.mode != Some(Mode::Text) || !self.pixels.as_ref()?.matches(pixels) {
            return None;
        }
        Some((self.report.clone()?, self.edited.clone()))
    }
    pub(super) fn active(&self) -> bool {
        self.pixels.is_some()
    }
    #[cfg(test)]
    pub(super) fn inline_fixture(source: Source) -> Self {
        let mut reader = Self {
            pixels: Some(source),
            mode: Some(Mode::Text),
            collapsed: true,
            direct: true,
            isolated: true,
            report: Some(Document {
                lines: vec![recognition::Line::plain("中A", Zone::new(0, 0, 2, 1))],
                ..Default::default()
            }),
            ..Default::default()
        };
        reader.format();
        reader
    }

    #[cfg(all(windows, test))]
    pub(super) fn capture_fixture(source: Source, zone: Zone, text: &str) -> Self {
        let mut reader = Self::inline_fixture(source);
        reader.bounds = Some(zone);
        reader.report = Some(Document::from_lines(vec![recognition::Line::plain(
            text,
            Zone::new(400, 220, 240, 42),
        )]));
        reader.format();
        reader
    }

    // Passive OCR must not steal image shortcuts or the first Escape.
    pub(super) fn owns_copy(&self) -> bool {
        self.active() && (!self.direct || self.selection.is_some())
    }
    pub(super) fn is_direct(&self) -> bool {
        self.direct
    }
    pub(super) fn wants_pointer(&self, rect: Rect, pos: Option<Pos2>) -> bool {
        if !self.direct {
            return self.active();
        }
        let Some(pos) = pos.filter(|pos| rect.is_positive() && rect.contains(*pos)) else {
            return false;
        };
        let map = crate::app::selection::Map {
            rect,
            size: self.dimensions(),
        };
        let q = map.point(pos);
        self.flow.hit(q.x, q.y).is_some()
    }
    pub(super) fn start_direct(&mut self, pixels: Source, isolated: bool) {
        self.start_direct_in(pixels, None, isolated);
    }
    pub(super) fn start_direct_in(&mut self, pixels: Source, bounds: Option<Zone>, isolated: bool) {
        *self = Self {
            pixels: Some(pixels),
            direct: true,
            collapsed: true,
            isolated,
            ..Default::default()
        };
        self.request(Mode::Text, bounds);
    }
    #[cfg(windows)]
    pub(super) fn reading_area(&self) -> Option<Zone> {
        self.bounds.filter(|_| self.direct)
    }
    pub(super) fn copy_succeeded(&self) -> bool {
        self.copied && self.notice.is_some()
    }
    #[cfg(windows)]
    pub(super) fn pending(&self) -> bool {
        self.task.is_some()
    }
    #[cfg(windows)]
    pub(super) fn failed(&self) -> bool {
        self.error.is_some()
    }
    pub(super) fn copy_recognized_text(&mut self) {
        self.copied = false;
        if self.busy() {
            self.copy_after_read = true;
        } else if let Some(error) = self.error.clone() {
            self.notify(error);
        } else if self.edited.trim().is_empty() {
            self.notify("选区内没有识别到文字");
        } else {
            self.copy_text(self.edited.clone());
        }
    }
    pub(super) fn panel_open(&self) -> bool {
        self.active() && !self.collapsed && !self.region
    }
    pub(super) fn close(&mut self) {
        *self = Self::default();
    }
    fn changed(&self) -> bool {
        self.edited != self.baseline
    }
    pub(super) fn has_text(&self) -> bool {
        !self.baseline.is_empty()
    }
    pub(super) fn busy(&self) -> bool {
        self.task.as_ref().is_some_and(|t| t.reading)
    }
    fn dimensions(&self) -> [u32; 2] {
        self.pixels.as_ref().map_or([0, 0], Source::dimensions)
    }
    fn everything(&self) -> Zone {
        let [w, h] = self.dimensions();
        Zone::new(0, 0, w, h)
    }
    fn clear_selection(&mut self) {
        self.drag = None;
        self.selection = None;
        self.floating = false;
        self.sync_cursor = true;
    }
    pub(super) fn escape(&mut self) {
        if self.find.open && !self.region {
            self.find = search::Find::default();
            self.clear_selection();
        } else if self.region && self.bounds.is_some() {
            self.bounds = None;
            self.anchor = None;
        } else if self.region && self.report.is_some() {
            self.region = false;
            self.bounds = self.previous_bounds.take();
            self.notice = None;
        } else if self.selection.is_some() {
            self.clear_selection();
        } else {
            self.close();
        }
    }
    fn reuse_whole(&mut self, action: Action) -> bool {
        if self.region || self.bounds.is_some() {
            return false;
        }
        match action {
            Action::Text => self.switch_tab(Mode::Text),
            Action::Codes => self.switch_tab(Mode::Codes),
            Action::Region => self.begin_region(),
        }
        true
    }
    pub(super) fn start(&mut self, pixels: Source, action: Action, compact: bool, isolated: bool) {
        if self.direct {
            self.direct = false;
            self.collapsed = compact;
            if self.error.is_some() {
                self.close();
            }
        }
        if matches!((&self.pixels, &pixels),
            (Some(Source::Sticker(old)), Source::Sticker(new)) if Arc::ptr_eq(old, new))
            && self.reuse_whole(action)
        {
            return;
        }
        *self = Self {
            pixels: Some(pixels),
            collapsed: compact,
            isolated,
            ..Default::default()
        };
        match action {
            Action::Region => self.region = true,
            Action::Text => self.request(Mode::Text, None),
            Action::Codes => self.request(Mode::Codes, None),
        }
    }
    fn launch(
        &mut self,
        reading: bool,
        work: impl FnOnce(&Cancellation) -> light_image_tool::Result<Output> + Send + 'static,
    ) {
        let cancel = Cancellation::default();
        let token = cancel.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        self.notice = None;
        self.error = None;
        self.task = None;
        match std::thread::Builder::new()
            .name("image-reader".into())
            .spawn(move || {
                let result = protected(|| work(&token), "操作未完成，请重试");
                let _ = tx.send(result);
            }) {
            Ok(_) => {
                self.task = Some(Task {
                    cancel,
                    rx,
                    reading,
                })
            }
            Err(_) => self.error = Some("暂时无法启动任务，请稍后重试".into()),
        }
    }
    fn request(&mut self, mode: Mode, bounds: Option<Zone>) {
        let Some(src) = self.pixels.clone() else {
            return;
        };
        if self.region || self.bounds != bounds {
            self.other_tab = None;
        }
        self.mode = Some(mode);
        self.copy_after_read = false;
        self.bounds = bounds;
        self.region = false;
        self.clear_selection();
        self.code_index = 0;
        self.report = None;
        self.edited.clear();
        self.baseline.clear();
        self.flow = Flow::default();
        let area = bounds.unwrap_or_else(|| self.everything());
        let direct = self.direct;
        self.launch(true, move |token| {
            // Reserve the second OCR worker for explicit requests, even when
            // three stickers are created one after the other.
            static BACKGROUND: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let _slot = direct.then(|| BACKGROUND.lock().unwrap_or_else(|e| e.into_inner()));
            token.check()?;
            recognition::recognize(src, area, mode, token).map(Output::Report)
        });
    }
    fn switch_tab(&mut self, mode: Mode) {
        if self.mode == Some(mode) {
            return;
        }
        self.find = search::Find::default();
        let cached = self.other_tab.take().filter(|tab| tab.mode == mode);
        self.other_tab = self.mode.zip(self.report.take()).map(|(mode, report)| Tab {
            mode,
            report,
            flow: std::mem::take(&mut self.flow),
            baseline: std::mem::take(&mut self.baseline),
            code_index: self.code_index,
        });
        if let Some(tab) = cached {
            self.task = None;
            self.error = None;
            self.notice = None;
            self.mode = Some(tab.mode);
            self.report = Some(tab.report);
            self.flow = tab.flow;
            self.baseline = tab.baseline;
            self.edited.clone_from(&self.flow.text);
            self.code_index = tab.code_index;
            self.clear_selection();
            self.reset_editor = true;
        } else {
            self.request(mode, self.bounds);
        }
    }
    fn begin_region(&mut self) {
        self.previous_bounds = self.bounds;
        self.task = None;
        self.region = true;
        self.bounds = None;
        self.anchor = None;
        self.error = None;
        self.notice = None;
        self.clear_selection();
    }
    fn format(&mut self) {
        self.reset_editor = true;
        self.clear_selection();
        self.flow = self.report.as_ref().map_or_else(Flow::default, |doc| {
            doc.formatted(self.layout, self.punctuation)
        });
        self.edited.clone_from(&self.flow.text);
        self.baseline.clone_from(&self.flow.text);
        self.refresh_matches();
    }
    fn notify(&mut self, message: impl Into<String>) {
        self.copied = false;
        self.notice = Some((message.into(), Instant::now() + Duration::from_millis(2200)));
    }
    pub(super) fn poll(&mut self, ctx: &egui::Context) {
        if let Some((_, until)) = &self.notice {
            if *until <= Instant::now() {
                self.notice = None;
            } else {
                ctx.request_repaint_after(until.saturating_duration_since(Instant::now()));
            }
        }
        let Some(task) = &self.task else {
            return;
        };
        let reading = task.reading;
        let result = match task.rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(35));
                return;
            }
            Err(_) => Err(ToolError::Invalid("识别任务异常结束".into())),
            Ok(v) => v,
        };
        self.task = None;
        match result {
            Ok(Output::Report(doc)) => {
                self.report = Some(doc);
                self.format();
            }
            Ok(Output::Copied(msg)) => {
                self.notify(msg);
                self.copied = true;
            }
            Err(e) if reading => self.error = Some(e.to_string()),
            Err(e) => self.notify(e.to_string()),
        }
        if reading && std::mem::take(&mut self.copy_after_read) {
            self.copy_recognized_text();
        }
        ctx.request_repaint();
    }
    fn pick(&mut self, range: Range<usize>, floating: bool) {
        self.selection = (!range.is_empty()).then_some(range);
        self.floating = floating;
        self.sync_cursor = true;
    }
    fn select_all(&mut self) {
        self.pick(0..self.edited.chars().count(), true);
    }
    fn selected_text(&self) -> String {
        match &self.selection {
            Some(range) => self
                .edited
                .chars()
                .skip(range.start)
                .take(range.len())
                .collect(),
            None => self.edited.clone(),
        }
    }
    fn copy_text(&mut self, text: String) {
        if self.task.is_some() || text.is_empty() {
            return;
        }
        let prepared = match SelectionText::new(&text) {
            Ok(value) => value,
            Err(e) => {
                self.notify(e.to_string());
                return;
            }
        };
        let count = text.chars().count();
        let message = format!("已复制 {count} 个字符");
        if self.isolated {
            self.copied_for_test = Some(text);
            self.copy_receipt = Some((count, [0, 0]));
            self.notify(message);
            self.copied = true;
            return;
        }
        self.launch(false, move |cancel| {
            ClipboardAdapter::new()
                .copy_selection(&prepared, cancel)
                .map_err(|e| ToolError::Invalid(e.to_string()))?;
            Ok(Output::Copied(message))
        });
    }
    fn copy_region(&mut self) {
        let (Some(r), Some(src)) = (self.bounds, self.pixels.clone()) else {
            return;
        };
        if self.task.is_some() {
            return;
        }
        let isolated = self.isolated;
        if isolated {
            self.copy_receipt = Some((0, [r.w, r.h]));
        }
        self.launch(false, move |token| {
            token.check()?;
            let pixels = src.copy(r)?;
            if !isolated {
                ClipboardAdapter::new()
                    .copy_pixels_cancellable(&pixels, token)
                    .map_err(|e| ToolError::Invalid(e.to_string()))?;
            }
            Ok(Output::Copied(format!("已复制 {} × {} 像素", r.w, r.h)))
        });
    }
    pub(super) fn copy(&mut self) {
        if self.region {
            if self.bounds.is_some() {
                self.copy_region();
            } else {
                self.notify("先拖动框选图片区域");
            }
        } else if self.mode == Some(Mode::Codes) {
            if let Some(code) = self
                .report
                .as_ref()
                .and_then(|doc| doc.codes.get(self.code_index))
            {
                self.copy_text(code.value.clone());
            }
        } else {
            self.copy_text(self.selected_text());
        }
    }
    fn export(&mut self, extension: &'static str) {
        if self.isolated || self.edited.is_empty() {
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .set_title("导出识别文字")
            .add_filter("识别文字", &[extension])
            .set_file_name(format!("识别文字.{extension}"))
            .save_file()
        else {
            return;
        };
        let mut path = path;
        if path.extension().is_none() {
            path.set_extension(extension);
        }
        match export_text(&path, extension, &self.edited) {
            Ok(_) => self.notify("文字已导出"),
            Err(e) => self.notify(e.to_string()),
        }
    }
    pub(super) fn diagnostics(&self) -> serde_json::Value {
        serde_json::json!({
            "open":self.active(),"panel":self.panel_open(),"region":self.region,"direct":self.direct,
            "pending":self.task.is_some(),"bounds":self.bounds,"selection":self.selection,
            "lines":self.flow.runs.len(),"chars":self.edited.chars().count(),
            "codes":self.report.as_ref().map_or(0,|d|d.codes.len()),
            "error":self.error.is_some(),"changed":self.changed(),"receipt":self.copy_receipt,
            "isolated_sha256":self.copied_for_test.as_ref().map(|text| {
                use sha2::Digest;
                format!("{:x}", sha2::Sha256::digest(text.as_bytes()))
            })
        })
    }
}

pub(super) fn export_text(
    path: &std::path::Path,
    extension: &str,
    text: &str,
) -> light_image_tool::Result<()> {
    use std::io::Write;
    if !matches!(extension, "txt" | "md" | "tsv")
        || !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(extension))
    {
        return Err(ToolError::Invalid(format!("文件名需以 .{extension} 结尾")));
    }
    let mut tmp = tempfile::NamedTempFile::new_in(
        path.parent().unwrap_or_else(|| std::path::Path::new(".")),
    )?;
    // Markdown literal blocks keep recognized links, markup and HTML inert.
    if extension == "md" {
        for line in text.lines() {
            writeln!(tmp, "    {line}")?;
        }
    } else {
        tmp.write_all(text.as_bytes())?;
    }
    tmp.flush()?;
    tmp.persist_noclobber(path).map_err(|e| {
        if e.error.kind() == std::io::ErrorKind::AlreadyExists {
            ToolError::Invalid("同名文件已存在，请换个文件名".into())
        } else {
            ToolError::Io(e.error)
        }
    })?;
    Ok(())
}

impl ImageApp {
    pub(super) fn begin_reading(&mut self, action: Action, ctx: &egui::Context) {
        if !self.canvas_actions_ready() {
            return;
        }
        let Some(pixels) = self.pixels.clone() else {
            return;
        };
        if self
            .reader
            .pixels
            .as_ref()
            .is_some_and(|old| old.matches(&pixels))
            && self.reader.reuse_whole(action)
        {
            ctx.request_repaint();
            return;
        }
        self.close_inspector();
        if self.comparison.active() {
            self.close_comparison();
        }
        self.browse.running = false;
        if let Some(p) = &mut self.playback {
            p.manual_paused = true;
            p.clock.pause();
            p.step_requested = false;
        }
        self.inspector.stop_sampling();
        self.reader.start(
            Source::Image(pixels),
            action,
            ctx.viewport_rect().width() < 720.,
            self.smoke
                .as_ref()
                .is_some_and(|smoke| smoke.isolated_input),
        );
        self.notice_until = None;
        ctx.request_repaint();
    }
    pub(super) fn update_reader(&mut self, ctx: &egui::Context) {
        if !self.loading
            && let Some((generation, sha, query)) = self.opening_hit.take()
            && self.generation == generation
            && self.error.is_none()
        {
            if self.loaded.as_ref().is_some_and(|i| i.source_sha256 == sha) {
                self.begin_reading(Action::Text, ctx);
                self.reader.search_for(query);
            } else {
                self.toast(ctx, "原文件内容已变化，请重新识别后再查找");
            }
        }
        if self.read_startup && self.pixels.is_some() && !self.loading {
            self.read_startup = false;
            self.begin_reading(Action::Text, ctx);
        }
        if let Some(pixels) = &self.reader.pixels {
            if self.loading
                || self.canvas_unavailable
                || self.editing
                || self.info_open
                || self.comparison.active()
                || self.pixels.as_ref().is_none_or(|p| !pixels.matches(p))
            {
                self.reader.close();
            } else {
                self.reader.poll(ctx);
            }
        }
    }
    pub(super) fn reader_menu(&mut self, ui: &mut egui::Ui, ready: bool) -> bool {
        let mut clicked = false;
        for (icon, action) in [
            (Icon::ReadText, Action::Text),
            (Icon::Region, Action::Region),
            (Icon::Qr, Action::Codes),
        ] {
            if ui
                .add_enabled(ready, ActionButton::new(icon, icon.label()).menu())
                .clicked()
            {
                self.begin_reading(action, ui.ctx());
                clicked = true;
            }
        }
        clicked
    }
    pub(crate) fn recognize_on_open(&mut self) {
        self.read_startup = true;
    }
}

impl Reader {
    pub(super) fn key(&mut self, ctx: &egui::Context) {
        if self.active()
            && !ctx.text_edit_focused()
            && self.mode == Some(Mode::Text)
            && !self.region
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::A))
        {
            self.select_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use light_image_tool::memory::Pixels;
    #[test]
    fn clipboard_session_owns_the_original_pixels_and_drops_results_on_replacement() {
        use light_image_tool::clipboard::{ClipboardImage, ClipboardSource};
        let ctx = egui::Context::default();
        let mut app = ImageApp::from_context(ctx.clone(), "reader-test".into(), None, None);
        let make = || ClipboardImage {
            source: ClipboardSource::Png,
            pixels: Arc::new(Pixels::from_image(image::RgbaImage::new(96, 32)).unwrap()),
            color_status: "sRGB".into(),
            color_managed: false,
            warnings: Vec::new(),
        };
        let first = make();
        let original = first.pixels.clone();
        app.set_temporary_image(first, &ctx);
        app.begin_reading(Action::Region, &ctx);
        assert!(app.reader.pixels.as_ref().unwrap().matches(&original));
        app.reader.bounds = Some(Zone::new(24, 0, 32, 16));
        let (tx, rx) = mpsc::sync_channel(1);
        let cancel = Cancellation::default();
        app.reader.task = Some(Task {
            cancel: cancel.clone(),
            rx,
            reading: true,
        });
        app.set_temporary_image(make(), &ctx);
        app.update_reader(&ctx);
        assert!(!app.reader.active());
        assert!(cancel.check().is_err());
        assert!(
            tx.try_send(Ok(Output::Report(Document::default())))
                .is_err()
        );
        assert!(app.unsaved());
    }

    #[test]
    fn switching_tabs_keeps_corrections_and_does_not_duplicate_work() {
        let mut reader = Reader {
            pixels: Some(Source::Image(Arc::new(
                Pixels::from_image(image::RgbaImage::new(90, 22)).unwrap(),
            ))),
            mode: Some(Mode::Text),
            report: Some(Document::from_lines(vec![recognition::Line::plain(
                "山海",
                Zone::new(5, 1, 45, 20),
            )])),
            other_tab: Some(Tab {
                mode: Mode::Codes,
                report: Document::default(),
                flow: Flow::default(),
                baseline: String::new(),
                code_index: 0,
            }),
            ..Default::default()
        };
        reader.format();
        reader.edited = "山海书店".into();
        reader.flow.correct(&reader.edited);
        reader.switch_tab(Mode::Codes);
        assert!(reader.edited.is_empty() && !reader.busy());
        reader.switch_tab(Mode::Text);
        assert_eq!(reader.edited, "山海书店");
        assert!(reader.changed());
        reader.begin_region();
        reader.escape();
        assert_eq!(reader.selected_text(), "山海书店");
        assert!(reader.panel_open());
    }

    #[test]
    fn sticker_shortcuts_retain_corrections_on_the_same_frozen_image() {
        let pixels = Pixels::from_image(image::RgbaImage::new(90, 30)).unwrap();
        let display = pixels
            .prepare_display(&Cancellation::default())
            .unwrap()
            .clone();
        let source = Source::frozen(&pixels, display).unwrap();
        let mut reader = Reader {
            pixels: Some(source.clone()),
            mode: Some(Mode::Text),
            report: Some(Document::from_lines(vec![recognition::Line::plain(
                "书占",
                Zone::new(6, 1, 62, 28),
            )])),
            other_tab: Some(Tab {
                mode: Mode::Codes,
                report: Document::default(),
                flow: Flow::default(),
                baseline: String::new(),
                code_index: 0,
            }),
            ..Default::default()
        };
        reader.format();
        reader.edited = "书店".into();
        reader.flow.correct(&reader.edited);
        reader.start(source.clone(), Action::Codes, true, true);
        reader.start(source.clone(), Action::Text, true, true);
        assert_eq!(reader.edited, "书店");
        assert!(reader.changed() && !reader.busy());
        reader.start(source, Action::Region, true, true);
        reader.escape();
        assert!(reader.active());
        assert_eq!(reader.edited, "书店");
    }

    #[test]
    fn text_export_is_utf8_and_never_overwrites_an_existing_file() {
        let tmp = tempfile::tempdir().unwrap();
        let text = "图中第一行\n第二行 <img src=\"https://example.invalid/\">";
        let path = tmp.path().join("文字.txt");
        export_text(&path, "txt", text).unwrap();
        assert!(export_text(&path, "txt", "replace").is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), text);
        let path = tmp.path().join("文字.md");
        export_text(&path, "md", text).unwrap();
        assert!(
            std::fs::read_to_string(path)
                .unwrap()
                .lines()
                .all(|s| s.starts_with("    "))
        );
        assert!(export_text(&tmp.path().join("原图.jpg"), "txt", text).is_err());
    }

    #[test]
    fn selecting_characters_never_copies_utf8_fragments() {
        let mut r = Reader {
            edited: "第一行\nA ß".into(),
            isolated: true,
            ..Default::default()
        };
        r.pick(1..6, true);
        assert_eq!(r.selected_text(), "一行\nA ");
        r.copy();
        assert_eq!(r.copy_receipt, Some((5, [0, 0])));
        r.clear_selection();
        assert_eq!(r.selected_text(), r.edited);
    }
}
