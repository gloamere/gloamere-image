//! Tabs remember navigation and view parameters, not decoded pixel buffers.
//! Switching uses the same dirty-document guard and asynchronous loader as
//! ordinary navigation. A failed request never removes the previous tab.
use super::*;
use std::path::Path;
const LIMIT: usize = 24;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Command {
    Add(Vec<PathBuf>),
    Select(usize),
    Remove(usize),
    Reopen,
}
#[derive(Clone)]
struct Position {
    digest: String,
    page: Option<ImageLoad>,
    zoom: f32,
    fit: bool,
    pan: Vec2,
    long: bool,
    fit_width: bool,
    offset: f32,
}
#[derive(Clone)]
struct Entry {
    path: PathBuf,
    view: Option<Position>,
}
#[derive(Clone, Default)]
struct Session {
    files: Vec<Entry>,
    selected: Option<usize>,
    closed: Vec<Entry>,
}
#[derive(Default)]
pub(super) struct Tabs {
    session: Session,
    opening: Option<(u64, Session)>,
    reveal: bool,
    dragging: Option<usize>,
    hover: Option<usize>,
    preview: Option<QuickLook>,
}
struct QuickLook {
    started: u64,
    path: PathBuf,
    result: Option<(Arc<light_image_tool::memory::Pixels>, Vec<Tile>)>,
    task: Option<tasks::Task<Arc<light_image_tool::memory::Pixels>>>,
    error: Option<String>,
}
impl Session {
    fn remove(&mut self, index: usize) {
        if index >= self.files.len() {
            return;
        }
        let file = self.files.remove(index);
        if self.closed.len() >= LIMIT {
            self.closed.remove(0);
        }
        self.closed.push(file);
        self.selected = match self.selected {
            Some(_) if self.files.is_empty() => None,
            Some(i) if i > index => Some(i - 1),
            Some(i) => Some(i.min(self.files.len() - 1)),
            None => None,
        };
    }
    fn reorder(&mut self, from: usize, to: usize) {
        if from == to || from >= self.files.len() || to >= self.files.len() {
            return;
        }
        let item = self.files.remove(from);
        self.files.insert(to, item);
        self.selected = self.selected.map(|old| match old {
            x if x == from => to,
            x if from < x && x <= to => x - 1,
            x if to <= x && x < from => x + 1,
            x => x,
        });
    }
    fn plan(&mut self, command: Command) -> Result<(), &'static str> {
        match command {
            Command::Add(paths) => {
                if paths.is_empty() {
                    return Err("请选择图片");
                }
                let mut first = None;
                for path in paths {
                    let index = if let Some(i) = self.files.iter().position(|e| e.path == path) {
                        i
                    } else {
                        if self.files.len() >= LIMIT {
                            return Err("最多同时保留 24 个文件标签，请先关闭部分标签");
                        }
                        self.files.push(Entry { path, view: None });
                        self.files.len() - 1
                    };
                    first.get_or_insert(index);
                }
                self.selected = first;
            }
            Command::Select(i) => {
                if i >= self.files.len() {
                    return Err("标签已关闭");
                }
                self.selected = Some(i);
            }
            Command::Remove(i) => {
                if self.files.len() <= 1 {
                    return Err("这是最后一个图片标签");
                }
                self.remove(i);
            }
            Command::Reopen => {
                if self.files.len() >= LIMIT {
                    return Err("请先关闭部分标签");
                }
                let entry = self.closed.pop().ok_or("没有最近关闭的标签")?;
                let index = if let Some(i) = self.files.iter().position(|e| e.path == entry.path) {
                    i
                } else {
                    self.files.push(entry);
                    self.files.len() - 1
                };
                self.selected = Some(index);
            }
        }
        Ok(())
    }
}
impl Tabs {
    pub(super) fn retarget(&mut self, from: &Path, to: &Path) {
        let session = &mut self.session;
        let absolute = if from.is_absolute() {
            None
        } else {
            std::path::absolute(from).ok()
        };
        let full = absolute.as_deref().unwrap_or(from);
        for item in session.files.iter_mut().chain(session.closed.iter_mut()) {
            if item.path == from
                || item.path == full
                || (!item.path.is_absolute()
                    && std::path::absolute(&item.path).ok().as_deref() == Some(full))
            {
                item.path = to.to_owned();
            }
        }
    }
    pub(super) fn previewing(&self) -> bool {
        self.preview.is_some()
    }
    pub(super) fn loading_preview(&self) -> bool {
        self.preview
            .as_ref()
            .is_some_and(|view| view.task.is_some())
    }
    pub(super) fn report(&self) -> serde_json::Value {
        serde_json::json!({
            "count": self.session.files.len(),
            "peek": self.preview.as_ref().is_some_and(|view| view.result.is_some()),
            "error": self.preview.as_ref().is_some_and(|view| view.error.is_some())
        })
    }
    pub(super) fn detach(&mut self) {
        self.session.selected = None;
        self.opening = None;
        self.hover = None;
    }
    pub(super) fn can_reopen(&self) -> bool {
        !self.session.closed.is_empty()
    }
    pub(super) fn reset_request(&mut self) {
        self.opening = None;
        self.hover = None;
    }
    pub(super) fn set_hover(&mut self, hover: Option<usize>) {
        self.hover = hover;
    }
}
impl ImageApp {
    fn tab_entry(&self) -> Option<Entry> {
        let path = self.current_file_path()?;
        let image = self.loaded.as_ref()?;
        let page = image
            .pdf
            .map(|p| ImageLoad::PdfPage(p.page, false))
            .or_else(|| {
                image
                    .tiff
                    .as_ref()
                    .map(|p| ImageLoad::TiffPage(p.selected_index))
            })
            .or_else(|| {
                image
                    .icon
                    .as_ref()
                    .map(|p| ImageLoad::IconEntry(p.selected_index))
            });
        Some(Entry {
            path,
            view: Some(Position {
                page,
                digest: image.source_sha256.clone(),
                zoom: self.zoom,
                fit: self.fit,
                pan: self.pan,
                long: self.long_image,
                fit_width: self.fit_width,
                offset: self.long_scroll,
            }),
        })
    }
    pub(super) fn keep_tab_position(&mut self) {
        if let Some(entry) = self.tab_entry() {
            let state = &mut self.tabs.session;
            if let Some(i) = state.selected {
                state.files[i] = entry;
            } else if state.files.len() < LIMIT {
                state.selected = Some(state.files.len());
                state.files.push(entry);
            }
        }
    }
    pub(super) fn commit_tab(&mut self) {
        let Some(current) = self.tab_entry() else {
            return;
        };
        if let Some((generation, session)) = self.tabs.opening.take()
            && generation == self.generation
            && let Some(selected) = session.selected
            && session.files[selected].path == current.path
        {
            if let Some(view) = &session.files[selected].view
                && current
                    .view
                    .as_ref()
                    .is_some_and(|cur| cur.digest == view.digest)
            {
                self.zoom = view.zoom;
                self.fit = view.fit;
                self.pan = view.pan;
                self.long_image = view.long;
                self.fit_width = view.fit_width;
                self.long_scroll = view.offset;
            }
            self.tabs.session = session;
        } else {
            let state = &mut self.tabs.session;
            if let Some(index) = state.files.iter().position(|e| e.path == current.path) {
                state.selected = Some(index);
            } else if let Some(index) = state.selected {
                state.files[index] = current;
            } else if state.files.len() < LIMIT {
                state.selected = Some(state.files.len());
                state.files.push(current);
            } else {
                state.selected = Some(0);
                state.files[0] = current;
            }
        }
        self.tabs.reveal = true;
    }
    pub(super) fn perform_tab(&mut self, command: Command, ctx: &egui::Context) {
        if self.loading || self.work.is_some() {
            return;
        }
        self.keep_tab_position();
        let mut next = self.tabs.session.clone();
        if let Err(msg) = next.plan(command) {
            self.toast(ctx, msg);
            return;
        }
        let Some(index) = next.selected else {
            return;
        };
        let entry = &next.files[index];
        if self.current_file_path().as_ref() == Some(&entry.path) {
            self.tabs.session = next;
            self.tabs.reveal = true;
            return;
        }
        self.close_inspector();
        self.browse.running = false;
        self.open_with_image_request(entry.path.clone(), entry.view.as_ref().and_then(|v| v.page));
        self.tabs.opening = Some((self.generation, next));
    }
    pub(super) fn tab_command(&mut self, command: Command, ctx: &egui::Context) {
        if self.loading || self.work.is_some() || self.dialog_open() || self.shutting_down {
            return;
        }
        let session = &mut self.tabs.session;
        match command {
            Command::Remove(i) if session.selected != Some(i) => {
                session.remove(i);
                self.tabs.reveal = true;
            }
            Command::Select(i) if session.selected == Some(i) => (),
            Command::Remove(_) if session.files.len() <= 1 => {
                self.toast(ctx, "这是最后一个图片标签")
            }
            Command::Reopen if session.closed.is_empty() => self.toast(ctx, "没有最近关闭的标签"),
            _ => self.request_intent(PendingIntent::Tabs(command), ctx),
        }
    }
    pub(super) fn open_tabs_dialog(&mut self, ctx: &egui::Context) {
        if self.loading || self.dialog_open() || self.work.is_some() {
            return;
        }
        if let Some(paths) = rfd::FileDialog::new()
            .set_title("在新标签中打开图片")
            .add_filter("图片 / RAW 内嵌预览 / PDF", browsing::EXTENSIONS)
            .pick_files()
        {
            self.tab_command(Command::Add(paths), ctx);
        }
    }
    pub(super) fn tabs_key(&mut self, ctx: &egui::Context) -> bool {
        let (m, t, w, tab, space) = ctx.input(|i| {
            (
                i.modifiers,
                i.key_pressed(egui::Key::T),
                i.key_pressed(egui::Key::W),
                i.key_pressed(egui::Key::Tab),
                i.key_pressed(egui::Key::Space),
            )
        });
        if self.reader.active() || ctx.text_edit_focused() {
            return false;
        }
        if m.is_none()
            && space
            && let Some(n) = self.tabs.hover
            && self.list_selected(ctx.viewport_rect().width())
        {
            self.peek(n, ctx);
            return true;
        }
        if !m.command || m.alt {
            return false;
        }
        if t {
            if m.shift {
                self.tab_command(Command::Reopen, ctx);
            } else {
                self.open_tabs_dialog(ctx);
            }
        } else if w && !m.shift {
            if let Some(i) = self.tabs.session.selected {
                self.tab_command(Command::Remove(i), ctx);
            }
        } else if tab {
            let session = &self.tabs.session;
            let n = session.files.len();
            if n > 0 {
                let to = session.selected.map_or(0, |i| {
                    if m.shift {
                        (i + n - 1) % n
                    } else {
                        (i + 1) % n
                    }
                });
                self.tab_command(Command::Select(to), ctx);
            }
        } else {
            return false;
        }
        true
    }
    pub(super) fn tab_strip(&mut self, ui: &mut egui::Ui, disabled: bool) {
        let state = &self.tabs.session;
        if self.toolbar_hidden
            || state.files.is_empty()
            || state.files.len() == 1 && state.selected.is_some()
        {
            return;
        }
        let palette = app_theme::palette(ui.ctx());
        let ctx = ui.ctx().clone();
        let mut command = None;
        let mut add = false;
        let mut drop_target = None;
        let dirty = self.unsaved();
        egui::Panel::top("file-tabs")
            .exact_size(38.)
            .frame(egui::Frame::NONE.fill(palette.panel))
            .show(ui, |ui| {
                if disabled || self.loading || self.work.is_some() {
                    ui.disable();
                }
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.;
                    ui.add_space(6.);
                    add = ui
                        .add(CompactAction::new(Icon::Plus, "新标签  Ctrl+T"))
                        .clicked();
                    let width = ((ui.available_width() - 10.) / state.files.len() as f32 - 5.)
                        .clamp(128., 208.);
                    egui::ScrollArea::horizontal()
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                        .id_salt("tab-scroll")
                        .show(ui, |ui| {
                            ui.horizontal_centered(|ui| {
                                for (i, item) in state.files.iter().enumerate() {
                                    let current = state.selected == Some(i);
                                    let (rect, _) = ui.allocate_exact_size(
                                        Vec2::new(width, 30.),
                                        egui::Sense::hover(),
                                    );
                                    let x_rect = Rect::from_center_size(
                                        rect.right_center() - Vec2::new(15., 0.),
                                        Vec2::splat(24.),
                                    );
                                    let mut text_rect = rect;
                                    text_rect.max.x = x_rect.left();
                                    let select = ui.interact(
                                        text_rect,
                                        ui.id().with(("tab", i)),
                                        egui::Sense::click_and_drag(),
                                    );
                                    let close = ui.interact(
                                        x_rect,
                                        ui.id().with(("close", i)),
                                        egui::Sense::click(),
                                    );
                                    if select.clicked() {
                                        command = Some(Command::Select(i));
                                    }
                                    if close.clicked() || select.middle_clicked() {
                                        command = Some(Command::Remove(i));
                                    }
                                    if select.drag_started() {
                                        self.tabs.dragging = Some(i);
                                    }
                                    let hovered = ui.input(|i| {
                                        i.pointer.hover_pos().is_some_and(|at| rect.contains(at))
                                    });
                                    let p = ui.painter_at(rect);
                                    if current || hovered || select.has_focus() {
                                        p.rect_filled(
                                            rect,
                                            7.,
                                            if current {
                                                palette.selected
                                            } else {
                                                palette.hover
                                            },
                                        );
                                    }
                                    if hovered && self.tabs.dragging.is_some() {
                                        p.vline(
                                            rect.left() + 1.,
                                            rect.y_range(),
                                            egui::Stroke::new(2., palette.accent),
                                        );
                                        drop_target = Some(i);
                                    }
                                    if current && self.tabs.reveal {
                                        select.scroll_to_me(Some(egui::Align::Center));
                                        self.tabs.reveal = false;
                                    }
                                    let label =
                                        item.path.file_name().unwrap_or_default().to_string_lossy();
                                    let fg = if current {
                                        palette.accent
                                    } else {
                                        palette.text
                                    };
                                    if current && dirty {
                                        p.circle_filled(
                                            rect.left_center() + Vec2::new(8., 0.),
                                            3.,
                                            palette.accent,
                                        );
                                    }
                                    let text = dialog_ui::short_path(ui, &label, width - 49.);
                                    p.text(
                                        rect.left_center() + Vec2::new(16., 0.),
                                        egui::Align2::LEFT_CENTER,
                                        text,
                                        egui::FontId::proportional(13.),
                                        fg,
                                    );
                                    select.widget_info(|| {
                                        egui::WidgetInfo::selected(
                                            egui::WidgetType::SelectableLabel,
                                            ui.is_enabled(),
                                            current,
                                            &*label,
                                        )
                                    });
                                    select
                                        .on_hover_text(item.path.display().to_string())
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    if close.hovered() || close.has_focus() {
                                        p.circle_filled(x_rect.center(), 10., palette.input);
                                    }
                                    for dir in [-1., 1.] {
                                        let d = Vec2::new(4., dir * 4.);
                                        p.line_segment(
                                            [x_rect.center() - d, x_rect.center() + d],
                                            egui::Stroke::new(1.3, fg),
                                        );
                                    }
                                    close.widget_info(|| {
                                        egui::WidgetInfo::labeled(
                                            egui::WidgetType::Button,
                                            ui.is_enabled(),
                                            "关闭标签",
                                        )
                                    });
                                    close
                                        .on_hover_text("关闭标签  Ctrl+W")
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                }
                            });
                        });
                });
            });
        if ctx.input(|i| i.pointer.any_released())
            && let Some(from) = self.tabs.dragging.take()
            && let Some(to) = drop_target
            && !disabled
        {
            self.tabs.session.reorder(from, to);
        }
        if let Some(c) = command {
            self.tab_command(c, &ctx);
        }
        if add {
            self.open_tabs_dialog(&ctx);
        }
    }

    pub(super) fn preview_tabs(&mut self) {
        if !self.smoke.as_ref().is_some_and(|s| s.isolated_input) {
            return;
        }
        self.keep_tab_position();
        let active = self.tabs.session.selected;
        let _ = self.tabs.session.plan(Command::Add(
            self.siblings.iter().take(5).cloned().collect(),
        ));
        self.tabs.session.selected = active;
    }
    pub(super) fn peek(&mut self, index: usize, ctx: &egui::Context) {
        if self.work.is_some() || self.loading {
            return;
        }
        let Some(path) = self.siblings.get(index).cloned() else {
            return;
        };
        let file = path.clone();
        self.tabs.preview = Some(QuickLook {
            started: self.frames,
            path,
            result: None,
            error: None,
            task: Some(tasks::Task::spawn(ctx, move |t| {
                let image = light_image_tool::pipeline::load(&file, t)?;
                image.pixels.prepare_display(t)?;
                Ok(image.pixels)
            })),
        });
        self.browse.running = false;
        ctx.request_repaint();
    }
    pub(super) fn quick_look(&mut self, ctx: &egui::Context) {
        let Some(mut peek) = self.tabs.preview.take() else {
            return;
        };
        if let Some(reply) = peek.task.as_ref().and_then(|a| a.poll(ctx)) {
            peek.task = None;
            match reply.and_then(|pixels| {
                let t = tasks::tiles(ctx, &pixels)?;
                Ok((pixels, t))
            }) {
                Ok(out) => peek.result = Some(out),
                Err(e) => peek.error = Some(e.to_string()),
            }
        }
        let mut open = ctx.input(|i| i.key_pressed(egui::Key::Enter));
        let index = self.siblings.iter().position(|path| path == &peek.path);
        let mut step = ctx.input(|i| {
            if i.key_pressed(egui::Key::ArrowRight) {
                1
            } else if i.key_pressed(egui::Key::ArrowLeft) {
                -1
            } else {
                0
            }
        });
        let outcome = dialog_ui::Dialog::new("quick-look", Icon::Fit, "快速预览", 858.).show(
            ctx,
            |ui, layout| {
                let name = peek.path.file_name().unwrap_or_default().to_string_lossy();
                ui.add(egui::Label::new(name).truncate())
                    .on_hover_text(peek.path.display().to_string());
                let size = Vec2::new(
                    ui.available_width(),
                    (layout.body_limit - 32.).clamp(80., 520.),
                );
                let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
                let palette = app_theme::palette(ui.ctx());
                ui.painter().rect_filled(rect, 9., palette.canvas);
                if let Some((pix, tiles)) = &peek.result {
                    let s = Vec2::new(pix.width() as f32, pix.height() as f32);
                    let target = Rect::from_center_size(
                        rect.center(),
                        s * (rect.shrink(6.).size() / s).min_elem(),
                    );
                    tasks::paint(ui, tiles, target);
                    open |= response.double_clicked();
                } else {
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        peek.error.as_deref().unwrap_or("正在载入…"),
                        egui::FontId::proportional(14.),
                        palette.text,
                    );
                }
                layout.footer(ui);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            index.is_some_and(|i| i > 0),
                            CompactAction::new(Icon::Previous, "上一张"),
                        )
                        .clicked()
                    {
                        step = -1;
                    }
                    if ui
                        .add_enabled(
                            index.is_some_and(|i| i + 1 < self.siblings.len()),
                            CompactAction::new(Icon::Next, "下一张"),
                        )
                        .clicked()
                    {
                        step = 1;
                    }
                    if !layout.compact {
                        dialog_ui::note(ui, "空格关闭  ·  Enter 打开");
                    }
                    dialog_ui::right(ui, |ui| {
                        if dialog_ui::action(
                            ui,
                            dialog_ui::Tone::Primary,
                            "打开",
                            peek.result.is_some(),
                        )
                        .clicked()
                        {
                            open = true;
                        }
                    });
                });
            },
        );
        if outcome.dismissed
            || outcome.cancel_requested
            || self.frames > peek.started && ctx.input(|i| i.key_pressed(egui::Key::Space))
        {
            return;
        }
        if open && peek.result.is_some() {
            self.request_intent(PendingIntent::Open(peek.path), ctx);
            return;
        }
        if step != 0
            && let Some(index) = index.and_then(|i| i.checked_add_signed(step))
            && index < self.siblings.len()
        {
            self.peek(index, ctx);
            return;
        }
        self.tabs.preview = Some(peek);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renames_follow_inactive_and_recently_closed_tabs_without_switching() {
        let mut tabs = Tabs::default();
        let a = PathBuf::from("a.png");
        let b = std::path::absolute("b.png").unwrap();
        let c = PathBuf::from("c.png");
        tabs.session
            .plan(Command::Add(vec![a.clone(), b, c.clone()]))
            .unwrap();
        tabs.session.plan(Command::Remove(2)).unwrap();
        let second = Path::new("moved.png");
        let third = Path::new("restored.png");
        tabs.retarget(Path::new("b.png"), second);
        tabs.retarget(&std::path::absolute(c).unwrap(), third);
        assert_eq!(tabs.session.selected, Some(0));
        assert_eq!(tabs.session.files[0].path, a);
        assert_eq!(tabs.session.files[1].path, second);
        tabs.session.plan(Command::Reopen).unwrap();
        assert_eq!(tabs.session.selected, Some(2));
        assert_eq!(tabs.session.files[2].path, third);
        assert!(!tabs.can_reopen());
    }
}
