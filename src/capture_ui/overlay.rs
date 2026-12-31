use super::*;
use crate::app::{
    markup::{self, Board, Tool},
    selection::{Map, PrimaryButtons, popup_rect, shade},
};
use egui::{Align2, FontId, Stroke, StrokeKind};
use light_image_tool::recognition::Source;
#[path = "geometry.rs"]
mod geometry;
#[path = "tools.rs"]
mod tools;

pub(super) struct Overlay {
    desktop: capture::Desktop,
    base: Bounds,
    image: Arc<Pixels>,
    tiles: Vec<Tile>,
    pick: geometry::Selection,
    pub(super) recent: Vec<Zone>,
    recalled: Option<usize>,
    snap: bool,
    annotate: bool,
    board: Board,
    lens: i32,
    bar: Option<Rect>,
    info: Option<Rect>,
    more: bool,
    dock: Dock,
    reader: recognition_ui::Reader,
    auto_text: bool,
    text_due: Option<(Zone, Instant)>,
    finish_text: bool,
    modifiers: egui::Modifiers,
    message: String,
    task: Option<Task<Done>>,
    isolated: bool,
    history: Option<(PathBuf, u32)>,
    title: String,
    attempts: u8,
    placed: bool,
    probe_frames: Option<u8>,
    _budget: light_image_tool::memory::Reservation,
}
#[derive(Default)]
struct Dock {
    screen: Option<Rect>,
    position: Option<Pos2>,
    drag_start: Option<Pos2>,
    hidden: bool,
}
impl Dock {
    fn grip(&mut self, ui: &mut egui::Ui, origin: Pos2) {
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(18., 32.), egui::Sense::click_and_drag());
        let p = app_theme::palette(ui.ctx());
        let color = if response.hovered() || response.dragged() {
            p.accent
        } else {
            p.muted
        };
        for x in [-2.5, 2.5] {
            for y in [-5., 0., 5.] {
                ui.painter()
                    .circle_filled(rect.center() + Vec2::new(x, y), 1.25, color);
            }
        }
        if response.double_clicked() {
            self.position = None;
            ui.ctx().request_repaint();
        } else if let Some(delta) = response.total_drag_delta() {
            self.position = Some(*self.drag_start.get_or_insert(origin) + delta);
            ui.ctx().request_repaint();
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            self.drag_start = None;
        }
        response
            .on_hover_cursor(egui::CursorIcon::Grab)
            .on_hover_text("拖动工具栏，双击恢复位置 · H 隐藏或显示");
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Command {
    Copy,
    Save,
    Read,
    CopyText,
    Codes,
    Refresh,
    Recall,
    Pin,
    Edit,
    Long,
    Cancel,
    Color,
}

impl Overlay {
    pub(super) fn new(
        ctx: &egui::Context,
        still: Still,
        options: &Options,
        history: Option<PathBuf>,
        serial: u64,
    ) -> Result<Self> {
        let Still {
            desktop,
            base,
            image,
            mode,
        } = still;
        let mut pick = geometry::Selection::default();
        if mode != Scope::Pick {
            pick.zone = Some(Zone::new(0, 0, base.w, base.h));
        }
        let budget = light_image_tool::memory::reserve(base.checked_bytes()? * 2)?;
        let tiles = tasks::tiles(ctx, &image)?;
        Ok(Self {
            desktop,
            base,
            image,
            tiles,
            pick,
            recent: Vec::new(),
            recalled: None,
            snap: options.snap,
            annotate: false,
            board: Board::default(),
            lens: 7,
            bar: None,
            info: None,
            more: false,
            dock: Dock::default(),
            reader: Default::default(),
            auto_text: options.pick_text && !cfg!(test),
            text_due: None,
            finish_text: false,
            modifiers: egui::Modifiers::NONE,
            message: String::new(),
            task: None,
            isolated: cfg!(test),
            history: history.map(|p| (p, options.days)),
            title: format!("gloamere-image · 截图 · {} · {serial}", std::process::id()),
            attempts: 0,
            placed: false,
            probe_frames: None,
            _budget: budget,
        })
    }
    pub(super) fn selected_bounds(&self) -> Option<Bounds> {
        self.pick.zone.map(|z| self.base.crop(z))
    }

