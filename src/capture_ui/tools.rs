//! Selection-local tools. Reserve space for output even while a pen is active.
use super::*;

const PAD: f32 = 7.;
const ROW: f32 = 32.;
const GAP: f32 = 2.;
const MAIN: [(Tool, &str, &str); 8] = [
    (Tool::Select, "选择", "选择或移动标注  V"),
    (Tool::Box, "方框", "方框  D  ·  Shift 画正方形"),
    (Tool::Oval, "椭圆", "椭圆  O  ·  Shift 画正圆"),
    (Tool::Arrow, "箭头", "箭头  A  ·  Shift 对齐方向"),
    (Tool::Pen, "画笔", "画笔、荧光笔和橡皮擦  B"),
    (Tool::Text, "文字", "添加文字  T"),
    (Tool::Number, "序号", "自动序号  N"),
    (Tool::Block, "马赛克", "马赛克  X"),
];
const EXTRA: [(Tool, &str, &str); 5] = [
    (Tool::Both, "双向", "双向箭头"),
    (Tool::Dash, "虚线", "虚线"),
    (Tool::Tint, "高亮", "高亮区域"),
    (Tool::Blur, "模糊", "模糊区域"),
    (Tool::Cover, "遮盖", "实色遮盖"),
];

#[derive(Clone, Copy)]
enum Symbol {
    Mark(Tool),
    Action(Icon),
}

struct Item {
    name: &'static str,
    help: &'static str,
    icon: Symbol,
    caption: &'static str,
    active: bool,
    primary: bool,
    enabled: bool,
}

impl Item {
    fn action(name: &'static str, icon: Icon, help: &'static str) -> Self {
        Self {
            name,
            help,
            icon: Symbol::Action(icon),
            caption: "",
            active: false,
            primary: false,
            enabled: true,
        }
    }
    fn draw(&self, ui: &egui::Ui, r: Rect) -> bool {
        let palette = app_theme::palette(ui.ctx());
        let id = egui::Id::new(("snip", ui.ctx().viewport_id(), self.name));
        let res = ui.interact(
            r,
            id,
            if self.enabled {
                egui::Sense::click()
            } else {
                egui::Sense::hover()
            },
        );
        res.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, self.enabled, self.name)
        });
        let over = res.hovered() || res.has_focus();
        let (fg, bg) = if !self.enabled {
            (palette.disabled, Color32::TRANSPARENT)
        } else if self.primary {
            (
                palette.on_accent,
                palette.accent.gamma_multiply(if over { 0.89 } else { 1. }),
            )
        } else if res.is_pointer_button_down_on() {
            (palette.accent, palette.pressed)
        } else if self.active {
            (palette.accent, palette.selected)
        } else if over {
            (palette.accent, palette.hover)
        } else {
            (palette.text, Color32::TRANSPARENT)
        };
        let painter = ui.painter_at(r);
        painter.rect(
            r,
            7.,
            bg,
            if res.has_focus() {
                Stroke::new(1., palette.accent)
            } else {
                Stroke::NONE
            },
            StrokeKind::Inside,
        );
        let mut center = r.center();
        if !self.caption.is_empty() {
            let font = if self.primary {
                app_theme::emphasis(ui.ctx(), 14.)
            } else {
                FontId::proportional(13.5)
            };
            let text = painter.layout_no_wrap(self.caption.into(), font, fg);
            center.x -= (text.size().x + 6.) / 2.;
            painter.galley(center + Vec2::new(15., -text.size().y / 2.), text, fg);
        }
        match self.icon {
            Symbol::Mark(tool) => markup::tool_icon(&painter, center, tool, fg),
            Symbol::Action(icon) => viewer_ui::paint_icon(&painter, center, icon, fg),
        }
        let clicked = self.enabled && res.clicked();
        if self.enabled {
            res.on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(self.help);
        } else {
            res.on_hover_text(self.help);
        }
        clicked
    }
}

fn divider(ui: &egui::Ui, x: f32, y: f32) {
    ui.painter().vline(
        x,
        y + 7.0..=y + ROW - 7.,
        Stroke::new(1., app_theme::palette(ui.ctx()).separator),
    );
}

