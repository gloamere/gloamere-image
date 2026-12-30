use super::*;
impl ImageApp {
    pub(super) fn update_settings_ui(&mut self, ui: &mut egui::Ui) {
        use light_image_tool::updater::client::State;
        let offline = !self.updater.is_configured();
        dialog_ui::field_label(
            ui,
            concat!(
                "当前版本  ",
                env!("CARGO_PKG_VERSION"),
                "   ·   Windows x64"
            ),
        );
        if offline {
            dialog_ui::note(ui, "在线更新尚未开放。下方偏好仅保存在本机，不会发起下载。")
                .on_hover_text(self.updater.state.text());
        } else {
            dialog_ui::note(ui, self.updater.state.text());
        }
        if dialog_ui::action(
            ui,
            dialog_ui::Tone::Secondary,
            "检查更新",
            !offline
                && !matches!(
                    self.updater.state,
                    State::Ready { .. }
                        | State::Checking
                        | State::Downloading { .. }
                        | State::Installing
                        | State::PendingHealth
                        | State::WaitingExit(_)
                ),
        )
        .on_disabled_hover_text(if offline {
            "此版本未配置正式发布公钥"
        } else if matches!(self.updater.state, State::Ready { .. }) {
            "已有通过校验的更新，请先取消或正常退出安装"
        } else {
            "已有更新任务正在进行"
        })
        .on_hover_text("手动检查不会自动下载")
        .clicked()
        {
            self.updater.manual_check();
        }
        if matches!(
            self.updater.state,
            State::Available { .. } | State::Paused(_)
        ) {
            ui.checkbox(
                &mut self.updater.allow_metered_once,
                "允许本次在计费或费用未知网络下载",
            );
            if ui.button("下载并在正常退出后更新").clicked() {
                let _ = self.updater.begin_download(
                    light_image_tool::updater::client::Authorization::ExplicitApp,
                    self.work.is_some() || self.ai.is_busy(),
                );
            }
        }
        if matches!(self.updater.state, State::Downloading { .. })
            && ui.button("暂停下载").clicked()
        {
            self.updater.pause();
        }
        if matches!(
            self.updater.state,
            State::Downloading { .. } | State::Paused(_) | State::Ready { .. }
        ) && ui.button("取消本次更新").clicked()
        {
            self.updater.cancel();
        }
        ui.separator();
        dialog_ui::field_label(ui, "更新偏好");
        let mut automatic = self.updater.preferences.automatic_app_updates;
        if ui.checkbox(&mut automatic, "自动更新应用").changed() {
            self.updater.set_automatic_app(automatic);
        }
        dialog_ui::note(
            ui,
            "自动检查和下载稳定版，工作保存并正常退出后安装。安装程序尚未签名，Windows 可能提示未知发布者。",
        );
        let mut models = self.updater.preferences.automatic_installed_model_updates;
        if ui.checkbox(&mut models, "自动更新已安装的模型").changed() {
            self.updater.set_model_updates(models);
            if models && !offline {
                self.model_updater.request();
            } else {
                self.model_updater.pause();
            }
        }
        if models && !offline {
            ui.checkbox(
                &mut self.model_updater.allow_metered_once,
                "本次允许在计费或费用未知的网络下载模型",
            );
            if self.model_updater.is_busy() {
                if ui.button("暂停模型更新").clicked() {
                    self.model_updater.pause();
                }
            } else if ui.button("检查并更新已安装模型").clicked() {
                self.model_updater.request();
            }
            dialog_ui::note(ui, &self.model_updater.status);
        }
        let mut metered = self.updater.preferences.allow_metered_metadata;
        if ui
            .checkbox(&mut metered, "允许在计费网络上检查更新信息")
            .changed()
        {
            self.updater.set_metered_metadata(metered);
        }
        dialog_ui::note(ui, "计费网络上的安装包和模型下载仍需单独允许。");
        ui.collapsing("下载与安装说明", |ui| {
            if offline {
                dialog_ui::note(ui, self.updater.state.text());
            }
            dialog_ui::note(ui, "只更新已安装的模型，不添加新模型，不开启实验筛查或上传原图。默认关闭自动更新。");
            dialog_ui::note(ui, "更新通过 HTTPS 与 TUF 验签，不跳过系统保护。低电量、节能或处理繁忙时暂停，不强制关闭窗口或重启系统。");
            dialog_ui::note(ui, "暂停保留临时包，取消仅清理本应用的临时下载。安装开始后不会强制终止安装器。");
        });
        if let Some(error) = &self.updater.settings_error {
            ui.colored_label(crate::app_theme::palette(ui.ctx()).error, error);
        }
    }
}
