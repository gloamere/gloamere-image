//! Local pin controls and the recovery list in the main window.
use super::*;
use crate::app::controls::{Style, button};
use egui::{RichText, Stroke, Ui};

pub(super) enum Command {
    File(actions::Action),
    Read(recognition_ui::Action),
    StopReading,
    Fold,
    Restore,
    Hide,
    Close,
}

pub(super) fn menu(
    ui: &mut Ui,
    dimensions: [u32; 2],
    view: &mut View,
    reading: bool,
    error: Option<&str>,
) -> Option<Command> {
    let colors = app_theme::palette(ui.ctx());
    let width = (ui.ctx().viewport_rect().width() - 42.).clamp(190., 252.);
    ui.set_width(width);
    ui.spacing_mut().interact_size.y = 30.;
    ui.spacing_mut().item_spacing = Vec2::new(5., 5.);
    let mut command = None;
    ui.horizontal(|ui| {
        ui.label(RichText::new("独立贴图").font(app_theme::emphasis(ui.ctx(), 15.)));
        dialog_ui::right(ui, |ui| {
            ui.label(
                RichText::new(format!(
                    "{} × {}    {:.0}%",
                    dimensions[0],
                    dimensions[1],
                    view.zoom * 100.
                ))
                .size(12.5)
                .color(colors.muted),
            )
        });
    });
    if let Some(action) = actions::menu(ui) {
        command = Some(Command::File(action));
    }
    ui.separator();
    let limit = (ui.ctx().viewport_rect().height() - 177.).max(64.);
    egui::ScrollArea::vertical()
        .id_salt("pin-settings")
        .max_height(limit)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("不透明度");
                ui.spacing_mut().slider_width = (ui.available_width() - 62.).max(52.);
                controls::slider(
                    ui,
                    egui::Slider::new(&mut view.opacity, 15..=100).suffix("%"),
                )
                .on_hover_text("Ctrl 或 Shift 加滚轮调节");
            });
            let w = (ui.available_width() - 10.) / 3.;
            ui.horizontal(|ui| {
                for (id, label, active, help) in [
                    ("top", "置顶", &mut view.on_top, "窗口置顶 · T"),
                    (
                        "lock",
                        "锁定",
                        &mut view.locked,
                        "禁用移动、缩放和快捷关闭 · L",
                    ),
                    (
                        "through",
                        "穿透",
                        &mut view.passthrough,
                        "开启后可在主窗口的「截图与贴图」恢复鼠标操作",
                    ),
                ] {
                    if button(
                        ui,
                        id,
                        label,
                        None,
                        if *active {
                            Style::Active
                        } else {
                            Style::Border
                        },
                        w,
                    )
                    .on_hover_text(help)
                    .clicked()
                    {
                        *active = !*active;
                        if id == "through" {
                            ui.close();
                        }
                    }
                }
            });
            let w = (ui.available_width() - 5.) * 0.5;
            ui.add_enabled_ui(!view.locked, |ui| {
                ui.horizontal(|ui| {
                    if button(
                        ui,
                        "fold",
                        if view.expanded.is_some() {
                            "展开贴图"
                        } else {
                            "折叠贴图"
                        },
                        Some(Icon::Fold),
                        Style::Quiet,
                        w,
                    )
                    .on_hover_text("Shift 双击或按 R")
                    .clicked()
                    {
                        command = Some(Command::Fold);
                    }
                    if button(
                        ui,
                        "restore",
                        "初始大小",
                        Some(Icon::Restore),
                        Style::Quiet,
                        w,
                    )
                    .clicked()
                    {
                        command = Some(Command::Restore);
                    }
                });
            });
            ui.separator();
            for (icon, action, label) in [
                (
                    Icon::ReadText,
                    recognition_ui::Action::Text,
                    "提取文字 · Shift+C",
                ),
                (
                    Icon::Region,
                    recognition_ui::Action::Region,
                    "框选识别与复制 · Shift+X",
                ),
                (
                    Icon::Qr,
                    recognition_ui::Action::Codes,
                    "二维码与条码 · Shift+D",
                ),
            ] {
                if ui.add(ActionButton::new(icon, label).menu()).clicked() {
                    command = Some(Command::Read(action));
                }
            }
            if reading
                && ui
                    .add(ActionButton::new(Icon::Close, "退出识别 · Esc").menu())
                    .clicked()
            {
                command = Some(Command::StopReading);
            }
            if let Some(msg) = error {
                ui.label(RichText::new(msg).size(13.).color(colors.error));
            }
        });
    ui.separator();
    ui.horizontal(|ui| {
        let w = (ui.available_width() - 5.) * 0.38;
        if button(ui, "hide", "隐藏", Some(Icon::Minus), Style::Quiet, w)
            .on_hover_text("隐藏这张贴图 · B")
            .clicked()
        {
            command = Some(Command::Hide);
        }
        let available = ui.available_width();
        if button(
            ui,
            "close",
            "关闭这张贴图",
            Some(Icon::Close),
            Style::Quiet,
            available,
        )
        .on_hover_text("双击贴图或按 Esc")
        .clicked()
        {
            command = Some(Command::Close);
        }
    });
    if command.is_some() {
        ui.close();
    }
    command
}

impl Stickers {
    pub(in crate::app) fn show_pin_list(&self, ui: &mut Ui) {
        let colors = app_theme::palette(ui.ctx());
        for item in &self.stickers {
            if item.closed.load(Ordering::Acquire) {
                continue;
            }
            let snap = &item.snapshot;
            let view = lock(&item.controls).view;
            ui.push_id(item.serial, |ui| {
                ui.horizontal(|ui| {
                    let (tile, _) =
                        ui.allocate_exact_size(Vec2::new(52., 38.), egui::Sense::hover());
                    ui.painter().rect_filled(tile, 5., colors.canvas);
                    let size = Vec2::new(snap.dimensions[0] as f32, snap.dimensions[1] as f32);
                    let ratio = tile.shrink(2.).size() / size;
                    tasks::paint(
                        ui,
                        &snap.tiles,
                        Rect::from_center_size(tile.center(), size * ratio.x.min(ratio.y)),
                    );
                    ui.painter().rect_stroke(
                        tile,
                        5.,
                        Stroke::new(1., colors.border),
                        egui::StrokeKind::Inside,
                    );
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - 91.).max(44.));
                        ui.spacing_mut().item_spacing.y = 1.;
                        ui.add(egui::Label::new(&snap.name).truncate())
                            .on_hover_text(&snap.name);
                        let state = if view.hidden {
                            "已隐藏"
                        } else if view.passthrough {
                            "鼠标穿透"
                        } else if view.locked {
                            "已锁定"
                        } else if view.on_top {
                            "置顶"
                        } else {
                            "普通窗口"
                        };
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!(
                                    "{} × {}   ·   {state}",
                                    snap.dimensions[0], snap.dimensions[1]
                                ))
                                .size(12.5)
                                .color(colors.muted),
                            )
                            .truncate(),
                        );
                    });
                    dialog_ui::right(ui, |ui| {
                        if button(
                            ui,
                            "show-pin",
                            if view.hidden { "显示" } else { "隐藏" },
                            None,
                            Style::Border,
                            66.,
                        )
                        .clicked()
                        {
                            self.set_hidden(item, !view.hidden);
                        }
                    });
                });
            });
        }
    }
}