    fn apply_refresh(
        &mut self,
        ctx: &egui::Context,
        desktop: capture::Desktop,
        image: Arc<Pixels>,
    ) -> Result<()> {
        if image.dimensions() != (self.base.w, self.base.h) {
            return Err(ToolError::Invalid("刷新尺寸不一致，已保留原画面".into()));
        }
        // Finish preparing the replacement before releasing any current data.
        let tiles = tasks::tiles(ctx, &image)?;
        self.tiles = tiles;
        self.desktop = desktop;
        self.image = image;
        self.reset_reader();
        self.message.clear();
        ctx.request_repaint();
        Ok(())
    }

    fn refresh(&mut self, ctx: &egui::Context) {
        if self.isolated || self.pick.active() || self.board.active_drag() {
            return;
        }
        let title = self.title.clone();
        let base = self.base;
        let screens = self.desktop.screens.clone();
        self.reset_reader();
        self.task = Some(Task::spawn(ctx, move |token| {
            let (desktop, image) = capture::refresh_picker(&title, base, &screens)?;
            image.prepare_display_with_alpha(token, Some(false))?;
            Ok(Done::Refreshed(desktop, Arc::new(image)))
        }));
        ctx.request_repaint();
    }

    fn recall(&mut self, reverse: bool) {
        let length = self.recent.len();
        if length == 0 {
            self.message = "还没有可用的选区".into();
        } else if !self.board.empty() {
            self.message = "请先撤销标注，再切换选区".into();
        } else {
            let index = self.recalled.map_or(0, |i| {
                if reverse {
                    (i + length - 1) % length
                } else {
                    (i + 1) % length
                }
            });
            self.recalled = Some(index);
            self.reset_reader();
            self.board = Board::default();
            self.pick.set(Some(self.recent[index]));
            self.annotate = false;
            self.dock = Dock::default();
            self.bar = None;
            self.info = None;
            self.message.clear();
        }
    }

    pub(super) fn pin_after_placement(&mut self) {
        self.isolated = true;
        self.auto_text = false;
        self.probe_frames = Some(0);
        let (w, h) = (self.base.w, self.base.h);
        self.pick
            .set(Some(Zone::new(w / 8, h / 8, w * 3 / 4, h * 3 / 4)));
    }

    fn reset_reader(&mut self) {
        self.reader.close();
        self.text_due = None;
        self.finish_text = false;
    }

    fn poll_reader(&mut self, ctx: &egui::Context) -> Option<Done> {
        self.reader.poll(ctx);
        if self.finish_text && !self.reader.pending() {
            // A failed or empty result must not turn a later manual copy
            // into a request to finish the screenshot.
            self.finish_text = false;
            if self.reader.copy_succeeded() {
                return Some(Done::Message("已复制选区文字".into()));
            }
        }
        None
    }

