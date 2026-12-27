//! Explicit, per-extension thumbnail settings. Opening the page never writes registry values.
use super::*;
use gloamere_shell::{
    assoc, registry,
    selection::{self, Choice},
};

#[derive(Default)]
pub(super) struct Settings {
    choices: Option<Vec<Choice>>,
}

#[derive(Clone, Copy, Default)]
struct Components {
    bundle: bool,
    modern: bool,
    pdf: bool,
}

impl Components {
    fn from_dll(path: Option<&std::path::Path>) -> Self {
        let Some(base) = path.and_then(|path| path.parent()) else {
            return Self::default();
        };
        Self {
            bundle: true,
            modern: light_image_tool::modern_formats::component_files_present(base),
            pdf: base.join("runtime/gloamere-pdf-worker.exe").is_file()
                || base.join("gloamere-pdf-worker.exe").is_file(),
        }
    }

    fn disabled(self, choice: &Choice) -> Option<&'static str> {
        if choice.registered {
            return None;
        }
        if !assoc::needs_thumbnail_handler(choice.extension) {
            return Some("仅支持移除旧注册");
        }
        if choice.foreign {
            return Some("已由其他程序提供");
        }
        if !self.bundle {
            return Some("缺少缩略图组件");
        }
        match choice.extension {
            ".heic" | ".heif" | ".avif" if !self.modern => Some("缺少格式解码组件"),
            ".pdf" if !self.pdf => Some("缺少 PDF 组件"),
            _ => None,
        }
    }
}

fn draw_choices(ui: &mut egui::Ui, choices: &mut [Choice], components: Components) {
    let colors = app_theme::palette(ui.ctx());
    let category = |ext: &str| match ext {
        ".cr2" | ".nef" | ".arw" | ".dng" => 0,
        ".heif" | ".heic" | ".apng" | ".avif" => 1,
        ".pdf" => 2,
        _ => 3,
    };
    let mut notices = Vec::<(&str, Vec<&str>)>::new();
    for (group, label) in ["相机 RAW", "图像格式", "文档首页", "旧版处理器"]
        .into_iter()
        .enumerate()
    {
        if !choices.iter().any(|c| category(c.extension) == group) {
            continue;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            ui.allocate_ui_with_layout(
                Vec2::new(86., 32.),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_min_width(86.);
                    dialog_ui::field_label(ui, label);
                },
            );
            for choice in choices
                .iter_mut()
                .filter(|c| category(c.extension) == group)
            {
                let disabled = components.disabled(choice);
                let extension = choice.extension;
                let name = extension.trim_start_matches('.').to_ascii_uppercase();
                let response = ui
                    .allocate_ui_with_layout(
                        Vec2::new(78., 32.),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.set_min_width(78.);
                            ui.add_enabled(
                                disabled.is_none(),
                                egui::Checkbox::new(&mut choice.selected, name),
                            )
                        },
                    )
                    .inner;
                if response.changed() {
                    choice.result = None;
                }
                #[cfg(test)]
                ui.ctx().data_mut(|data| {
                    data.insert_temp(
                        egui::Id::new(format!("thumbnail-choice-{extension}")),
                        response.rect,
                    )
                });
                super::probe_ui::record(
                    ui.ctx(),
                    format!("thumbnail-{extension}"),
                    extension,
                    &response,
                    false,
                    true,
                );
                if let Some(reason) = disabled {
                    response.on_disabled_hover_text(reason);
                    if let Some((_, names)) = notices.iter_mut().find(|(msg, _)| *msg == reason) {
                        names.push(extension);
                    } else {
                        notices.push((reason, vec![extension]));
                    }
                } else {
                    response.on_hover_text(if choice.registered {
                        "已启用，取消后点击应用即可移除"
                    } else {
                        "选中后点击应用启用缩略图"
                    });
                }
            }
        });
    }
    for (reason, names) in notices {
        dialog_ui::note(ui, format!("{}  ·  {}", names.join("、"), reason));
    }
    for choice in choices {
        if let Some(Err(error)) = &choice.result {
            ui.colored_label(colors.warning, format!("{}  ·  {error}", choice.extension));
        }
    }
}

