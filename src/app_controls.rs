//! Compact commands on floating surfaces and in the workspace.
use super::*;
use egui::{FontId, Stroke, StrokeKind, Ui};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Style {
    Main,
    Border,
    Quiet,
    Active,
}

pub(super) fn button(
    ui: &mut Ui,
    id: &str,
    label: &str,
    icon: Option<Icon>,
    style: Style,
    width: f32,
) -> egui::Response {
    let colors = app_theme::palette(ui.ctx());
    let h = ui.spacing().interact_size.y;
    let (rect, mut res) = ui.allocate_exact_size(Vec2::new(width, h), egui::Sense::click());
    let name = if label.is_empty() {
        icon.map_or("", Icon::label)
    } else {
        label
    };
    res.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), name));
    if ui.is_enabled() {
        res = res.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    let main = style == Style::Main;
    let active = style == Style::Active;
    let has_focus = res.has_focus();
    let over = res.hovered() || has_focus;
    let mut bg = if main {
        colors.accent
    } else if active {
        colors.selected
    } else if style == Style::Border {
        colors.input
    } else {
        Color32::TRANSPARENT
    };
    let mut fg = if main {
        colors.on_accent
    } else if active {
        colors.accent
    } else {
        colors.text
    };
    if !ui.is_enabled() {
        bg = colors.hover;
        fg = colors.disabled;
    } else if main {
        if res.is_pointer_button_down_on() {
            bg = bg.gamma_multiply(0.75);
        } else if over {
            bg = bg.gamma_multiply(0.9);
        }
    } else if res.is_pointer_button_down_on() {
        bg = colors.pressed;
    } else if over {
        bg = colors.hover;
        fg = colors.accent;
    }
    let stroke = if has_focus {
        Stroke::new(1.5, colors.accent)
    } else if style == Style::Border {
        Stroke::new(1., colors.border)
    } else {
        Stroke::NONE
    };
    let painter = ui.painter_at(rect);
    painter.rect(rect, 7., bg, stroke, StrokeKind::Inside);
    let rail = id.starts_with("tool_page_");
    if rail && active {
        let marker =
            Rect::from_center_size(rect.left_center() + Vec2::new(2., 0.), Vec2::new(3., 16.));
        painter.rect_filled(marker, 2., colors.accent);
    }
    let font = if main || rail && active {
        app_theme::emphasis(ui.ctx(), 14.)
    } else {
        FontId::proportional(13.5)
    };
    let galley = painter.layout_no_wrap(label.to_owned(), font, fg);
    let mut center = rect.center();
    if rail {
        center.x = rect.left() + 14. + galley.size().x * 0.5 + 12.;
    }
    if let Some(icon) = icon {
        let gap = if label.is_empty() { 0. } else { 7. };
        viewer_ui::paint_icon(
            &painter,
            center - Vec2::new((galley.size().x + gap) * 0.5, 0.),
            icon,
            fg,
        );
        center.x += (17. + gap) * 0.5;
    }
    if !label.is_empty() {
        painter.galley(center - galley.size() * 0.5, galley, fg);
    }
    #[cfg(windows)]
    probe_ui::record(
        ui.ctx(),
        format!("reader_{id}"),
        name,
        &res,
        false,
        ui.is_enabled(),
    );
    #[cfg(not(windows))]
    let _ = id;
    res
}

pub(super) fn slider(ui: &mut Ui, slider: egui::Slider<'_>) -> egui::Response {
    let colors = app_theme::palette(ui.ctx());
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 23.;
        ui.spacing_mut().slider_rail_height = 4.;
        let v = ui.visuals_mut();
        v.widgets.inactive.bg_fill = colors.border;
        v.widgets.inactive.fg_stroke = Stroke::new(1.7, colors.accent);
        v.widgets.hovered.bg_fill = colors.selected;
        v.widgets.active.bg_fill = colors.accent;
        v.selection.bg_fill = colors.accent;
        ui.add(
            slider
                .trailing_fill(true)
                .handle_shape(egui::style::HandleShape::Circle),
        )
    })
    .inner
}
