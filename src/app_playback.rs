use super::*;

impl ImageApp {
    pub(super) fn update_animation_activity(&mut self, ctx: &egui::Context) {
        let blocked = self.loading
            || self.dialog_open()
            || self.editing
            || self.more_open
            || egui::Popup::is_any_open(ctx)
            || self.work.is_some()
            || ctx.input(|i| !i.raw.focused || i.viewport().minimized == Some(true));
        if let Some(playback) = &mut self.playback {
            if blocked && !playback.suspended {
                playback.clock.pause();
                playback.suspended = true;
            } else if !blocked && playback.suspended {
                playback.suspended = false;
                if !playback.manual_paused && !playback.ended {
                    playback.clock.resume(Instant::now());
                }
            }
        }
    }
    pub(super) fn toggle_playback(&mut self) {
        self.reader.close();
        if let Some(playback) = &mut self.playback {
            if playback.ended || playback.requires_restart {
                self.restart_animation();
                return;
            }
            playback.manual_paused = !playback.manual_paused;
            if playback.manual_paused {
                playback.clock.pause();
            } else if !playback.suspended {
                playback.clock.resume(Instant::now());
            }
        }
    }
    pub(super) fn step_animation(&mut self) {
        self.reader.close();
        if let Some(playback) = &mut self.playback {
            if playback.ended || playback.requires_restart {
                return;
            }
            playback.manual_paused = true;
            playback.clock.pause();
            playback.step_requested = true;
        }
    }
    pub(super) fn restart_animation(&mut self) {
        self.reader.close();
        let Some(playback) = &mut self.playback else {
            return;
        };
        playback.cancel.cancel();
        self.animation_worker.stop();
        playback.cancel = Cancellation::default();
        playback.pending = None;
        playback.in_flight = None;
        playback.ended = false;
        playback.eof_pending = false;
        playback.requires_restart = false;
        playback.manual_paused = false;
        playback.step_requested = true;
        playback.warning = None;
        let speed = playback.clock.speed();
        playback.clock = PlaybackClock::new(playback.source.first_delay);
        playback.clock.set_speed(speed, Instant::now());
        playback.scrub = None;
        if !playback.suspended {
            playback.clock.resume(Instant::now());
        }
        self.request_animation_frame(true);
    }
    pub(super) fn poll_animation(&mut self, ctx: &egui::Context) {
        self.update_animation_activity(ctx);
        if let Some(response) = self.animation_worker.take_result()
            && response.generation == self.generation
            && let Some(playback) = &mut self.playback
            && playback.in_flight == Some(response.request_id)
        {
            playback.in_flight = None;
            match response.result {
                Ok(Some(frame)) => playback.pending = Some(frame),
                Ok(None) => {
                    playback.eof_pending = true;
                }
                Err(error) => {
                    playback.clock.pause();
                    playback.manual_paused = true;
                    playback.requires_restart = true;
                    playback.step_requested = false;
                    playback.warning = Some(format!(
                        "动画已暂停，保留最后正确帧：{error}；只能从头重新播放"
                    ));
                }
            }
        }
        let now = Instant::now();
        if let Some(playback) = &mut self.playback
            && playback.eof_pending
            && !playback.suspended
            && (playback.clock.due(now) || playback.step_requested)
        {
            playback.ended = true;
            playback.clock.pause();
            playback.step_requested = false;
            playback.eof_pending = false;
            playback.elapsed = playback.elapsed.saturating_add(playback.frame_delay);
        }
        let display = self.playback.as_ref().is_some_and(|p| {
            !p.suspended && (p.step_requested || p.clock.due(now)) && p.pending.is_some()
        });
        if display {
            let playback = self.playback.as_mut().unwrap();
            let frame = playback.pending.take().unwrap();
            playback.step_requested = false;
            playback.frame_index = frame.frame_index;
            playback.traversal = frame.traversal;
            playback.elapsed = frame.elapsed;
            playback.frame_delay = frame.delay;
            if frame.delay_normalized {
                playback.warning = Some("部分帧延时不足 20 ms，按 20 ms 播放".into());
            }
            if !playback.clock.accept_frame(frame.delay, now) {
                playback.manual_paused = true;
                playback.warning = Some("解码或绘制延迟过大，动画已暂停；可从头播放".into());
            }
            self.pixels = Some(frame.pixels.clone());
            if let Some(loaded) = &mut self.loaded {
                loaded.pixels = frame.pixels;
            }
            self.refresh_texture(ctx);
        }
        let needs = self.playback.as_ref().is_some_and(|p| {
            !p.suspended
                && !p.ended
                && !p.eof_pending
                && p.pending.is_none()
                && p.in_flight.is_none()
                && (p.clock.is_playing() || p.step_requested)
        });
        if needs {
            self.request_animation_frame(false);
        }
        if let Some(playback) = &self.playback {
            if playback.in_flight.is_some() {
                ctx.request_repaint_after(std::time::Duration::from_millis(8));
            } else if let Some(delay) = playback.clock.wake_after(now) {
                ctx.request_repaint_after(delay.max(std::time::Duration::from_millis(1)));
            }
        }
    }
    pub(super) fn seek_animation(&mut self, frame: u32) {
        if self.loading || self.work.is_some() || self.dialog_open() {
            return;
        }
        let Some(playback) = &mut self.playback else {
            return;
        };
        if frame == 0 || frame > playback.source.frame_count.unwrap_or(playback.frame_index) {
            return;
        }
        self.reader.close();
        playback.cancel.cancel();
        self.animation_worker.stop();
        playback.cancel = Cancellation::default();
        playback.pending = None;
        playback.scrub = None;
        playback.ended = false;
        playback.eof_pending = false;
        playback.requires_restart = false;
        playback.manual_paused = true;
        playback.step_requested = true;
        playback.warning = None;
        playback.clock.pause();
        playback.sequence = playback.sequence.wrapping_add(1);
        playback.in_flight = Some(playback.sequence);
        self.animation_worker.seek(
            AnimationRequest {
                generation: self.generation,
                request_id: playback.sequence,
                source: playback.source.clone(),
                cancel: playback.cancel.clone(),
                restart: true,
            },
            frame,
        );
    }
    pub(super) fn export_frame(&mut self) {
        let Some(playback) = self.playback.as_mut() else {
            return;
        };
        if self.loading || self.work.is_some() || playback.step_requested {
            return;
        }
        playback.manual_paused = true;
        playback.clock.pause();
        let frame = playback.frame_index;
        if !self.color_managed() {
            self.error = Some("颜色未核验，暂不能导出校准副本".into());
            return;
        }
        if let Some(image) = &self.loaded {
            let stem = image.path.file_stem().unwrap_or_default().to_string_lossy();
            self.format = ExportFormat::Png;
            self.export_name = image
                .path
                .with_file_name(format!("{stem}-第{frame}帧.png"))
                .to_string_lossy()
                .into_owned();
            self.export_draft.reset(&self.export_name);
            self.export_dialog = true;
            self.export_generation = Some(self.generation);
        }
    }
    pub(super) fn playback_controls(&mut self, ui: &mut egui::Ui) {
        let Some(p) = self.playback.as_ref() else {
            return;
        };
        let paused = p.manual_paused || p.ended;
        let busy = p.step_requested || self.loading || self.work.is_some();
        let mut speed = p.clock.speed();
        let max = p.source.frame_count.unwrap_or(p.frame_index).max(1);
        let current = p.frame_index;
        let mut frame = p.scrub.unwrap_or(current);
        let warning = p.warning.clone();
        let elapsed = p.elapsed.as_secs_f64();
        let ended = p.ended;
        let w = ui.available_width();
        let compact = w < 590.;
        let tight = w < 390.;
        let mut seek = None;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = if compact { 3. } else { 6. };
            ui.add_space(if compact { 2. } else { 12. });
            if ui
                .add_enabled(
                    !busy,
                    CompactAction::new(
                        if paused { Icon::Play } else { Icon::Pause },
                        if paused {
                            "播放动画"
                        } else {
                            "暂停动画"
                        },
                    ),
                )
                .clicked()
            {
                self.toggle_playback();
            }
            if ui
                .add_enabled(
                    current > 1 && !busy,
                    CompactAction::new(Icon::Previous, "上一帧（暂停）"),
                )
                .clicked()
            {
                seek = Some(current - 1);
            }
            if ui
                .add_enabled(
                    !busy && !ended,
                    CompactAction::new(Icon::Step, "下一帧（暂停）"),
                )
                .clicked()
            {
                self.step_animation();
            }
            if !tight
                && ui
                    .add(CompactAction::new(Icon::Restart, "从头播放"))
                    .clicked()
            {
                self.restart_animation();
            }
            if max > 1 && !tight {
                ui.spacing_mut().slider_width =
                    (w - if compact { 353. } else { 518. }).clamp(50., 570.);
                let bar = controls::slider(
                    ui,
                    egui::Slider::new(&mut frame, 1..=max)
                        .show_value(false)
                        .text(""),
                );
                let play = self.playback.as_mut().unwrap();
                if bar.dragged() {
                    play.scrub = Some(frame);
                    play.manual_paused = true;
                    play.clock.pause();
                } else if bar.changed() || bar.drag_stopped() {
                    seek = Some(frame);
                }
            }
            let label = if compact {
                format!("{frame}/{max}")
            } else {
                format!(
                    "{frame} / {max} 帧   ·   {elapsed:.2} s{}",
                    if ended { " 结束" } else { "" }
                )
            };
            ui.small(label).on_hover_text(
                warning.unwrap_or_else(|| "拖动至目标帧后暂停，空格继续播放".into()),
            );
            egui::ComboBox::from_id_salt("playback-speed")
                .width(if compact { 60. } else { 75. })
                .selected_text(format!("{}×", speed as f32 / 100.))
                .show_ui(ui, |ui| {
                    for pct in [25, 50, 75, 100, 125, 150, 200, 300, 400] {
                        ui.selectable_value(&mut speed, pct, format!("{}×", pct as f32 / 100.));
                    }
                });
            if !tight
                && ui
                    .add_enabled(!busy, CompactAction::new(Icon::Export, "保存当前帧为图片"))
                    .clicked()
            {
                self.export_frame();
            }
        });
        if let Some(play) = self.playback.as_mut()
            && play.clock.speed() != speed
        {
            play.clock.set_speed(speed, Instant::now());
        }
        if let Some(frame) = seek {
            self.seek_animation(frame);
        }
    }
    pub(super) fn extract_current_frame(&mut self, ctx: &egui::Context) {
        let Some(playback) = self.playback.take() else {
            self.extract_dialog = false;
            return;
        };
        playback.cancel.cancel();
        self.animation_worker.stop();
        let name = self.document_name();
        let frame = playback.frame_index;
        self.temporary_color_status = playback.source.color_status.clone();
        self.temporary_color_managed = playback.source.color_managed;
        self.temporary_original = self.pixels.clone();
        self.keep_tab_position();
        self.tabs.detach();
        self.loaded = None;
        self.source = DocumentSource::ExtractedFrame { name, frame };
        self.generation += 1;
        self.directory_generation += 1;
        self.directory_worker.cancel();
        self.directory_scanning = false;
        self.siblings.clear();
        self.ai.set_scope(&[], None);
        self.ai_rebuild_view();
        self.requested_path = None;
        self.directory_path = None;
        self.position = 0;
        self.thumbnail_worker.cancel();
        self.thumbnail_busy = None;
        self.thumbnail_cache.clear();
        if let Some(task) = &self.evidence_task {
            task.cancel.cancel();
        }
        self.evidence = None;
        self.evidence_attempted = true;
        self.clear_edit_history();
        self.edited = true;
        self.exported_pixels = None;
        self.extract_dialog = false;
        self.editing = true;
        self.info_open = false;
        self.status = "当前帧 · 静态副本 · 尚未保存".into();
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
            "gloamere-image · {}",
            self.document_name()
        )));
    }
}
