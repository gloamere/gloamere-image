use super::*;
use crate::app::{
    controls::{Style, button},
    markup::{self, Board, Tool},
    selection::{Map, popup_rect, shade},
};
use egui::{Align2, FontId, Stroke, StrokeKind};
use light_image_tool::recognition::Source;
#[path = "geometry.rs"]
mod geometry;

pub(super) struct Overlay {
    desktop: capture::Desktop,
    base: Bounds,
    image: Arc<Pixels>,
    tiles: Vec<Tile>,
    pick: geometry::Selection,
    snap: bool,
    annotate: bool,
    board: Board,
    lens: i32,
    bar: Option<Rect>,
    dock: Dock,
    reader: recognition_ui::Reader,
    message: String,
    task: Option<Task<Done>>,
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
            snap: options.snap,
            annotate: false,
            board: Board::default(),
            lens: 7,
            bar: None,
            dock: Dock::default(),
            reader: Default::default(),
            message: String::new(),
            task: None,
            history: history.map(|p| (p, options.days)),
            title: format!("gloamere-image · 截图 · {} · {serial}", std::process::id()),
            attempts: 0,
            placed: false,
            probe_frames: None,
            _budget: budget,
        })
    }
    pub(super) fn pin_after_placement(&mut self) {
        self.probe_frames = Some(0);
        let (w, h) = (self.base.w, self.base.h);
        self.pick
            .set(Some(Zone::new(w / 8, h / 8, w * 3 / 4, h * 3 / 4)));
    }
    pub(super) fn builder(&self, ppp: f32) -> egui::ViewportBuilder {
        egui::ViewportBuilder::default()
            .with_title(&self.title)
            .with_decorations(false)
            .with_resizable(false)
            .with_active(true)
            .with_taskbar(false)
            .with_clamp_size_to_monitor_size(false)
            .with_position(Pos2::new(self.base.x as f32, self.base.y as f32) / ppp)
            .with_inner_size(Vec2::new(self.base.w as f32, self.base.h as f32) / ppp)
            .with_window_level(egui::WindowLevel::AlwaysOnTop)
    }
    fn output(&mut self, ctx: &egui::Context, cmd: Command, z: Zone) -> Result<Option<Done>> {
        if cmd == Command::Cancel {
            return Ok(Some(Done::Cancel));
        }
        if self.board.active_drag() || self.pick.active() {
            return Ok(None);
        }
        // Keyboard actions can target a hovered window before the first click.
        // Retain that exact region for asynchronous OCR and any retries.
        self.pick.set(Some(z));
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
        if !self.placed {
            if self.attempts == 0 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            self.attempts += 1;
            self.placed = capture::place_overlay(&self.title, self.base)?;
            if !self.placed && self.attempts > 15 {
                return Err(ToolError::Invalid(
                    "窗口无法与显示器对齐，请选择单屏截图".into(),
                ));
            }
            ctx.request_repaint();
        }
        let view = ui.max_rect();
        let size = [self.base.w, self.base.h];
        let map = Map { rect: view, size };
        let response = ui.interact(view, ui.id().with("desktop"), egui::Sense::click_and_drag());
        tasks::paint(ui, &self.tiles, view);
        if let Some(task) = &self.task {
            if let Some(result) = task.poll(ctx) {
                self.task = None;
                match result {
                    Ok(Done::Read(pixels)) => {
                        self.reader.start(
                            Source::Image(pixels),
                            recognition_ui::Action::Text,
                            true,
                            false,
                        );
                    }
                    Ok(done) => return Ok(Some(done)),
                    Err(e) => self.message = e.to_string(),
                }
            } else {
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
        if ctx.input(|i| i.viewport().close_requested()) {
            return Ok(Some(Done::Cancel));
        }
        let pointer = ctx
            .input(|i| i.pointer.latest_pos())
            .unwrap_or(view.center());
        let pt = map.point(pointer);
        let screen_pt = [self.base.x + pt.x as i32, self.base.y + pt.y as i32];
        let monitor = self
            .base
            .local(self.desktop.screen(screen_pt))
            .map(|z| map.project(z))
            .unwrap_or(view);
        let escape =
            ctx.input(|i| i.key_pressed(egui::Key::Escape) || i.pointer.secondary_clicked());
        if self.reader.active() {
            self.reader.poll(ctx);
            if escape {
                self.reader.escape();
                ctx.request_repaint();
                return Ok(None);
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
                self.reader.overlay(ui, &response, area, view, true, true);
            }
            return Ok(None);
        }
        let typing = ctx.text_edit_focused();
        let mut cmd = None;
        if let Some(n) = &mut self.probe_frames {
            if self.placed {
                *n = n.saturating_add(1);
            }
            ctx.request_repaint();
        }
        let can_resize = self.board.empty() && !self.annotate;
        if escape {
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
            self.dock = Dock::default();
            ctx.request_repaint();
            return Ok(None);
        }
        let outside = self.bar.is_none_or(|r| !r.expand(3.).contains(pointer))
            && self.dock.drag_start.is_none();
        if self.pick.zone.is_some()
            && !typing
            && !self.board.active_drag()
            && !self.pick.active()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::B))
        {
            self.annotate = true;
            self.board.choose(Tool::Pen);
            self.dock.hidden = false;
        }
        if self.pick.zone.is_some()
            && !typing
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::H))
        {
            self.dock.hidden = !self.dock.hidden;
            self.dock.drag_start = None;
            self.bar = None;
        }
        if !typing {
            if can_resize {
                if ctx.input(|i| i.key_pressed(egui::Key::Space)) {
                    self.snap = !self.snap;
                    self.pick.set(None);
                }
                if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::A)) {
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
            cmd = ctx.input(|i| i.events.iter().find_map(shortcut));
            if cmd == Some(Command::Color) && !outside {
                cmd = None;
            }
            if cmd == Some(Command::Color) {
                let color = self.hex(pt);
                light_image_tool::clipboard::ClipboardAdapter::new()
                    .copy_text(&color)
                    .map_err(|e| ToolError::Invalid(e.to_string()))?;
                return Ok(Some(Done::Message(format!("已复制 {color}"))));
            }
        }
        let target = self.desktop.hover(self.base, screen_pt, self.snap);
        if can_resize {
            self.pick.interact(ui, &response, map, target, outside);
        }
        if !self.annotate
            && outside
            && response.double_clicked()
            && self
                .pick
                .zone
                .is_some_and(|z| map.project(z).contains(pointer))
        {
            cmd = Some(Command::Copy);
        }
        let Some(z) = self.pick.zone.or(target) else {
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
            // A selection can straddle two displays. Crossing the seam while
            // reaching for a button must not move the buttons to another screen.
            *self.dock.screen.get_or_insert(monitor)
        } else {
            self.dock = Dock::default();
            monitor
        };
        let visible = rect.intersect(monitor);
        let safe = if visible.is_positive() { monitor } else { view };
        let anchor = if visible.is_positive() { visible } else { rect };
        let label = if confirmed {
            let hidden = if self.dock.hidden {
                "    H 显示工具栏"
            } else {
                ""
            };
            format!("{} × {}  px{hidden}", z.w, z.h)
        } else if self.snap {
            format!("窗口    {} × {}", z.w, z.h)
        } else {
            format!("显示器    {} × {}", z.w, z.h)
        };
        badge(ui, safe, anchor.min + Vec2::new(64., -23.), &label);
        if !confirmed || self.pick.active() {
            self.bar = None;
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
            self.magnifier(ui, pointer, map, safe);
            if !self.pick.active() {
                badge(
                    ui,
                    safe,
                    safe.center_top() + Vec2::new(0., 34.),
                    "拖动框选    单击选取    空格切换窗口 / 单屏    C 取色    Esc 退出",
                );
            }
        } else {
            let menu = if self.board.tool == Tool::Pen {
                if safe.width() < 475. { 246. } else { 176. }
            } else if self.board.tool == Tool::Text || self.board.tool == Tool::Select {
                198.
            } else {
                132.
            };
            let w = if self.annotate {
                512.
            } else if safe.width() < 530. {
                372.
            } else {
                518.
            };
            let rows = ((w / (safe.width() - 18.).max(145.)).ceil() as usize).clamp(1, 5);
            let h = if self.annotate {
                menu + 39. * (rows - 1) as f32
            } else {
                48. + 36. * (rows - 1) as f32
            };
            let mut bar = popup_rect(safe, anchor, w, h);
            if let Some(pos) = self.dock.position {
                let min = pos
                    .min(safe.max - bar.size() - Vec2::splat(6.))
                    .max(safe.min + Vec2::splat(6.));
                bar = Rect::from_min_size(min, bar.size());
            }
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
            if !self.board.active_drag() && !self.dock.hidden {
                let result = self.toolbar(ui, bar);
                self.bar = Some(result.0);
                if result.1.is_some() {
                    cmd = result.1;
                }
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
        Ok(None)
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
        let size = Vec2::new(154., 139.);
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
        let preview = rect
            .shrink(5.)
            .shrink2(Vec2::new(0., 15.))
            .translate(Vec2::new(0., -15.));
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
        let pos = map.point(pos);
        let col = self.image.get_pixel(
            (pos.x.max(0.) as u32).min(self.base.w - 1),
            (pos.y.max(0.) as u32).min(self.base.h - 1),
        );
        let dot = rect.left_bottom() + Vec2::new(16., -17.);
        p.circle(
            dot,
            5.5,
            Color32::from_rgb(col[0], col[1], col[2]),
            Stroke::new(0.8, Color32::from_white_alpha(146)),
        );
        let text = format!("  {}  ·  {}×", self.hex(pt), self.lens);
        p.text(
            rect.center_bottom() - Vec2::new(0., 17.),
            Align2::CENTER_CENTER,
            text,
            FontId::monospace(13.),
            Color32::WHITE,
        );
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, bar: Rect) -> (Rect, Option<Command>) {
        let large = self
            .pick
            .zone
            .is_some_and(|z| tasks::large_capture(z.w, z.h));
        let p = app_theme::palette(ui.ctx());
        let mut command = None;
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("capture-tools")
                .max_rect(bar)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        child.spacing_mut().item_spacing = Vec2::new(4., 6.);
        child.spacing_mut().interact_size.y = 32.;
        let res = egui::Frame::new()
            .fill(p.popover)
            .stroke(Stroke::new(1., p.border))
            .corner_radius(11)
            .inner_margin(7)
            .shadow(egui::epaint::Shadow {
                offset: [0, 3],
                blur: 14,
                spread: 0,
                color: Color32::from_black_alpha(53),
            })
            .show(&mut child, |ui| {
                if self.annotate {
                    self.board.tool_row(ui);
                    ui.separator();
                    self.board.options(ui);
                    let row_width = ui.available_width();
                    ui.horizontal_wrapped(|ui| {
                        self.dock.grip(ui, bar.min);
                        if button(ui, "undo", "", Some(Icon::Undo), Style::Quiet, 30.)
                            .on_hover_text("撤销 · Ctrl+Z")
                            .clicked()
                        {
                            self.board.undo(false);
                        }
                        if button(ui, "redo", "", Some(Icon::Redo), Style::Quiet, 30.)
                            .on_hover_text("重做 · Ctrl+Y")
                            .clicked()
                        {
                            self.board.undo(true);
                        }
                        if row_width > 276. {
                            ui.add_space(row_width - 271.);
                        }
                        if button(ui, "finish", "完成标注", None, Style::Border, 84.).clicked()
                        {
                            self.annotate = false;
                            self.board.choose(Tool::Select);
                        }
                        if button(
                            ui,
                            "copy",
                            if large { "保存" } else { "复制" },
                            Some(if large { Icon::Export } else { Icon::Copy }),
                            Style::Main,
                            78.,
                        )
                        .clicked()
                        {
                            command = Some(if large { Command::Save } else { Command::Copy });
                        }
                    });
                } else {
                    ui.horizontal_wrapped(|ui| {
                        self.dock.grip(ui, bar.min);
                        let compact = ui.available_width() < 495.;
                        if button(
                            ui,
                            "mark",
                            if compact { "" } else { "标注" },
                            Some(Icon::Crop),
                            Style::Quiet,
                            if compact { 34. } else { 64. },
                        )
                        .on_hover_text("可编辑标注与隐私遮盖")
                        .clicked()
                        {
                            self.annotate = true;
                            self.board.choose(if self.board.empty() {
                                Tool::Box
                            } else {
                                Tool::Select
                            });
                        }
                        for (id, label, icon, action, hint, w) in [
                            (
                                "ocr",
                                "选字",
                                Icon::ReadText,
                                Command::Read,
                                "识别选区文字 · Shift+C",
                                64.,
                            ),
                            (
                                "roll",
                                "长截图",
                                Icon::FitWidth,
                                Command::Long,
                                "滚动拼接 · L",
                                79.,
                            ),
                            (
                                "pin",
                                "贴图",
                                Icon::Pin,
                                Command::Pin,
                                "贴到屏幕 · Ctrl+T",
                                66.,
                            ),
                            ("edit", "", Icon::Open, Command::Edit, "在主窗口编辑", 34.),
                            (
                                "save",
                                "",
                                Icon::Export,
                                Command::Save,
                                "另存副本 · Ctrl+S",
                                34.,
                            ),
                            ("close", "", Icon::Close, Command::Cancel, "退出截图", 32.),
                            (
                                "copy",
                                "复制",
                                Icon::Copy,
                                Command::Copy,
                                "复制并退出 · Enter 或双击",
                                74.,
                            ),
                        ] {
                            if large && action == Command::Save {
                                continue;
                            }
                            let (label, icon, action, hint, w) = if large && action == Command::Copy
                            {
                                (
                                    "存 PNG",
                                    Icon::Export,
                                    Command::Save,
                                    "超过剪贴板上限，保存完整 PNG · Ctrl+S",
                                    90.,
                                )
                            } else {
                                (label, icon, action, hint, w)
                            };
                            let main =
                                action == Command::Copy || (large && action == Command::Save);
                            let (label, w) = if compact && !main {
                                ("", 32.)
                            } else {
                                (label, w)
                            };
                            if button(
                                ui,
                                id,
                                label,
                                Some(icon),
                                if main { Style::Main } else { Style::Quiet },
                                w,
                            )
                            .on_hover_text(hint)
                            .clicked()
                            {
                                command = Some(action);
                            }
                        }
                    });
                }
            });
        (res.response.rect, command)
    }
}