    fn track_text(&mut self, ctx: &egui::Context) {
        let zone = self.pick.zone.filter(|_| {
            !self.annotate && self.board.empty() && !self.pick.active() && self.task.is_none()
        });
        if self.reader.active() && self.reader.reading_area() != zone {
            self.reset_reader();
        }
        let Some(z) = zone.filter(|_| self.auto_text) else {
            self.text_due = None;
            return;
        };
        if self.reader.active() {
            return;
        }
        // Moving a handle should never launch an OCR worker for each frame.
        let due = match self.text_due {
            Some((old, time)) if old == z => time,
            _ => Instant::now() + Duration::from_millis(220),
        };
        self.text_due = Some((z, due));
        let wait = due.saturating_duration_since(Instant::now());
        if wait.is_zero() {
            // Recognize only the selected bytes. Returned glyphs are already
            // translated to the frozen desktop's physical pixel coordinates.
            self.reader
                .start_direct_in(Source::Image(self.image.clone()), Some(z), self.isolated);
            self.text_due = None;
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(wait);
        }
    }
    pub(super) fn builder(&self, ppp: f32) -> egui::ViewportBuilder {
        egui::ViewportBuilder::default()
            .with_title(&self.title)
            .with_visible(false)
            .with_decorations(false)
            .with_resizable(false)
            .with_active(true)
            .with_transparent(true)
            .with_taskbar(false)
            .with_clamp_size_to_monitor_size(false)
            .with_position(Pos2::new(self.base.x as f32, self.base.y as f32) / ppp)
            .with_inner_size(Vec2::new(self.base.w as f32, self.base.h as f32) / ppp)
            .with_window_level(egui::WindowLevel::AlwaysOnTop)
    }
    pub(super) fn present(&mut self, ctx: &egui::Context, id: egui::ViewportId) -> Result<bool> {
        if !self.placed && capture::place_overlay(&self.title, self.base)? {
            // Either viewport may paint first. Reveal once, immediately after
            // alignment. Focus sent before visibility leaves popup menus active.
            self.placed = true;
            ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Focus);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        Ok(self.placed)
    }
    fn output(&mut self, ctx: &egui::Context, cmd: Command, z: Zone) -> Result<Option<Done>> {
        if cmd == Command::Cancel {
            return Ok(Some(Done::Cancel));
        }
        if self.board.active_drag() || self.pick.active() {
            return Ok(None);
        }
        if self.isolated && matches!(cmd, Command::Copy | Command::Save | Command::Color) {
            return Err(ToolError::Invalid(
                "隔离测试不访问剪贴板或保存对话框".into(),
            ));
        }
        if cmd == Command::Refresh {
            self.refresh(ctx);
            return Ok(None);
        }
        if cmd == Command::Recall {
            self.recall(false);
            return Ok(None);
        }
        // Keyboard actions can target a hovered window before the first click.
        // Retain that exact region for asynchronous OCR and any retries.
        self.pick.set(Some(z));
        if cmd == Command::CopyText && self.board.empty() {
            if self.reader.pending() && !self.reader.busy() {
                return Ok(None);
            }
            self.annotate = false;
            self.board.choose(Tool::Select);
            if self.reader.reading_area() != Some(z) || self.reader.failed() {
                self.reader.start_direct_in(
                    Source::Image(self.image.clone()),
                    Some(z),
                    self.isolated,
                );
            }
            self.finish_text = true;
            self.reader.copy_recognized_text();
            ctx.request_repaint();
            return Ok(None);
        }
        if cmd == Command::Long {
            if !self.board.empty() {
                return Err(ToolError::Invalid(
                    "滚动前请撤销标注，拼接完成后可继续编辑".into(),
                ));
            }
            if z.w < 48 || z.h < 48 {
                return Err(ToolError::Invalid(
                    "请至少选择 48 × 48 像素的滚动区域".into(),
                ));
            }
            return Ok(Some(Done::Roll(
                self.base.crop(z),
                self.desktop
                    .screen([self.base.x + z.x as i32, self.base.y + z.y as i32]),
            )));
        }
        let dest = if cmd == Command::Save {
            let Some(p) = tasks::capture_destination("截图", tasks::large_capture(z.w, z.h))
            else {
                return Ok(None);
            };
            Some(p)
        } else {
            None
        };
        let composed = self.board.rendered(&self.image, z);
        let marks = self.board.commands(ctx)?;
        let img = self.image.clone();
        self.reset_reader();
        let history = self.history.clone();
        let bounds = self.base.crop(z);
        self.task = Some(Task::spawn(ctx, move |token| {
            let pixels = match composed {
                Some(ready) => ready,
                None => Arc::new(markup::region(&img, z, &marks, token)?),
            };
            if cmd == Command::Read {
                return Ok(Done::Read(pixels));
            }
            if cmd == Command::CopyText {
                return Ok(Done::CopyText(pixels));
            }
            if cmd == Command::Codes {
                return Ok(Done::Codes(pixels));
            }
            let action = match cmd {
                Command::Copy => Finish::Copy,
                Command::Pin => Finish::Pin(Some(bounds)),
                Command::Edit => Finish::Open,
                Command::Save => Finish::Save(dest.unwrap()),
                _ => return Err(ToolError::Cancelled),
            };
            finish(pixels, action, history, token)
        }));
        ctx.request_repaint();
        Ok(None)
    }

