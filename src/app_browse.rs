use super::*;
use light_image_tool::{pixel_cache, settings::ViewerOptions};
use std::time::Duration;

pub(super) struct BrowseState {
    pub options: ViewerOptions,
    pub running: bool,
    deadline: Option<f64>,
    wheel: Wheel,
    neighbours: Option<(u64, usize, usize)>,
    warm_at: Option<f64>,
    pub maintenance: BrowserWorker<String>,
    cache_message: Option<String>,
}

#[derive(Default)]
struct Wheel {
    last_step: Option<f64>,
    previous: Option<f64>,
    pending: f32,
}

impl Wheel {
    fn step(&mut self, delta: f32, now: f64) -> Option<isize> {
        if delta == 0. || !delta.is_finite() {
            return None;
        }
        if self.previous.is_none_or(|last| now - last > 0.18)
            || self.pending.signum() != delta.signum()
        {
            self.pending = 0.;
        }
        self.previous = Some(now);
        if self.last_step.is_some_and(|last| now - last < 0.14) {
            return None;
        }
        self.pending += delta;
        if self.pending.abs() < 18. {
            return None;
        }
        self.last_step = Some(now);
        self.pending = 0.;
        Some(if delta < 0. { 1 } else { -1 })
    }
}

impl BrowseState {
    pub fn new(ctx: egui::Context) -> Self {
        Self {
            running: false,
            deadline: None,
            wheel: Wheel::default(),
            options: ViewerOptions::default(),
            neighbours: None,
            warm_at: None,
            maintenance: BrowserWorker::new("viewer-cache", ctx, |_, _| Ok(String::new())),
            cache_message: None,
        }
    }
    pub fn reset_timer(&mut self) {
        self.deadline = None;
        self.neighbours = None;
        self.warm_at = None;
    }

    fn advance(&mut self, ctx: &egui::Context, now: f64, paused: bool) -> bool {
        if paused || !self.running {
            self.deadline = None;
            return false;
        }
        let deadline = *self
            .deadline
            .get_or_insert(now + f64::from(self.options.slideshow_seconds));
        if deadline <= now {
            self.deadline = None;
            true
        } else {
            ctx.request_repaint_after(Duration::from_secs_f64(deadline - now));
            false
        }
    }
}

impl ImageApp {
    pub(super) fn save_viewer_options(&mut self) {
        if let Some(path) = self.settings_path.as_ref()
            && let Err(e) = self
                .browse
                .options
                .save(&path.with_file_name("viewer.json"))
        {
            self.settings_warning = Some(format!("浏览偏好只在本次有效，{e}"));
        }
    }

    pub(super) fn toggle_slideshow(&mut self) {
        if self.browse.running {
            self.browse.running = false;
            self.status = "幻灯片已停止".into();
        } else if self.unsaved()
            || self.editing
            || self.pixels.is_none()
            || self.ai_visible_count() < 2
        {
            self.status = "请先结束编辑，并在列表中保留至少两张图片".into();
        } else {
            self.browse.running = true;
            self.status = "幻灯片播放中 · Esc 停止".into();
        }
        self.browse.deadline = None;
    }