fn plate(ui: &egui::Ui, r: Rect, salt: &str) {
    let p = app_theme::palette(ui.ctx());
    ui.interact(r, ui.id().with(salt), egui::Sense::click_and_drag());
    let shadow = egui::epaint::Shadow {
        offset: [0, 3],
        blur: 14,
        spread: 0,
        color: Color32::from_black_alpha(54),
    };
    ui.painter().add(shadow.as_shape(r, 11));
    ui.painter().rect(
        r,
        11.,
        p.popover,
        Stroke::new(1., p.border),
        StrokeKind::Inside,
    );
}

struct Plan {
    rect: Rect,
    split: bool,
    wide: bool,
    side: f32,
    extra: bool,
}

impl Overlay {
    fn plan(&self, safe: Rect, anchor: Rect) -> Plan {
        let wide = safe.width() >= 912.;
        let split = safe.width() < 760.;
        let width: f32 = if wide {
            890.
        } else if split {
            492.
        } else {
            748.
        };
        let width = width.min((safe.width() - 12.).max(1.));
        let side = if split {
            ((width - 46.) / 11. - GAP).floor().clamp(16., 36.)
        } else if wide {
            32.
        } else {
            30.
        };
        let extra =
            self.more || self.annotate && EXTRA.iter().any(|(tool, _, _)| *tool == self.board.tool);
        let options = if !self.annotate {
            0.
        } else {
            match self.board.tool {
                Tool::Text => 108.,
                Tool::Pen if width < 476. => 114.,
                Tool::Pen => 78.,
                Tool::Select => 50.,
                _ if width < 340. => 76.,
                _ => 46.,
            }
        };
        let height = 2. * PAD
            + ROW
            + if split { ROW + 6. } else { 0. }
            + if extra { ROW + 6. } else { 0. }
            + options;
        let mut rect = popup_rect(
            safe,
            anchor,
            width,
            height.min((safe.height() - 12.).max(1.)),
        );
        if let Some(pos) = self.dock.position {
            let min = pos
                .min(safe.max - rect.size() - Vec2::splat(6.))
                .max(safe.min + Vec2::splat(6.));
            rect = Rect::from_min_size(min, rect.size());
        }
        Plan {
            rect,
            split,
            wide,
            side,
            extra,
        }
    }

    fn mark_row(&mut self, ui: &egui::Ui, mut at: Pos2, side: f32, extra: bool) -> f32 {
        let items = if extra { &EXTRA[..] } else { &MAIN[..] };
        for &(tool, name, help) in items {
            let active = self.annotate && tool == self.board.tool;
            let item = Item {
                name,
                help,
                active,
                icon: Symbol::Mark(tool),
                caption: "",
                enabled: true,
                primary: false,
            };
            if item.draw(ui, Rect::from_min_size(at, Vec2::new(side, ROW))) {
                self.toggle_tool(tool);
                self.more = false;
                ui.ctx().request_repaint();
            }
            at.x += side + GAP;
        }
        at.x
    }