    pub(super) fn frame(&mut self, ui: &mut egui::Ui) -> Result<Option<Done>> {
        let ctx = &ui.ctx().clone();
        let mut modifiers = std::mem::replace(&mut self.modifiers, ctx.input(|i| i.modifiers));
        if !self.placed {
            self.attempts += 1;
            if !self.present(ctx, ctx.viewport_id())? && self.attempts > 15 {
                return Err(ToolError::Invalid(
                    "窗口无法与显示器对齐，请选择单屏截图".into(),
                ));
            }
            ctx.request_repaint();
        }
        // Native frames may include an extra row for a window shadow. Keep
        // the source at exactly one physical pixel per destination pixel.
        let view = if ctx.viewport_id() == egui::ViewportId::ROOT {
            ui.max_rect()
        } else {
            Rect::from_min_size(
                ui.max_rect().min,
                Vec2::new(self.base.w as f32, self.base.h as f32) / ctx.pixels_per_point(),
            )
        };
        let size = [self.base.w, self.base.h];
        let map = Map { rect: view, size };
        let response = ui.interact(view, ui.id().with("desktop"), egui::Sense::click_and_drag());
        if let Some(task) = &self.task {
            if let Some(result) = task.poll(ctx) {
                self.task = None;
                match result {
                    Ok(Done::Refreshed(desktop, image)) => {
                        if let Err(e) = self.apply_refresh(ctx, desktop, image) {
                            self.message = e.to_string();
                        }
                    }
                    Ok(Done::Read(pixels)) => {
                        self.reader.start(
                            Source::Image(pixels),
                            recognition_ui::Action::Text,
                            true,
                            self.isolated,
                        );
                    }
                    Ok(Done::CopyText(pixels)) => {
                        self.reader.start(
                            Source::Image(pixels),
                            recognition_ui::Action::Text,
                            true,
                            self.isolated,
                        );
                        self.finish_text = true;
                        self.reader.copy_recognized_text();
                    }
                    Ok(Done::Codes(pixels)) => {
                        self.reader.start(
                            Source::Image(pixels),
                            recognition_ui::Action::Codes,
                            true,
                            self.isolated,
                        );
                    }
                    Ok(done) => return Ok(Some(done)),
                    Err(e) => self.message = e.to_string(),
                }
            } else {
                tasks::paint(ui, &self.tiles, view);
                if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    task.cancel();
                }
                if let Some(area) = self.pick.zone {
                    let rect = map.project(area);
                    shade(ui.painter(), view, rect);
                    self.board.draw(
                        ui,
                        Map {
                            rect,
                            size: [area.w, area.h],
                        },
                    );
                }
                badge(ui, view, view.center(), "正在处理选区   ·   Esc 取消");
                return Ok(None);
            }
        }
        tasks::paint(ui, &self.tiles, view);
        if ctx.input(|i| i.viewport().close_requested()) {
            return Ok(Some(Done::Cancel));
        }
        let first = Pos2::new(
            (self.desktop.cursor[0] - self.base.x) as f32,
            (self.desktop.cursor[1] - self.base.y) as f32,
        );
        let pointer = ctx.input(|i| i.pointer.latest_pos()).unwrap_or_else(|| {
            view.clamp(
                view.min
                    + first.to_vec2() * (view.size() / Vec2::new(size[0] as f32, size[1] as f32)),
            )
        });
        let pt = map.point(pointer);
        let screen_pt = [self.base.x + pt.x as i32, self.base.y + pt.y as i32];
        let monitor = self
            .base
            .local(self.desktop.screen(screen_pt))
            .map(|z| map.project(z))
            .unwrap_or(view);
        let escape =
            ctx.input(|i| i.key_pressed(egui::Key::Escape) || i.pointer.secondary_clicked());
        if self.reader.active() && !self.reader.is_direct() {
            self.info = None;
            self.bar = None;
            if escape {
                if self.finish_text {
                    self.reset_reader();
                } else {
                    self.reader.escape();
                }
                ctx.request_repaint();
                return Ok(None);
            }
            if let Some(done) = self.poll_reader(ctx) {
                return Ok(Some(done));
            }
            if let Some(z) = self.pick.zone {
                let area = map.project(z);
                shade(ui.painter(), view, area);
                if !self.board.empty() {
                    self.board.input(
                        ui,
                        &response,
                        Map {
                            rect: area,
                            size: [z.w, z.h],
                        },
                        false,
                        &self.image,
                        z,
                    );
                }
                self.reader.key(ctx);
                if !ctx.text_edit_focused() && copied(ctx) {
                    self.reader.copy();
                }
                let safe = self.dock_screen(map, monitor, area);
                self.reader.overlay(ui, &response, area, safe, true, true);
            }
            return Ok(None);
        }
        let typing = ctx.text_edit_focused();
        let mut cmd = None;
        if let Some(n) = &mut self.probe_frames {
            if self.placed && capture::overlay_visible(&self.title) {
                *n = n.saturating_add(1);
            }
            ctx.request_repaint();
        }
        if escape {
            if self.finish_text {
                self.reset_reader();
                ctx.request_repaint();
                return Ok(None);
            }
            if self.reader.owns_copy() {
                self.reader.escape();
                ctx.request_repaint();
                return Ok(None);
            }
            self.reset_reader();
            if typing {
                ctx.memory_mut(|m| m.stop_text_input());
                return Ok(None);
            }
            if self.annotate {
                self.annotate = false;
                self.board.choose(Tool::Select);
            } else if !self.board.empty() {
                self.board = Board::default();
                self.pick.set(None);
            } else if self.pick.zone.is_some() {
                self.pick.set(None);
            } else {
                return Ok(Some(Done::Cancel));
            }
            self.bar = None;
            self.info = None;
            self.message.clear();
            self.dock = Dock::default();
            ctx.request_repaint();
            return Ok(None);
        }
        let buttons = ctx.input(PrimaryButtons::read);
        let origin = buttons
            .press
            .or_else(|| ctx.input(|i| i.pointer.press_origin()))
            .unwrap_or(pointer);
        let previous_zone = self.pick.zone;
        let outside = self.bar.is_none_or(|r| !r.contains(origin))
            && self.info.is_none_or(|r| !r.contains(origin))
            && self.dock.drag_start.is_none();
        let popup = self.reader.popup.is_some_and(|r| r.contains(origin));
        let text_hit = !buttons.modifiers.alt
            && self.pick.inside(map, origin)
            && self.reader.wants_pointer(view, Some(origin));
        if self.pick.zone.is_some()
            && !typing
            && !self.board.active_drag()
            && !self.pick.active()
            && let Some(tool) = ctx.input(|i| i.events.iter().find_map(mark_shortcut))
        {
            self.toggle_tool(tool);
            self.dock.hidden = false;
        }
        if self.pick.zone.is_some() && !typing && !self.board.active_drag() && !self.pick.active() {
            // Consume exactly once, including over the tools and after Esc
            // leaves drawing mode. Text editor undo remains local to the field.
            let history = ctx.input_mut(|i| {
                use egui::{Key, Modifiers};
                if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                    || i.consume_key(Modifiers::COMMAND, Key::Y)
                {
                    Some(true)
                } else if i.consume_key(Modifiers::COMMAND, Key::Z) {
                    Some(false)
                } else {
                    None
                }
            });
            if let Some(redo) = history {
                self.board.undo(redo);
                self.message.clear();
            }
        }
        let can_resize = self.board.empty() && !self.annotate;
        if self.pick.zone.is_some()
            && !typing
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::H))
        {
            self.dock.hidden = !self.dock.hidden;
            self.dock.drag_start = None;
            self.bar = None;
            self.info = None;
        }
        if !typing {
            if self.reader.owns_copy() {
                self.reader.key(ctx);
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F5)) {
                self.refresh(ctx);
            }
            if !self.pick.active()
                && !self.board.active_drag()
                && let Some(back) = ctx.input(|i| {
                    i.events.iter().find_map(|e| match e {
                        egui::Event::Key {
                            key: egui::Key::R,
                            modifiers,
                            pressed: true,
                            repeat: false,
                            ..
                        } if modifiers.is_none() || modifiers.shift_only() => Some(modifiers.shift),
                        _ => None,
                    })
                })
            {
                self.recall(back);
            }
            if can_resize && !self.pick.active() {
                if self.pick.zone.is_none() && ctx.input(|i| i.key_pressed(egui::Key::Space)) {
                    self.snap = !self.snap;
                }
                if !self.reader.owns_copy()
                    && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::A))
                {
                    self.pick.set(Some(Zone::new(0, 0, size[0], size[1])));
                }
                if ctx.input(|i| i.key_pressed(egui::Key::M)) {
                    self.pick
                        .set(self.base.local(self.desktop.screen(screen_pt)));
                }
                self.pick.key(ctx, size);
            }
            // A quick chord can be pressed and released in one frame. Match
            // the modifiers recorded on the key event, not the end-of-frame state.
            cmd = ctx.input(|i| {
                i.events
                    .iter()
                    .find_map(|event| shortcut(event, &mut modifiers))
            });
            if self.reader.owns_copy()
                && cmd == Some(Command::Copy)
                && !ctx.input(|i| i.key_pressed(egui::Key::Enter))
            {
                self.reader.copy();
                cmd = None;
            }
            if cmd == Some(Command::Color) && !outside {
                cmd = None;
            }
            if cmd == Some(Command::Color) && !self.isolated {
                let color = self.hex(pt);
                light_image_tool::clipboard::ClipboardAdapter::new()
                    .copy_text(&color)
                    .map_err(|e| ToolError::Invalid(e.to_string()))?;
                return Ok(Some(Done::Message(format!("已复制 {color}"))));
            }
        }
        let hit_pt = buttons
            .release
            .map(|p| {
                let q = map.point(p);
                [self.base.x + q.x as i32, self.base.y + q.y as i32]
            })
            .unwrap_or(screen_pt);
        let target = self.preselect(hit_pt);
        if can_resize {
            self.pick.interact(
                ui,
                &response,
                map,
                target,
                outside && !popup && !text_hit,
                buttons,
            );
        }
        if previous_zone != self.pick.zone
            && self.board.empty()
            && (self.board.can_undo(true) || self.board.can_undo(false))
        {
            // Layer history belongs to the original crop's coordinate system.
            self.board = Board::default();
        }
        if self.pick.active() {
            self.message.clear();
            self.recalled = None;
        }
        self.track_text(ctx);
        if !self.annotate
            && outside
            && !text_hit
            && !popup
            && response.double_clicked()
            && self
                .pick
                .zone
                .is_some_and(|z| map.project(z).contains(pointer))
        {
            cmd = Some(Command::Copy);
        }
        let Some(z) = self.pick.zone.or(target.filter(|_| !self.pick.active())) else {
            self.bar = None;
            self.info = None;
            self.aim(ui, pointer, map, monitor);
            return Ok(None);
        };
        let rect = map.project(z);
        let confirmed = self.pick.zone.is_some();
        let accent = Color32::from_rgb(17, 214, 169);
        let painter = ui.painter();
        shade(painter, view, rect);
        painter.rect_stroke(
            rect,
            1.,
            Stroke::new(3., Color32::from_black_alpha(80)),
            StrokeKind::Outside,
        );
        painter.rect_stroke(rect, 1., Stroke::new(1.6, accent), StrokeKind::Outside);
        if confirmed && can_resize {
            for p in [
                rect.min,
                rect.max,
                rect.left_bottom(),
                rect.right_top(),
                rect.center_top(),
                rect.center_bottom(),
                rect.left_center(),
                rect.right_center(),
            ] {
                painter.circle(
                    p,
                    3.8,
                    Color32::WHITE,
                    Stroke::new(1.5, Color32::from_rgb(0, 146, 120)),
                );
            }
        }
        let monitor = if confirmed && !self.pick.active() {
            self.dock_screen(map, monitor, rect)
        } else {
            self.dock = Dock::default();
            monitor
        };
        let visible = rect.intersect(monitor);
        let safe = if visible.is_positive() { monitor } else { view };
        let anchor = if visible.is_positive() { visible } else { rect };
        if self.reader.is_direct() {
            self.reader
                .overlay(ui, &response, view, safe, outside || popup, true);
        }
        let label = if confirmed {
            let hidden = if self.dock.hidden {
                "    H 显示工具栏"
            } else {
                ""
            };
            format!("{} × {}  px{hidden}", z.w, z.h)
        } else {
            format!("窗口    {} × {}", z.w, z.h)
        };
        if !confirmed || self.pick.active() || self.dock.hidden {
            badge(ui, safe, anchor.min + Vec2::new(64., -23.), &label);
        }
        if !confirmed || self.pick.active() {
            self.bar = None;
            self.info = None;
            self.aim(ui, pointer, map, safe);
        } else {
            if self.annotate || !self.board.empty() {
                self.board.input(
                    ui,
                    &response,
                    Map {
                        rect,
                        size: [z.w, z.h],
                    },
                    self.annotate && outside,
                    &self.image,
                    z,
                );
            }
            if self.reader.owns_copy() {
                // A text selection has its own floating actions. Do not
                // cover those with the image toolbar on a one-line crop.
                self.bar = None;
                self.info = None;
            } else if !self.board.active_drag() && !self.dock.hidden {
                let (bar, choice) = self.toolbar(ui, safe, anchor);
                self.bar = Some(bar);
                cmd = self.info_bar(ui, safe, anchor, z).or(choice).or(cmd);
                if !self.message.is_empty() {
                    badge(
                        ui,
                        safe,
                        bar.center_bottom() + Vec2::new(0., 23.),
                        &self.message,
                    );
                }
            }
        }
        if let Some(frames) = self.probe_frames {
            if frames >= 4 {
                self.probe_frames = None;
                return self.output(ctx, Command::Pin, z);
            }
            return Ok(None);
        }
        if let Some(cmd) = cmd {
            match self.output(ctx, cmd, z) {
                Err(e) => {
                    self.message = e.to_string();
                    ctx.request_repaint();
                }
                ok => return ok,
            }
        }
        // Only apply results after this frame's gestures, refresh and
        // annotation choices have invalidated the previous crop.
        if self.reader.is_direct() {
            return Ok(self.poll_reader(ctx));
        }
        Ok(None)
    }
    fn dock_screen(&mut self, map: Map, pointer_screen: Rect, selection: Rect) -> Rect {
        // Keep controls on one screen as the pointer crosses a seam. Recall
        // and keyboard nudges may put the crop entirely on another display.
        let preferred = self.dock.screen.unwrap_or(pointer_screen);
        let screen = self
            .desktop
            .screens
            .iter()
            .filter_map(|&bounds| self.base.local(bounds))
            .map(|zone| map.project(zone))
            .filter(|r| r.intersect(selection).is_positive())
            .max_by(|a, b| {
                (*a == preferred).cmp(&(*b == preferred)).then_with(|| {
                    a.intersect(selection)
                        .area()
                        .total_cmp(&b.intersect(selection).area())
                })
            })
            .unwrap_or(map.rect);
        self.dock.screen = Some(screen);
        screen
    }

    fn toggle_tool(&mut self, tool: Tool) {
        self.reset_reader();
        self.annotate = !self.annotate || self.board.tool != tool;
        self.board
            .choose(if self.annotate { tool } else { Tool::Select });
        self.message.clear();
    }

    fn preselect(&self, pt: [i32; 2]) -> Option<Zone> {
        if !self.snap {
            return None;
        }
        // A maximized window or the shell desktop must not look like a
        // completed screenshot. Only an explicit M or Ctrl+A selects a screen.
        let hit = self.desktop.windows.iter().find(|w| w.contains(pt))?;
        let screen = self.desktop.screen(pt);
        let part = screen.local(*hit)?;
        if u64::from(part.w) * u64::from(part.h) * 10
            >= u64::from(screen.w) * u64::from(screen.h) * 9
        {
            return None;
        }
        self.base.local(*hit)
    }

    fn aim(&mut self, ui: &egui::Ui, pointer: Pos2, map: Map, safe: Rect) {
        let d: f32 = ui.input(|i| {
            i.raw
                .events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::MouseWheel { delta, .. } => Some(delta.y),
                    _ => None,
                })
                .sum()
        });
        if d != 0. {
            self.lens = (self.lens + d.signum() as i32).clamp(4, 16);
        }
        if !self.pick.active() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        self.magnifier(ui, pointer, map, safe);
        if !self.message.is_empty() {
            badge(
                ui,
                safe,
                safe.center_top() + Vec2::new(0., 38.),
                &self.message,
            );
        }
    }

    fn hex(&self, pt: Pos2) -> String {
        let p = self.image.get_pixel(
            (pt.x as u32).min(self.base.w - 1),
            (pt.y as u32).min(self.base.h - 1),
        );
        format!("#{:02X}{:02X}{:02X}", p[0], p[1], p[2])
    }
    fn magnifier(&self, ui: &egui::Ui, pos: Pos2, map: Map, safe: Rect) {
        let pt = map.point(pos);
        let hint = if self.pick.active() {
            None
        } else if self.recent.is_empty() {
            Some("拖动框选  ·  Esc 取消")
        } else {
            Some("R 上次选区  ·  F5 刷新")
        };
        let foot = if hint.is_some() { 21. } else { 0. };
        let size = Vec2::new(154., 139. + foot);
        let x = if pos.x + size.x + 28. > safe.right() {
            pos.x - size.x - 22.
        } else {
            pos.x + 22.
        };
        let y = if pos.y + size.y + 24. > safe.bottom() {
            pos.y - size.y - 22.
        } else {
            pos.y + 22.
        };
        let rect = Rect::from_min_size(
            Pos2::new(x.max(safe.left() + 4.), y.max(safe.top() + 4.)),
            size,
        );
        let p = ui.painter();
        p.rect(
            rect,
            10.,
            Color32::from_rgb(27, 33, 39),
            Stroke::new(1., Color32::from_white_alpha(110)),
            StrokeKind::Inside,
        );
        let preview = Rect::from_min_size(rect.min + Vec2::splat(5.), Vec2::new(144., 99.));
        let side = self.lens as f32;
        let mid = preview.center();
        let image = Rect::from_min_size(
            mid - (pt.to_vec2().floor() + Vec2::splat(0.5)) * side,
            Vec2::new(self.base.w as f32, self.base.h as f32) * side,
        );
        let clip = ui.painter_at(preview);
        for tile in &self.tiles {
            let r = tile.destination(image);
            if preview.intersects(r) {
                clip.image(
                    tile.texture.id(),
                    r,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
                    Color32::WHITE,
                );
            }
        }
        if side >= 6. {
            let grid = Stroke::new(0.75, Color32::from_black_alpha(35));
            for i in -14..=14 {
                let off = (i as f32 + 0.5) * side;
                clip.vline(mid.x + off, preview.y_range(), grid);
                clip.hline(preview.x_range(), mid.y + off, grid);
            }
        }
        let center = Rect::from_center_size(mid, Vec2::splat(side));
        clip.rect_stroke(
            center.expand(1.),
            0.,
            Stroke::new(2., Color32::BLACK),
            StrokeKind::Outside,
        );
        clip.rect_stroke(
            center,
            0.,
            Stroke::new(1., Color32::WHITE),
            StrokeKind::Outside,
        );
        let col = self.image.get_pixel(
            (pt.x as u32).min(self.base.w - 1),
            (pt.y as u32).min(self.base.h - 1),
        );
        let dot = rect.left_bottom() + Vec2::new(16., -17. - foot);
        p.circle(
            dot,
            5.5,
            Color32::from_rgb(col[0], col[1], col[2]),
            Stroke::new(0.8, Color32::from_white_alpha(146)),
        );
        let text = format!("  {}  ·  {}×", self.hex(pt), self.lens);
        p.text(
            rect.center_bottom() - Vec2::new(0., 17. + foot),
            Align2::CENTER_CENTER,
            text,
            FontId::monospace(13.),
            Color32::WHITE,
        );
        if let Some(hint) = hint {
            p.text(
                rect.center_bottom() - Vec2::new(0., 15.),
                Align2::CENTER_CENTER,
                hint,
                FontId::proportional(12.),
                Color32::from_rgb(184, 203, 210),
            );
        }
    }
}
#[path = "overlay_preview.rs"]
mod preview;
pub(super) use preview::Preview;
fn mark_shortcut(event: &egui::Event) -> Option<Tool> {
    use egui::Key;
    let egui::Event::Key {
        key,
        modifiers,
        pressed: true,
        repeat: false,
        ..
    } = event
    else {
        return None;
    };
    if !modifiers.is_none() {
        return None;
    }
    match key {
        Key::V => Some(Tool::Select),
        Key::D => Some(Tool::Box),
        Key::O => Some(Tool::Oval),
        Key::A => Some(Tool::Arrow),
        Key::B => Some(Tool::Pen),
        Key::T => Some(Tool::Text),
        Key::N => Some(Tool::Number),
        Key::X => Some(Tool::Block),
        _ => None,
    }
}

