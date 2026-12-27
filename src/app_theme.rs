//! Shared surfaces and metrics; changing appearance never touches image resources.
use eframe::egui::{self, Color32, Stroke, Vec2};
use light_image_tool::settings::Appearance;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Palette {
    pub window: Color32,
    pub canvas: Color32,
    pub panel: Color32,
    pub toolbar: Color32,
    pub popover: Color32,
    pub input: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub icon: Color32,
    pub disabled: Color32,
    pub border: Color32,
    pub separator: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    pub selected: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub error: Color32,
    pub error_bg: Color32,
    pub warning: Color32,
}

impl Palette {
    pub(crate) fn for_theme(theme: egui::Theme) -> Self {
        let rgb = |hex: u32| Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8);
        match theme {
            egui::Theme::Light => Self {
                window: rgb(0xF5F6F7),
                canvas: rgb(0xECECEC),
                panel: rgb(0xFAFBFC),
                toolbar: Color32::WHITE,
                popover: Color32::WHITE,
                input: Color32::WHITE,
                text: rgb(0x252C32),
                muted: rgb(0x5C6972),
                icon: rgb(0x3D4750),
                disabled: rgb(0x8B949B),
                border: rgb(0xDDE1E4),
                separator: rgb(0xE4E7E9),
                hover: rgb(0xE9EDF0),
                pressed: rgb(0xDEE6EB),
                selected: rgb(0xE2F2ED),
                accent: rgb(0x096A5E),
                on_accent: Color32::WHITE,
                error: rgb(0xA33232),
                error_bg: rgb(0xFFF0F0),
                warning: rgb(0x875510),
            },
            egui::Theme::Dark => Self {
                window: rgb(0x222426),
                canvas: rgb(0x2C2C2C),
                panel: rgb(0x26292C),
                toolbar: rgb(0x32363A),
                popover: rgb(0x282D30),
                input: rgb(0x202426),
                text: rgb(0xEBEEF0),
                muted: rgb(0xA9B2B9),
                icon: rgb(0xD0D7DC),
                disabled: rgb(0x737D85),
                border: rgb(0x495155),
                separator: rgb(0x3B4146),
                hover: rgb(0x3B4146),
                pressed: rgb(0x46515A),
                selected: rgb(0x234842),
                accent: rgb(0x80DDC3),
                on_accent: rgb(0x103632),
                error: rgb(0xFFAAAA),
                error_bg: rgb(0x492E32),
                warning: rgb(0xF3CB81),
            },
        }
    }
}

pub(crate) fn palette(ctx: &egui::Context) -> Palette {
    Palette::for_theme(ctx.theme())
}

pub(crate) fn preference(appearance: Appearance) -> egui::ThemePreference {
    match appearance {
        Appearance::System => egui::ThemePreference::System,
        Appearance::Light => egui::ThemePreference::Light,
        Appearance::Dark => egui::ThemePreference::Dark,
    }
}

/// Use the narrower UI face when Windows ships both faces in a font collection.
/// Older installations can provide a stand-alone face under the same name.
pub(crate) fn system_face(path: &str, bytes: Vec<u8>) -> egui::FontData {
    let ui_face = (path.ends_with("msyh.ttc") || path.ends_with("msyhbd.ttc"))
        && bytes.starts_with(b"ttcf")
        && bytes
            .get(8..12)
            .is_some_and(|b| u32::from_be_bytes(b.try_into().unwrap()) >= 2);
    let mut data = egui::FontData::from_owned(bytes);
    data.index = u32::from(ui_face);
    data
}

const EMPHASIS: &str = "viewer-semibold";

pub(crate) fn configure_type(
    ctx: &egui::Context,
    fonts: &mut egui::FontDefinitions,
    cjk: Option<&str>,
) {
    use egui::FontFamily::{Name, Proportional};
    let mut emphasis = Vec::new();
    if cfg!(windows) {
        for (path, key, bold) in [
            (r"C:\Windows\Fonts\segoeui.ttf", "segoe", false),
            (r"C:\Windows\Fonts\seguisb.ttf", "segoe-semibold", true),
            (r"C:\Windows\Fonts\msyhbd.ttc", "yahei-bold", true),
        ] {
            if key == "yahei-bold" && !cjk.is_some_and(|p| p.ends_with("msyh.ttc")) {
                continue;
            }
            if let Ok(bytes) = std::fs::read(path) {
                fonts
                    .font_data
                    .insert(key.into(), std::sync::Arc::new(system_face(path, bytes)));
                if bold {
                    emphasis.push(key.to_owned());
                } else {
                    fonts
                        .families
                        .entry(Proportional)
                        .or_default()
                        .insert(0, key.to_owned());
                }
            }
        }
    }
    emphasis.extend(
        fonts
            .families
            .get(&Proportional)
            .into_iter()
            .flatten()
            .cloned(),
    );
    fonts.families.insert(Name(EMPHASIS.into()), emphasis);
    ctx.data_mut(|data| data.insert_temp(egui::Id::new(EMPHASIS), true));
}

