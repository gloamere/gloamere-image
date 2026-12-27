//! Shared geometry for image operations and confirmations. Only the body
//! scrolls, so the action and the way back remain reachable at high DPI.
use super::*;
use egui::{Align, Button, Frame, Layout, Margin, RichText, Stroke, Ui};

pub(super) struct Dialog<'a> {
    id: &'static str,
    icon: Icon,
    title: &'a str,
    width: f32,
    busy: bool,
    danger: bool,
}

pub(super) struct Outcome<T> {
    pub inner: T,
    pub dismissed: bool,
    pub cancel_requested: bool,
    #[cfg(test)]
    pub close_rect: Rect,
}

#[derive(Clone, Copy)]
pub(super) struct Metrics {
    pub compact: bool,
    pub short: bool,
    pub body_limit: f32,
}

impl<'a> Dialog<'a> {
    pub fn new(id: &'static str, icon: Icon, title: &'a str, width: f32) -> Self {
        Self {
            id,
            icon,
            title,
            width,
            busy: false,
            danger: false,
        }
    }
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub fn show<T>(
        self,
        ctx: &egui::Context,
        body: impl FnOnce(&mut Ui, Metrics) -> T,
    ) -> Outcome<T> {
        let p = app_theme::palette(ctx);
        let screen = ctx.viewport_rect().size();
        let short = screen.y < 410.;
        let compact = screen.x < 620. || short;
        let (pad, top, edge) = if short {
            (14, 10, 8.)
        } else if compact {
            (16, 15, 12.)
        } else {
            (24, 20, 20.)
        };
        let width = (self.width.min(screen.x - 2. * edge) - 2. * pad as f32 - 2.).max(160.);
        let frame = Frame::new()
            .fill(p.popover)
            .stroke(Stroke::new(1., p.border))
            .inner_margin(Margin::symmetric(pad, top))
            .corner_radius(if compact { 12 } else { 16 })
            .shadow(egui::epaint::Shadow {
                offset: [0, 10],
                blur: 32,
                spread: 0,
                color: Color32::from_black_alpha(if ctx.theme() == egui::Theme::Dark {
                    100
                } else {
                    50
                }),
            });
        let backdrop = Color32::from_rgba_unmultiplied(
            10,
            20,
            26,
            if ctx.theme() == egui::Theme::Dark {
                145
            } else {
                88
            },
        );
        let id = egui::Id::new(self.id);
        let modal = egui::Modal::new(id)
            .area(egui::Modal::default_area(id).default_width(self.width.min(screen.x)))
            .frame(frame)
            .backdrop_color(backdrop)
            .show(ctx, |ui| {
                ui.set_width(width);
                let control = if short {
                    28.
                } else if compact {
                    32.
                } else {
                    36.
                };
                let space = if short {
                    5.
                } else if compact {
                    8.
                } else {
                    10.
                };
                ui.spacing_mut().item_spacing = Vec2::new(if compact { 6. } else { 10. }, space);
                ui.spacing_mut().button_padding = if compact {
                    Vec2::new(7., 3.)
                } else {
                    Vec2::new(12., 6.)
                };
                ui.spacing_mut().interact_size = Vec2::new(32., control);
                ui.spacing_mut().icon_width = 16.;
                ui.spacing_mut().icon_spacing = 6.;
                ui.visuals_mut().widgets.inactive.corner_radius = egui::CornerRadius::same(5);
                ui.visuals_mut().widgets.hovered.corner_radius = egui::CornerRadius::same(5);
                ui.visuals_mut().widgets.active.corner_radius = egui::CornerRadius::same(5);
                let gap = if compact { 2. } else { 8. };
                let start = ui.cursor().top();
                let close = ui
                    .horizontal(|ui| {
                        let (badge, _) =
                            ui.allocate_exact_size(Vec2::splat(control), egui::Sense::hover());
                        ui.painter().rect_filled(
                            badge,
                            9.,
                            if self.danger { p.error_bg } else { p.selected },
                        );
                        viewer_ui::paint_icon(
                            ui.painter(),
                            badge.center(),
                            self.icon,
                            if self.danger { p.error } else { p.accent },
                        );
                        ui.add_space(2.);
                        let title = RichText::new(self.title)
                            .color(p.text)
                            .font(app_theme::emphasis(ctx, if compact { 17. } else { 19. }));
                        ui.add(egui::Label::new(title).truncate());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_enabled(
                                !self.busy,
                                CompactAction::new(Icon::Close, "关闭对话框").help("关闭 · Esc"),
                            )
                        })
                        .inner
                    })
                    .inner;
                ui.add_space(gap);
                let header = ui.cursor().top() - start;
                let footer = control + 1. + 2. * (space + gap);
                let body_limit =
                    (screen.y - 2. * (edge + top as f32) - 4. - header - footer).max(48.);
                #[cfg(windows)]
                probe_ui::record(
                    ctx,
                    format!("{}_close", self.id),
                    "关闭对话框",
                    &close,
                    false,
                    !self.busy,
                );
                let inner = body(
                    ui,
                    Metrics {
                        compact,
                        short,
                        body_limit,
                    },
                );
                (inner, close)
            });
        let cancel_requested = modal.is_top_modal
            && !modal.any_popup_open
            && (modal.backdrop_response.clicked()
                || ctx.input(|i| i.key_pressed(egui::Key::Escape)));
        let (inner, close) = modal.inner;
        #[cfg(test)]
        ctx.data_mut(|data| data.insert_temp(id.with("bounds"), modal.response.rect));
        Outcome {
            inner,
            dismissed: !self.busy && close.clicked(),
            cancel_requested: !self.busy && cancel_requested,
            #[cfg(test)]
            close_rect: close.rect,
        }
    }
}