fn shortcut(event: &egui::Event, held: &mut egui::Modifiers) -> Option<Command> {
    use egui::{Event, Key};
    // egui-winit translates Ctrl+C and Ctrl+Shift+C into the same Copy
    // event. Replay modifier changes in order, including across frames.
    match event {
        Event::ModifiersChanged(m) => *held = *m,
        Event::WindowFocused(false) => *held = egui::Modifiers::NONE,
        Event::Copy if held.command && held.shift && !held.alt => return Some(Command::CopyText),
        Event::Copy => return Some(Command::Copy),
        _ => {}
    }
    let Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers,
        ..
    } = event
    else {
        return None;
    };
    match key {
        Key::T if modifiers.command_only() => Some(Command::Pin),
        Key::S if modifiers.command_only() => Some(Command::Save),
        Key::Enter => Some(Command::Copy),
        Key::C if modifiers.command && modifiers.shift && !modifiers.alt => Some(Command::CopyText),
        Key::C if modifiers.command_only() => Some(Command::Copy),
        Key::C if modifiers.shift_only() => Some(Command::Read),
        Key::Q if modifiers.is_none() => Some(Command::Codes),
        Key::D if modifiers.shift_only() => Some(Command::Codes),
        Key::C if modifiers.is_none() => Some(Command::Color),
        Key::L if modifiers.is_none() => Some(Command::Long),
        _ => None,
    }
}

fn copied(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy)))
}

fn badge(ui: &egui::Ui, area: Rect, at: Pos2, label: &str) {
    let p = ui.painter();
    let galley = p.layout(
        label.into(),
        FontId::proportional(13.),
        Color32::WHITE,
        (area.width() - 32.).max(30.),
    );
    let size = galley.size() + Vec2::new(22., 12.);
    let min = (at - size * 0.5)
        .min(area.max - size - Vec2::splat(5.))
        .max(area.min + Vec2::splat(5.));
    p.rect_filled(
        Rect::from_min_size(min, size),
        7.,
        Color32::from_black_alpha(207),
    );
    p.galley(min + Vec2::new(11., 6.), galley, Color32::WHITE);
}

#[cfg(test)]
#[path = "overlay_tests.rs"]
mod tests;
