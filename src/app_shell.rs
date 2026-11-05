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

fn draw_choices(ui: &mut egui::Ui, choices: &mut [Choice]) {
    let colors = app_theme::palette(ui.ctx());
    for choice in choices {
        ui.horizontal_wrapped(|ui| {
            let response = ui.checkbox(&mut choice.selected, choice.extension);
            if response.changed() {
                choice.result = None;
            }
            #[cfg(test)]
            ui.ctx().data_mut(|data| {
                data.insert_temp(
                    egui::Id::new(format!("thumbnail-choice-{}", choice.extension)),
                    response.rect,
                )
            });
            super::probe_ui::record(
                ui.ctx(),
                format!("thumbnail-{}", choice.extension),
                choice.extension,
                &response,
                false,
                true,
            );
            if let Some(result) = &choice.result {
                match result {
                    Ok(()) => {
                        ui.small(if choice.registered {
                            "已启用"
                        } else {
                            "已移除"
                        });
                    }
                    Err(error) => {
                        ui.colored_label(colors.warning, format!("失败：{error}"));
                    }
                }
            } else if choice.foreign {
                ui.small("当前由其它程序提供");
            } else if choice.registered {
                ui.small("已启用");
            }
        });
    }
}

impl ImageApp {
    pub(super) fn shell_settings_ui(&mut self, ui: &mut egui::Ui) {
        let choices = self.shell_settings.choices.get_or_insert_with(|| {
            assoc::THUMBNAIL_EXTENSIONS
                .iter()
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
                .collect()
        });
        ui.label("选中会替换对应扩展名的缩略图提供者；取消仅移除本应用的注册。");
        ui.small("PSD / PSB / EPS / AI / TGA 的缩略图解码尚未接通；其它格式取决于已安装解码组件。注册成功不等于已验证预览。");
        draw_choices(ui, choices);
        let pending = choices
            .iter()
            .any(|choice| choice.selected != choice.registered);
        if ui
            .add_enabled(pending, egui::Button::new("应用缩略图设置"))
            .clicked()
        {
            let bundle = std::env::current_exe()
                .ok()
                .and_then(|path| find_bundle(&path));
            let mut changed = false;
            selection::apply(choices, |extension, selected| {
                let result = if selected {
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
        if ui.button("重新读取注册状态").clicked() {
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
                extension: ".psd",
                selected: false,
                registered: false,
                foreign: false,
                result: None,
            },
            Choice {
                extension: ".psb",
                selected: true,
                registered: true,
                foreign: false,
                result: None,
            },
        ];
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            draw_choices(ui, &mut choices)
        });
        output.textures_delta.clear();
        let rect = ctx
            .data(|data| data.get_temp::<Rect>(egui::Id::new("thumbnail-choice-.psd")))
            .expect("extension checkbox bounds");
        let input = egui::RawInput {
            events: gloamere_ui_probe::input::events(
                &gloamere_ui_probe::Command::ClickAt(rect.center().x, rect.center().y),
                None,
            )
            .unwrap(),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| draw_choices(ui, &mut choices));
        output.textures_delta.clear();
        assert!(choices[0].selected);
        assert!(choices[1].selected && choices[1].registered);
        assert!(
            !choices[0].registered,
            "changing a checkbox does not write the registry"
        );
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
