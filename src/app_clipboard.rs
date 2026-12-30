use super::*;

impl ImageApp {
    pub(super) fn open_clipboard_now(&mut self, ctx: &egui::Context) {
        if self.work.is_some() || self.loading || self.document_blocked() {
            return;
        }
        let cancel = Cancellation::default();
        let token = cancel.clone();
        let (tx, receiver) = mpsc::sync_channel(1);
        let thread = std::thread::spawn(move || {
            let result = protected(
                || {
                    token.check()?;
                    let input = light_image_tool::clipboard::ClipboardAdapter::new()
                        .read_image_or_file()
                        .map_err(|e| ToolError::Invalid(e.to_string()))?;
                    if let light_image_tool::clipboard::ClipboardInput::Pixels(pixels) = &input {
                        pixels.pixels.prepare_display(&token)?;
                    }
                    token.check()?;
                    Ok(input)
                },
                "剪贴板读取异常；当前图像未修改",
            );
            let _ = tx.try_send(WorkResult::ClipboardRead(result));
        });
        self.work = Some(Work {
            generation: self.generation,
            cancel,
            receiver,
            export_thread: Some(thread),
        });
        self.status = "正在读取剪贴板图像…".into();
        ctx.request_repaint();
    }
    pub(super) fn copy_image(&mut self, ctx: &egui::Context) {
        if self.work.is_some() || self.loading || self.document_blocked() {
            return;
        }
        let Some(pixels) = self.pixels.clone() else {
            return;
        };
        let success = if self.playback.is_some() {
            "已复制当前帧（完整静态像素）"
        } else {
            "已复制完整图像像素"
        }
        .to_string();
        let cancel = Cancellation::default();
        let token = cancel.clone();
        let (tx, receiver) = mpsc::sync_channel(1);
        let thread = std::thread::spawn(move || {
            let result = protected(
                || {
                    token.check()?;
                    light_image_tool::clipboard::ClipboardAdapter::new()
                        .copy_pixels_cancellable(&pixels, &token)
                        .map(|()| success)
                        .map_err(|e| match e {
                            light_image_tool::clipboard::ClipboardError::Cancelled => {
                                ToolError::Cancelled
                            }
                            e => ToolError::Invalid(e.to_string()),
                        })
                },
                "剪贴板写入异常；请重试或导出 PNG 副本",
            );
            let _ = tx.try_send(WorkResult::ClipboardCopied(result));
        });
        self.work = Some(Work {
            generation: self.generation,
            cancel,
            receiver,
            export_thread: Some(thread),
        });
        self.status = "正在复制完整图像像素…".into();
        ctx.request_repaint();
    }
    pub(super) fn copy_path(&mut self, ctx: &egui::Context) {
        if self.work.is_some() || self.loading {
            return;
        }
        let Some(path) = self
            .loaded
            .as_ref()
            .map(|l| l.path.to_string_lossy().into_owned())
        else {
            return;
        };
        let cancel = Cancellation::default();
        let token = cancel.clone();
        let (tx, receiver) = mpsc::sync_channel(1);
        let thread = std::thread::spawn(move || {
            let result = protected(
                || {
                    token.publish(|| {
                        light_image_tool::clipboard::ClipboardAdapter::new()
                            .copy_text(&path)
                            .map_err(|e| ToolError::Invalid(e.to_string()))?;
                        Ok("已复制文件路径".into())
                    })
                },
                "路径复制未完成，请重试",
            );
            let _ = tx.try_send(WorkResult::ClipboardCopied(result));
        });
        self.work = Some(Work {
            generation: self.generation,
            cancel,
            receiver,
            export_thread: Some(thread),
        });
        self.status = "正在复制文件路径…".into();
        ctx.request_repaint();
    }
    pub(super) fn set_temporary_image(
        &mut self,
        image: light_image_tool::clipboard::ClipboardImage,
        ctx: &egui::Context,
    ) {
        let mut status = image.color_status;
        if !image.warnings.is_empty() {
            status.push_str(&format!("；{}", image.warnings.join("；")));
        }
        self.load_temporary(
            DocumentSource::Clipboard,
            image.pixels,
            status,
            image.color_managed,
            ctx,
        );
    }
    pub(super) fn load_temporary(
        &mut self,
        source: DocumentSource,
        pixels: Arc<light_image_tool::memory::Pixels>,
        status: String,
        managed: bool,
        ctx: &egui::Context,
    ) {
        self.cancel_background();
        self.generation += 1;
        self.directory_generation += 1;
        self.directory_worker.cancel();
        self.directory_scanning = false;
        self.thumbnail_busy = None;
        self.thumbnail_cache.clear();
        self.siblings.clear();
        self.ai.set_scope(&[], None);
        self.ai_rebuild_view();
        self.directory_path = None;
        self.requested_path = None;
        self.position = 0;
        self.keep_tab_position();
        self.tabs.detach();
        self.opening_pair = None;
        self.opening_hit = None;
        self.loaded = None;
        self.evidence = None;
        self.evidence_attempted = true;
        self.evidence_stage = EvidenceStage::NotStarted;
        self.playback = None;
        self.source = source;
        self.temporary_color_status = status;
        self.temporary_color_managed = managed;
        self.temporary_original = Some(pixels.clone());
        self.pixels = Some(pixels);
        self.clear_edit_history();
        self.edited = true;
        self.exported_pixels = None;
        self.loading = false;
        self.load_started = None;
        self.fit_window();
        self.resize = self.dimensions();
        self.crop = [0, 0, self.resize[0], self.resize[1]];
        self.refresh_texture(ctx);
        self.status = format!("{} · 尚未保存 · 未读取原文件来源", self.document_name());
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
            "gloamere-image · {}",
            self.document_name()
        )));
    }
}