    fn tool_strip(&mut self, ui: &mut egui::Ui, plan: &Plan, at: Pos2) {
        let mut grip = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("grip")
                .max_rect(Rect::from_min_size(at, Vec2::new(18., ROW))),
        );
        self.dock.grip(&mut grip, plan.rect.min);
        let side = plan.side;
        let mut x = self.mark_row(ui, at + Vec2::new(20., 0.), side, false);
        let mut more = Item::action(
            "更多标注",
            Icon::More,
            "双向箭头、虚线、高亮、模糊、实色遮盖",
        );
        more.active = plan.extra;
        if more.draw(
            ui,
            Rect::from_min_size(Pos2::new(x, at.y), Vec2::new(side, ROW)),
        ) {
            if plan.extra && !self.more {
                self.annotate = false;
                self.board.choose(Tool::Select);
            }
            self.more = !plan.extra;
            ui.ctx().request_repaint();
        }
        x += side + GAP;
        divider(ui, x + 4., at.y);
        x += 10.;
        for (redo, icon, name, help) in [
            (false, Icon::Undo, "撤销", "撤销  Ctrl+Z"),
            (true, Icon::Redo, "重做", "重做  Ctrl+Y"),
        ] {
            let mut item = Item::action(name, icon, help);
            item.enabled = self.board.can_undo(redo);
            if item.draw(
                ui,
                Rect::from_min_size(Pos2::new(x, at.y), Vec2::new(side, ROW)),
            ) {
                self.board.undo(redo);
                ui.ctx().request_repaint();
            }
            x += side + GAP;
        }
        if !plan.split {
            divider(ui, x + 4., at.y);
        }
    }

    fn output_strip(&self, ui: &egui::Ui, plan: &Plan, row: Rect) -> Option<Command> {
        let large = self
            .pick
            .zone
            .is_some_and(|z| tasks::large_capture(z.w, z.h));
        let mut result = None;
        let wide = plan.wide || plan.split && row.width() >= 450.;
        let tiny = row.width() < 350.;
        let step = if wide {
            32.
        } else if tiny {
            (row.width() / 8. - 4.).min(30.)
        } else {
            30.
        };
        let mut right = row.right();
        for (action, name, icon, hint) in [
            (
                Command::Copy,
                "复制",
                Icon::Copy,
                "复制图片并退出  Enter / 双击",
            ),
            (Command::Cancel, "取消", Icon::Close, "退出截图"),
            (Command::Save, "另存", Icon::Export, "另存为  Ctrl+S"),
            (Command::Edit, "编辑", Icon::Open, "在主窗口编辑"),
            (Command::Pin, "贴图", Icon::Pin, "贴到原处  Ctrl+T"),
            (Command::Long, "长截图", Icon::FitWidth, "滚动长截图  L"),
            (Command::Codes, "二维码", Icon::Qr, "识别二维码或条码  Q"),
            (
                Command::CopyText,
                "复制文字",
                Icon::ReadText,
                "直接复制选区内所有文字  Ctrl+Shift+C",
            ),
        ] {
            if large && action == Command::Save {
                continue;
            }
            let main = action == Command::Copy;
            let (cmd, mut item) = if large && main {
                (
                    Command::Save,
                    Item::action("保存 PNG", Icon::Export, "图片超过剪贴板上限，保存 PNG"),
                )
            } else {
                (action, Item::action(name, icon, hint))
            };
            item.primary = main;
            let width = match action {
                _ if tiny => step,
                Command::Copy => {
                    item.caption = if large { "保存" } else { "复制" };
                    if wide { 76. } else { 68. }
                }
                Command::CopyText => {
                    item.caption = if wide { "复制文字" } else { "取字" };
                    if wide { 92. } else { 64. }
                }
                Command::Long if wide => {
                    item.caption = name;
                    76.
                }
                Command::Pin if wide => {
                    item.caption = name;
                    62.
                }
                _ => step,
            };
            right -= width;
            if item.draw(
                ui,
                Rect::from_min_size(Pos2::new(right, row.top()), Vec2::new(width, ROW)),
            ) {
                result = Some(cmd);
            }
            right -= GAP;
            if matches!(action, Command::Cancel | Command::Long) {
                divider(ui, right - 3., row.top());
                right -= 8.;
            }
        }
        result
    }

    pub(super) fn toolbar(
        &mut self,
        ui: &mut egui::Ui,
        safe: Rect,
        anchor: Rect,
    ) -> (Rect, Option<Command>) {
        let plan = self.plan(safe, anchor);
        let bar = plan.rect;
        plate(ui, bar, "capture-tools");
        let mut content = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("snip-tools")
                .max_rect(bar.shrink(PAD)),
        );
        let ui = &mut content;
        let mut at = bar.min + Vec2::splat(PAD);
        self.tool_strip(ui, &plan, at);
        if plan.split {
            at.y += ROW + 6.;
        }
        let row = Rect::from_min_size(at, Vec2::new(bar.width() - 2. * PAD, ROW));
        let mut command = self.output_strip(ui, &plan, row);
        if plan.extra {
            at.y += ROW + 6.;
            let end = self.mark_row(ui, at, plan.side, true);
            let mut item = Item::action(
                "选字面板",
                Icon::ReadText,
                "识别选区，展开后可查找和校对  Shift+C",
            );
            item.caption = "选字";
            if end + 72. <= row.right()
                && item.draw(
                    ui,
                    Rect::from_min_size(Pos2::new(end + 6., at.y), Vec2::new(64., ROW)),
                )
            {
                command = Some(Command::Read);
            }
        }
        if self.annotate {
            let y = at.y + ROW + 6.;
            let p = app_theme::palette(ui.ctx());
            ui.painter()
                .hline(bar.shrink(PAD).x_range(), y, Stroke::new(1., p.separator));
            let available =
                Rect::from_min_max(Pos2::new(at.x + 4., y + 6.), bar.max - Vec2::splat(PAD));
            if available.is_positive() {
                let mut opts = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("snip-options")
                        .max_rect(available),
                );
                opts.set_clip_rect(available.expand(2.).intersect(bar));
                opts.spacing_mut().item_spacing = Vec2::new(4., 5.);
                opts.spacing_mut().interact_size.y = 28.;
                egui::ScrollArea::vertical()
                    .id_salt("snip-properties")
                    .max_height(available.height())
                    .auto_shrink([false, true])
                    .show(&mut opts, |ui| self.board.options(ui));
            }
        }
        (bar, command)
    }
}