impl Metrics {
    pub fn body<T>(self, ui: &mut Ui, id: &str, content: impl FnOnce(&mut Ui) -> T) -> T {
        egui::ScrollArea::vertical()
            .id_salt(id)
            .max_height(self.body_limit)
            .auto_shrink([false, true])
            .show(ui, content)
            .inner
    }
    pub fn footer(self, ui: &mut Ui) {
        let gap = if self.compact { 2. } else { 8. };
        ui.add_space(gap);
        let (line, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.), egui::Sense::hover());
        ui.painter()
            .rect_filled(line, 0., app_theme::palette(ui.ctx()).separator);
        ui.add_space(gap);
    }
}

pub(super) fn right<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    // A free-standing footer must release the previous height when the window shrinks.
    ui.allocate_ui_with_layout(
        Vec2::new(ui.available_width(), ui.spacing().interact_size.y),
        Layout::right_to_left(Align::Center),
        content,
    )
    .inner
}

pub(super) fn field_label(ui: &mut Ui, text: &str) {
    let p = app_theme::palette(ui.ctx());
    ui.label(
        RichText::new(text)
            .font(app_theme::emphasis(ui.ctx(), 13.))
            .color(p.text),
    );
}

pub(super) fn note(ui: &mut Ui, text: impl Into<String>) -> egui::Response {
    ui.label(
        RichText::new(text)
            .size(13.)
            .color(app_theme::palette(ui.ctx()).muted),
    )
}

/// Preserve the volume and the destination folder when only the middle is hidden.
/// The caller keeps the original path for the tooltip and all file operations.
pub(super) fn short_path(ui: &Ui, path: &str, width: f32) -> String {
    let font = egui::TextStyle::Body.resolve(ui.style());
    compact_path(path, |text| {
        text.len() <= 512
            && ui
                .painter()
                .layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE)
                .size()
                .x
                <= width
    })
}

fn compact_path(path: &str, fits: impl Fn(&str) -> bool) -> String {
    let separators = ['\\', '/'];
    if fits(path) {
        return path.to_owned();
    }
    let Some(first) = path.find(separators) else {
        return path.to_owned();
    };
    let end = path.trim_end_matches(separators);
    let root = if path.starts_with(r"\\") {
        2
    } else {
        first + 1
    };
    let mut shortened = None;
    for (at, _) in end.rmatch_indices(separators).take(12) {
        if at <= root {
            break;
        }
        let candidate = format!("{}…{}", &path[..root], &end[at..]);
        if !fits(&candidate) {
            break;
        }
        shortened = Some(candidate);
    }
    shortened.unwrap_or_else(|| end.rsplit(separators).next().unwrap_or(path).to_owned())
}

pub(super) fn text_field<'a>(ui: &Ui, text: &'a mut String, width: f32) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(text)
        .desired_width(width)
        .vertical_align(Align::Center)
        .margin(Margin::symmetric(10, 3))
        .min_size(Vec2::new(16., ui.spacing().interact_size.y))
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Tone {
    Primary,
    Secondary,
    Danger,
}