    pub(super) fn update_browsing(&mut self, ctx: &egui::Context, now: f64, modal: bool) {
        if let Some(response) = self.browse.maintenance.take_result() {
            self.browse.cache_message = Some(response.result.unwrap_or_else(|e| e.to_string()));
        }
        if self.browse.maintenance.is_busy() {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
        if self.error.is_some()
            || self.unsaved()
            || self.editing
            || (!self.directory_scanning && self.ai_visible_count() < 2)
        {
            self.browse.running = false;
        }
        let blocked = modal
            || self.loading
            || self.directory_scanning
            || self.work.is_some()
            || self.editing
            || self.loaded.is_none()
            || self.more_open
            || egui::Popup::is_any_open(ctx)
            || ctx.input(|i| {
                !i.raw.focused || i.viewport().minimized == Some(true) || i.pointer.any_down()
            });
        let typing = ctx.egui_wants_keyboard_input() && !viewer_ui::command_has_focus(ctx);
        if self.browse.advance(ctx, now, blocked || typing) {
            self.navigate(1);
            return;
        }
        if blocked || !self.browse.options.preload || self.ai_visible_count() < 2 {
            if self.browse.neighbours.take().is_some() {
                self.loader.cancel_prefetch();
            }
            self.browse.warm_at = None;
            return;
        }
        let (Some(next), Some(previous)) =
            (self.ai_navigation_target(1), self.ai_navigation_target(-1))
        else {
            return;
        };
        let pair = (self.generation, next, previous);
        if self.browse.neighbours != Some(pair) {
            self.loader.cancel_prefetch();
            self.browse.neighbours = Some(pair);
            self.browse.warm_at = Some(now + 0.32);
        }
        if let Some(when) = self.browse.warm_at {
            if now < when {
                ctx.request_repaint_after(Duration::from_secs_f64(when - now));
            } else if let Some(path) = self.siblings.get(next) {
                self.loader.prefetch(
                    self.generation,
                    path.clone(),
                    self.siblings.get(previous).cloned(),
                );
                self.browse.warm_at = None;
            }
        }
    }

    pub(super) fn browse_wheel(&mut self, ui: &egui::Ui) -> bool {
        if !self.browse.options.wheel_navigate
            || self.long_image
            || self.editing
            || self.comparison.active()
            || ui.input(|i| {
                i.modifiers.command || i.modifiers.ctrl || i.modifiers.shift || i.modifiers.alt
            })
        {
            return false;
        }
        let (time, delta) = ui.input(|i| {
            (
                i.time,
                i.events
                    .iter()
                    .map(|event| match event {
                        egui::Event::MouseWheel { unit, delta, .. } => {
                            delta.y
                                * match unit {
                                    egui::MouseWheelUnit::Point => 1.,
                                    egui::MouseWheelUnit::Line => 40.,
                                    egui::MouseWheelUnit::Page => 200.,
                                }
                        }
                        _ => 0.,
                    })
                    .sum::<f32>(),
            )
        });
        if let Some(step) = self.browse.wheel.step(delta, time) {
            self.navigate(step);
        }
        // Swallow the smooth tail too, or a wheel turn would both change image and zoom.
        true
    }

    fn cache_task(&mut self, clear: bool) {
        if clear {
            self.loader.clear_cache();
        }
        let limits = pixel_cache::CacheLimits::from_mib(self.browse.options.cache_mib);
        self.browse.cache_message = None;
        self.browse.maintenance.request_with_operation(
            BrowserRequest {
                generation: self.generation,
                path: PathBuf::new(),
                cancel: Cancellation::default(),
            },
            move |_, cancel| {
                let cache = pixel_cache::shared()
                    .ok_or_else(|| ToolError::Invalid("本机没有可用的缓存目录".into()))?;
                cancel.check()?;
                cache.set_limits(limits);
                let removed = if clear { cache.clear() } else { cache.evict() };
                let stats = cache.stats();
                Ok(if clear && stats.entries != 0 {
                    format!("仍有 {} 条缓存未能清理，请稍后重试", stats.entries)
                } else {
                    format!(
                        "缓存 {} 张 · {:.1} MiB · 已清理 {:.1} MiB",
                        stats.entries,
                        stats.bytes as f64 / 1048576.,
                        removed as f64 / 1048576.
                    )
                })
            },
        );
    }

    pub(super) fn browse_menu(&mut self, ui: &mut egui::Ui) -> bool {
        let mut close = false;
        if ui
            .add_enabled(
                self.loaded.is_some() && !self.loading,
                ActionButton::new(
                    Icon::FitWidth,
                    &self
                        .commands
                        .bindings
                        .named(settings::bindings::Action::Read, "连续阅读"),
                )
                .menu(),
            )
            .clicked()
        {
            self.start_strip(ui.ctx());
            close = true;
        }
        let running = self.browse.running;
        let can_start = self.loaded.is_some()
            && !self.editing
            && !self.unsaved()
            && self.ai_visible_count() >= 2;
        let start = ui.add_enabled(
            running || can_start,
            ActionButton::new(
                if running { Icon::Pause } else { Icon::Play },
                &self.commands.bindings.named(
                    settings::bindings::Action::Slide,
                    if running {
                        "停止幻灯片"
                    } else {
                        "播放幻灯片"
                    },
                ),
            )
            .menu(),
        );
        if start
            .on_disabled_hover_text("请结束编辑，并保留至少两张可浏览图片")
            .clicked()
        {
            self.toggle_slideshow();
            close = true;
        }
        self.browse_preferences(ui);
        close
    }

    pub(super) fn browse_preferences(&mut self, ui: &mut egui::Ui) {
        let before = self.browse.options;
        ui.horizontal(|ui| {
            ui.label("幻灯片间隔");
            ui.add(
                egui::DragValue::new(&mut self.browse.options.slideshow_seconds)
                    .range(1..=120)
                    .suffix(" 秒"),
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.browse.options.wheel_navigate, "滚轮切换图片")
                .on_hover_text("按住 Ctrl 可缩放。长图和编辑模式保留原操作");
            ui.checkbox(&mut self.browse.options.preload, "空闲时预读前后图片")
                .on_hover_text("仅在内存预读本地 JPEG、PNG 和 BMP，单张不超过 600 万像素、12 MiB");
        });
        if before != self.browse.options {
            self.browse.deadline = None;
            self.save_viewer_options();
        }
    }

    pub(super) fn cache_menu(&mut self, ui: &mut egui::Ui) {
        let previous = self.browse.options;
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.browse.options.quick_edit, "显示编辑按钮");
            ui.checkbox(&mut self.browse.options.quick_compare, "显示双图对比按钮");
        });
        dialog_ui::note(ui, "窗口较窄时，可在“更多”菜单找到这些工具。");
        ui.separator();
        dialog_ui::field_label(ui, "本地像素缓存");
        dialog_ui::note(
            ui,
            "加快再次打开图片的速度。缓存包含图像像素和原路径，关闭后保留已有记录。",
        );
        let mut clear = false;
        ui.add_enabled_ui(!self.browse.maintenance.is_busy(), |ui| {
            ui.horizontal(|ui| {
                let mib = &mut self.browse.options.cache_mib;
                let label = |n: u32| {
                    if n == 0 {
                        "关闭".to_owned()
                    } else {
                        format!("{n} MiB")
                    }
                };
                egui::ComboBox::from_id_salt("cache-size")
                    .selected_text(label(*mib))
                    .show_ui(ui, |ui| {
                        for value in [0, 256, 512, 1024, 2048, 4096] {
                            ui.selectable_value(mib, value, label(value));
                        }
                    });
                clear = ui.button("清空缓存").clicked();
            });
        });
        if previous != self.browse.options {
            self.save_viewer_options();
        }
        if clear || previous.cache_mib != self.browse.options.cache_mib {
            self.cache_task(clear);
        }
        if self.browse.maintenance.is_busy() {
            ui.spinner();
        }
        if let Some(message) = &self.browse.cache_message {
            ui.small(message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wheel_accumulates_fine_input_and_ignores_burst_tails() {
        let mut wheel = Wheel::default();
        assert_eq!(wheel.step(4., 0.), None);
        assert_eq!(wheel.step(14., 0.04), Some(-1));
        assert_eq!(wheel.step(40., 0.09), None);
        assert_eq!(wheel.step(-40., 0.28), Some(1));
        assert_eq!(wheel.step(-40., 0.33), None);
    }
    #[test]
    fn paused_slideshow_never_catches_up_after_a_modal_or_focus_change() {
        let ctx = egui::Context::default();
        let mut state = BrowseState::new(ctx.clone());
        state.running = true;
        state.options.slideshow_seconds = 2;
        assert!(!state.advance(&ctx, 0., false));
        assert!(!state.advance(&ctx, 2., true));
        assert!(!state.advance(&ctx, 100., false));
        assert!(!state.advance(&ctx, 101.99, false));
        assert!(state.advance(&ctx, 102., false));
        assert!(!state.advance(&ctx, 102.01, false));
    }
}