pub(crate) fn emphasis(ctx: &egui::Context, size: f32) -> egui::FontId {
    if ctx.data(|d| {
        d.get_temp::<bool>(egui::Id::new(EMPHASIS))
            .unwrap_or_default()
    }) {
        egui::FontId::new(size, egui::FontFamily::Name(EMPHASIS.into()))
    } else {
        egui::FontId::proportional(size)
    }
}

pub(crate) fn configure(ctx: &egui::Context) {
    let heading = emphasis(ctx, 17.);
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let p = Palette::for_theme(theme);
        ctx.style_mut_of(theme, |style| {
            style.spacing.item_spacing = Vec2::new(8.0, 6.0);
            style.spacing.button_padding = Vec2::new(8.0, 5.0);
            style.spacing.interact_size.y = 32.0;
            style.spacing.menu_margin = egui::Margin::same(6);
            style.spacing.scroll.floating_allocated_width = 4.0;
            style.spacing.scroll.dormant_handle_opacity = 0.58;
            style.spacing.scroll.dormant_background_opacity = 0.12;
            for (kind, size) in [
                (egui::TextStyle::Small, 13.0),
                (egui::TextStyle::Body, 14.0),
                (egui::TextStyle::Button, 14.0),
                (egui::TextStyle::Monospace, 12.0),
            ] {
                let family = if kind == egui::TextStyle::Monospace {
                    egui::FontFamily::Monospace
                } else {
                    egui::FontFamily::Proportional
                };
                style
                    .text_styles
                    .insert(kind, egui::FontId::new(size, family));
            }
            style
                .text_styles
                .insert(egui::TextStyle::Heading, heading.clone());
            let v = &mut style.visuals;
            v.dark_mode = theme == egui::Theme::Dark;
            v.weak_text_color = Some(p.muted);
            v.panel_fill = p.panel;
            v.window_fill = p.popover;
            v.window_stroke = Stroke::new(1.0, p.border);
            v.window_corner_radius = egui::CornerRadius::same(8);
            v.menu_corner_radius = egui::CornerRadius::same(8);
            v.window_shadow = egui::epaint::Shadow::NONE;
            v.popup_shadow = egui::epaint::Shadow {
                offset: [0, 6],
                blur: 20,
                spread: 0,
                color: Color32::from_black_alpha(if v.dark_mode { 92 } else { 38 }),
            };
            v.extreme_bg_color = p.input;
            v.text_edit_bg_color = Some(p.input);
            v.faint_bg_color = p.hover;
            v.code_bg_color = p.selected;
            v.selection.bg_fill = p.selected;
            v.selection.stroke = Stroke::new(1.0, p.accent);
            v.hyperlink_color = p.accent;
            v.warn_fg_color = p.warning;
            v.error_fg_color = p.error;
            v.text_cursor.stroke.color = p.accent;
            for (widget, fill, weak, stroke, foreground) in [
                (
                    &mut v.widgets.noninteractive,
                    p.popover,
                    p.popover,
                    p.separator,
                    p.text,
                ),
                (
                    &mut v.widgets.inactive,
                    p.input,
                    Color32::TRANSPARENT,
                    p.border,
                    p.icon,
                ),
                (&mut v.widgets.hovered, p.hover, p.hover, p.border, p.text),
                (
                    &mut v.widgets.active,
                    p.pressed,
                    p.pressed,
                    p.accent,
                    p.text,
                ),
                (
                    &mut v.widgets.open,
                    p.selected,
                    p.selected,
                    p.border,
                    p.accent,
                ),
            ] {
                widget.bg_fill = fill;
                widget.weak_bg_fill = weak;
                widget.bg_stroke = Stroke::new(1.0, stroke);
                widget.fg_stroke = Stroke::new(1.5, foreground);
                widget.corner_radius = egui::CornerRadius::same(5);
                widget.expansion = 0.0;
            }
        });
    }
    ctx.options_mut(|options| options.sync_window_theme = true);
    ctx.set_theme(egui::ThemePreference::System);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn themes_share_geometry_and_canvas_is_neutral() {
        let ctx = egui::Context::default();
        configure(&ctx);
        let light = ctx.style_of(egui::Theme::Light);
        let dark = ctx.style_of(egui::Theme::Dark);
        assert_eq!(light.spacing, dark.spacing);
        assert_eq!(light.text_styles, dark.text_styles);
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let color = Palette::for_theme(theme).canvas;
            assert_eq!(color.r(), color.g());
            assert_eq!(color.g(), color.b());
        }
    }

    #[test]
    fn system_theme_updates_and_manual_preference_wins() {
        let ctx = egui::Context::default();
        configure(&ctx);
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    system_theme: Some(theme),
                    ..Default::default()
                },
                |_| {},
            );
            output.textures_delta.clear();
            assert_eq!(ctx.theme(), theme);
            assert_eq!(palette(&ctx).canvas, Palette::for_theme(theme).canvas);
        }
        ctx.set_theme(preference(Appearance::Light));
        let mut output = ctx.run_ui(
            egui::RawInput {
                system_theme: Some(egui::Theme::Dark),
                ..Default::default()
            },
            |_| {},
        );
        output.textures_delta.clear();
        assert_eq!(ctx.theme(), egui::Theme::Light);
    }
}