pub(super) fn action(ui: &mut Ui, tone: Tone, label: &str, enabled: bool) -> egui::Response {
    let p = app_theme::palette(ui.ctx());
    let compact = ui.spacing().interact_size.y < 35.;
    let primary = tone != Tone::Secondary;
    let width = if compact { 58. } else { 82. };
    let mut label = RichText::new(label);
    if primary {
        label = label
            .font(app_theme::emphasis(ui.ctx(), 14.))
            .color(p.on_accent);
    }
    let mut button = Button::new(label)
        .corner_radius(7)
        .min_size(Vec2::new(width, ui.spacing().interact_size.y));
    if primary {
        let base = if tone == Tone::Danger {
            p.error
        } else {
            p.accent
        };
        let state = ui.ctx().read_response(ui.next_auto_id());
        let color = if enabled
            && state
                .as_ref()
                .is_some_and(|r| r.is_pointer_button_down_on())
        {
            base.gamma_multiply(0.76)
        } else if enabled && state.as_ref().is_some_and(|r| r.hovered()) {
            base.gamma_multiply(0.89)
        } else {
            base
        };
        button = button.fill(color).stroke(Stroke::NONE);
    }
    let response = ui.add_enabled(enabled, button);
    if primary && response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.expand(2.),
            9.,
            Stroke::new(1.5, p.accent),
            egui::StrokeKind::Outside,
        );
    }
    response
}

pub(super) fn choices(
    ui: &mut Ui,
    width: f32,
    labels: [&str; 2],
    second: &mut bool,
) -> [egui::Response; 2] {
    choices_enabled(ui, width, labels, second, true)
}

pub(super) fn choices_enabled(
    ui: &mut Ui,
    width: f32,
    labels: [&str; 2],
    second: &mut bool,
    second_enabled: bool,
) -> [egui::Response; 2] {
    let responses = segments(
        ui,
        width,
        labels,
        usize::from(*second),
        [true, second_enabled],
    );
    if responses[0].clicked() {
        *second = false;
    }
    if responses[1].clicked() {
        *second = true;
    }
    responses
}

pub(super) fn segments<const N: usize>(
    ui: &mut Ui,
    width: f32,
    labels: [&str; N],
    selected: usize,
    enabled: [bool; N],
) -> [egui::Response; N] {
    let p = app_theme::palette(ui.ctx());
    let h = ui.spacing().interact_size.y;
    let cell = ((width - 6. - 2. * (N - 1) as f32) / N as f32)
        .floor()
        .max(38.);
    Frame::new()
        .fill(p.hover)
        .corner_radius(8)
        .inner_margin(3)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.;
            ui.spacing_mut().button_padding = Vec2::new(3., 1.);
            ui.spacing_mut().interact_size.y = h - 6.;
            ui.horizontal(|ui| {
                std::array::from_fn(|index| {
                    let active = index == selected;
                    let mut label = RichText::new(labels[index]).size(13.);
                    if active {
                        label = label
                            .font(app_theme::emphasis(ui.ctx(), 13.))
                            .color(p.accent);
                    }
                    let mut button = Button::selectable(active, label)
                        .min_size(Vec2::new(cell, h - 6.))
                        .corner_radius(6);
                    if active {
                        button = button.fill(p.popover).stroke(Stroke::new(1., p.border));
                    }
                    let response = ui.add_enabled(enabled[index], button);
                    if response.has_focus() {
                        ui.painter().rect_stroke(
                            response.rect,
                            6.,
                            Stroke::new(1.5, p.accent),
                            egui::StrokeKind::Inside,
                        );
                    }
                    response
                })
            })
            .inner
        })
        .inner
}

#[cfg(test)]
mod tests {
    use super::compact_path;

    #[test]
    fn destination_keeps_the_most_specific_folders_that_fit() {
        let path = r"F:\项目素材\影集\春天\成片";
        let display = |limit| compact_path(path, |s| s.chars().count() <= limit);
        assert_eq!(display(path.chars().count()), path);
        assert_eq!(display(10), r"F:\…\春天\成片");
        assert_eq!(display(7), r"F:\…\成片");
        assert_eq!(display(3), "成片");
        assert_eq!(
            compact_path(r"\\NAS\素材\样片\", |s| s.chars().count() <= 6),
            r"\\…\样片"
        );
        assert_eq!(compact_path("/a/b/c", |s| s.len() <= 5), "c");
        assert_eq!(compact_path("未选择", |_| false), "未选择");
    }
}