impl ImageApp {
    /// Deterministic UI QA. The source is always a supplied fixture. No desktop
    /// handle, global pointer or clipboard is read by this rendering path.
    pub(in crate::app) fn overlay_smoke(&mut self, ctx: &egui::Context) {
        let Some(name) = self
            .smoke
            .as_ref()
            .filter(|s| s.isolated_input)
            .and_then(|s| s.tool.as_deref())
            .filter(|s| matches!(*s, "overlay" | "overlay-mark" | "overlay-brush" | "lens"))
        else {
            return;
        };
        let Some(image) = self.pixels.clone() else {
            return;
        };
        let (w, h) = image.dimensions();
        let base = Bounds { x: 0, y: 0, w, h };
        let target = Bounds {
            x: (w / 10) as i32,
            y: (h * 11 / 50) as i32,
            w: (w * 4 / 5).max(1),
            h: (h * 54 / 100).max(1),
        };
        let desktop = capture::Desktop {
            all: base,
            screens: vec![base],
            windows: vec![target],
            cursor: [0, 0],
        };
        let still = Still {
            desktop,
            base,
            image,
            mode: Scope::Pick,
        };
        match Overlay::new(ctx, still, &Options::default(), None, 0) {
            Err(error) => self.error = Some(error.to_string()),
            Ok(mut overlay) => {
                overlay.placed = true;
                if name != "lens" {
                    overlay.pick.zone = base.local(target);
                }
                overlay.annotate = matches!(name, "overlay-mark" | "overlay-brush");
                if overlay.annotate {
                    overlay.board.demo_annotations([target.w, target.h]);
                    if name == "overlay-brush" {
                        overlay.board.choose(Tool::Pen);
                    }
                }
                egui::Area::new(egui::Id::new("capture-smoke"))
                    .order(egui::Order::Foreground)
                    .fade_in(false)
                    .fixed_pos(ctx.viewport_rect().min)
                    .default_size(ctx.viewport_rect().size())
                    .movable(false)
                    .show(ctx, |ui| {
                        ui.set_min_size(ctx.viewport_rect().size());
                        if let Err(error) = overlay.frame(ui) {
                            self.error = Some(error.to_string());
                        }
                    });
            }
        }
    }
}
fn shortcut(event: &egui::Event) -> Option<Command> {
    use egui::{Event, Key};
    if matches!(event, Event::Copy) {
        return Some(Command::Copy);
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
        Key::C if modifiers.command_only() => Some(Command::Copy),
        Key::C if modifiers.shift_only() => Some(Command::Read),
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