impl Overlay {
    pub(super) fn info_bar(
        &mut self,
        ui: &egui::Ui,
        safe: Rect,
        anchor: Rect,
        z: Zone,
    ) -> Option<Command> {
        let label = format!("{} × {} px", z.w, z.h);
        let p = app_theme::palette(ui.ctx());
        let text = ui
            .painter()
            .layout_no_wrap(label, FontId::proportional(13.), p.text);
        let ready = self.reader.is_direct() && self.reader.has_text();
        let reading = self.reader.is_direct() && self.reader.busy();
        let extra = if (ready || reading) && safe.width() > 320. {
            60.
        } else {
            0.
        };
        let n = if self.recent.is_empty() { 1. } else { 2. };
        let size = Vec2::new(text.size().x + 24. + extra + 30. * n, 32.);
        let interior = safe.shrink(6.);
        let left = anchor
            .left()
            .min(interior.right() - size.x)
            .max(interior.left());
        let tools = self.bar.unwrap_or(anchor);
        let side_y = anchor
            .top()
            .min(interior.bottom() - size.y)
            .max(interior.top());
        let candidates = [
            Pos2::new(left, anchor.top() - size.y - 9.),
            Pos2::new(left, anchor.bottom() + 9.),
            Pos2::new(anchor.right() + 9., side_y),
            Pos2::new(anchor.left() - size.x - 9., side_y),
            Pos2::new(left, tools.top() - size.y - 7.),
            Pos2::new(left, tools.bottom() + 7.),
            Pos2::new(left, anchor.top() + 9.),
            Pos2::new(left, interior.top()),
            Pos2::new(left, interior.bottom() - size.y),
        ];
        // A single line near the top edge can be shorter than this strip.
        // Only draw inside the crop if no exterior position is available.
        let mut fits = candidates
            .into_iter()
            .map(|pos| Rect::from_min_size(pos, size))
            .filter(|r| interior.contains_rect(*r) && !tools.intersects(*r));
        let Some(rect) = fits
            .clone()
            .find(|r| !anchor.expand(6.).intersects(*r))
            .or_else(|| fits.next())
        else {
            self.info = None;
            return None;
        };
        self.info = Some(rect);
        plate(ui, rect, "capture-info");
        let edge = rect.left() + 11. + text.size().x;
        ui.painter().galley(
            rect.left_center() + Vec2::new(11., -text.size().y / 2.),
            text,
            p.text,
        );
        if extra > 0. {
            let r = Rect::from_center_size(
                rect.right_center() - Vec2::new(34., 0.),
                Vec2::new(52., 21.),
            );
            ui.painter().rect_filled(r, 6., p.selected);
            ui.painter().text(
                r.center(),
                Align2::CENTER_CENTER,
                if reading { "识别中" } else { "可选字" },
                FontId::proportional(12.),
                p.accent,
            );
            ui.interact(r, ui.id().with("select-text-tip"), egui::Sense::hover())
                .on_hover_text("拖动选字，双击选一行  ·  Alt 拖动整个选区");
        }
        divider(ui, edge + 7., rect.top());
        for (index, (name, icon, hint, cmd)) in [
            (
                "刷新画面",
                Icon::Refresh,
                "刷新画面，保留选区和标注  F5",
                Command::Refresh,
            ),
            (
                "上次选区",
                Icon::Restore,
                "上次选区  R  ·  反向切换  Shift+R",
                Command::Recall,
            ),
        ]
        .into_iter()
        .enumerate()
        .take(n as usize)
        {
            let r = Rect::from_center_size(
                rect.right_center() - Vec2::new(18. + extra + index as f32 * 30., 0.),
                Vec2::splat(27.),
            );
            if Item::action(name, icon, hint).draw(ui, r) {
                return Some(cmd);
            }
        }
        None
    }
}