impl ImageApp {
    pub(super) fn shell_settings_ui(&mut self, ui: &mut egui::Ui) {
        let bundle = std::env::current_exe()
            .ok()
            .and_then(|path| find_bundle(&path));
        let components = Components::from_dll(bundle.as_deref());
        let choices = self.shell_settings.choices.get_or_insert_with(|| {
            assoc::THUMBNAIL_EXTENSIONS
                .iter()
                .chain(assoc::LEGACY_THUMBNAIL_EXTENSIONS.iter())
                .map(|extension| {
                    let owner = registry::thumbnail_owner(extension);
                    let (owner, result) = match owner {
                        Ok(owner) => (owner, None),
                        Err(error) => (assoc::Owner::Unset, Some(Err(error.to_string()))),
                    };
                    Choice {
                        extension,
                        selected: owner.is_us(),
                        registered: owner.is_us(),
                        foreign: matches!(owner, assoc::Owner::Other(_)),
                        result,
                    }
                })
                .filter(|choice| {
                    choice.registered || assoc::needs_thumbnail_handler(choice.extension)
                })
                .collect()
        });
        dialog_ui::note(
            ui,
            "为当前用户选择需要预览的格式，保留其他程序已提供的缩略图。",
        );
        ui.add_space(3.);
        draw_choices(ui, choices, components);
        ui.separator();
        let pending = choices.iter().any(|choice| {
            choice.selected != choice.registered && components.disabled(choice).is_none()
        });
        if pending {
            ui.colored_label(
                app_theme::palette(ui.ctx()).warning,
                "更改尚未应用，关闭设置会放弃本次选择。",
            );
        } else {
            let active = choices.iter().filter(|choice| choice.registered).count();
            dialog_ui::note(
                ui,
                format!("已启用 {active} 种格式。RAW 使用内嵌预览，PDF 显示首页。"),
            );
        }
        let (apply, refresh) = ui
            .horizontal_wrapped(|ui| {
                let apply =
                    dialog_ui::action(ui, dialog_ui::Tone::Primary, "应用缩略图设置", pending);
                let refresh = ui.button("重新读取");
                (apply.clicked(), refresh.clicked())
            })
            .inner;
        dialog_ui::note(
            ui,
            "取消选择只会移除本应用的缩略图注册，不改变默认打开方式。",
        );
        if apply {
            let mut changed = false;
            selection::apply(choices, |extension, selected| {
                let result = if selected {
                    if !assoc::needs_thumbnail_handler(extension)
                        || (extension == ".pdf" && !components.pdf)
                        || (matches!(extension, ".heic" | ".heif" | ".avif") && !components.modern)
                    {
                        return Err("当前没有可用的解码组件".into());
                    }
                    let dll = bundle.as_ref().ok_or("找不到同目录的 gloamere_shell.dll 与 gloamere-image.exe，请使用完整安装目录后重试")?;
                    registry::register_thumbnail(extension, &dll.to_string_lossy())
                } else {
                    registry::unregister_thumbnail(extension)
                };
                result.map_err(|error| error.to_string())?;
                changed = true;
                Ok(())
            });
            if changed {
                registry::notify_shell();
            }
        }
        if refresh {
            self.shell_settings.choices = None;
        }
    }
}

fn find_bundle(runtime: &std::path::Path) -> Option<PathBuf> {
    let directory = runtime.parent()?;
    let mut candidates = vec![directory.to_path_buf()];
    if directory.file_name().is_some_and(|name| name == "runtime") {
        candidates.push(directory.parent()?.to_path_buf());
    }
    candidates.into_iter().find_map(|directory| {
        let dll = directory.join("gloamere_shell.dll");
        (dll.is_file() && directory.join("gloamere-image.exe").is_file()).then_some(dll)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_checkboxes_are_independent() {
        let ctx = egui::Context::default();
        let mut choices = [
            Choice {
                extension: ".dng",
                selected: false,
                registered: false,
                foreign: false,
                result: None,
            },
            Choice {
                extension: ".nef",
                selected: true,
                registered: true,
                foreign: false,
                result: None,
            },
        ];
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            draw_choices(
                ui,
                &mut choices,
                Components {
                    bundle: true,
                    ..Default::default()
                },
            )
        });
        output.textures_delta.clear();
        let rect = ctx
            .data(|data| data.get_temp::<Rect>(egui::Id::new("thumbnail-choice-.dng")))
            .expect("extension checkbox bounds");
        let input = egui::RawInput {
            events: gloamere_ui_probe::input::events(
                &gloamere_ui_probe::Command::ClickAt(rect.center().x, rect.center().y),
                None,
            )
            .unwrap(),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            draw_choices(
                ui,
                &mut choices,
                Components {
                    bundle: true,
                    ..Default::default()
                },
            )
        });
        output.textures_delta.clear();
        assert!(choices[0].selected);
        assert!(choices[1].selected && choices[1].registered);
        assert!(
            !choices[0].registered,
            "changing a checkbox does not write the registry"
        );
    }

    #[test]
    fn disabled_formats_can_only_remove_old_owned_handlers() {
        let mut choice = Choice {
            extension: ".psd",
            selected: false,
            registered: false,
            foreign: false,
            result: None,
        };
        let components = Components {
            bundle: true,
            ..Default::default()
        };
        assert!(components.disabled(&choice).is_some());
        choice.registered = true;
        assert!(components.disabled(&choice).is_none());
        choice.registered = false;
        for ext in [".pdf", ".avif", ".heic"] {
            choice.extension = ext;
            assert!(components.disabled(&choice).is_some());
        }
        choice.extension = ".dng";
        assert!(components.disabled(&choice).is_none());
        choice.foreign = true;
        assert!(components.disabled(&choice).is_some());
    }

    #[test]
    fn installed_runtime_resolves_the_stable_launcher_bundle() {
        let directory = tempfile::tempdir().unwrap();
        let runtime = directory.path().join("runtime/gloamere-image-ui.exe");
        std::fs::create_dir(runtime.parent().unwrap()).unwrap();
        let dll = directory.path().join("gloamere_shell.dll");
        std::fs::write(&dll, []).unwrap();
        assert!(find_bundle(&runtime).is_none());
        std::fs::write(directory.path().join("gloamere-image.exe"), []).unwrap();
        assert_eq!(find_bundle(&runtime), Some(dll));
    }
}
