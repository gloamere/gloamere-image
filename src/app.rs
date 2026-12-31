#[path = "app_actions.rs"]
mod actions_ui;
#[path = "app_ai.rs"]
mod ai_ui;
#[path = "app_annotation.rs"]
mod annotation_ui;
#[path = "app_batch.rs"]
mod batch_ui;
#[path = "app_browse.rs"]
mod browse_ui;
#[path = "app_brush.rs"]
mod brush_ui;
#[path = "app_canvas.rs"]
mod canvas_ui;
#[cfg(windows)]
#[path = "app_capture.rs"]
mod capture_ui;
#[path = "app_chrome.rs"]
mod chrome_ui;
#[path = "app_clipboard.rs"]
mod clipboard_ui;
#[path = "app_commands.rs"]
mod commands_ui;
#[path = "compare_layers.rs"]
mod compare_layers;
#[path = "app_comparison.rs"]
mod comparison_ui;
#[path = "app_context_menu.rs"]
mod context_menu_ui;
#[path = "app_controls.rs"]
mod controls;
#[path = "app_desk.rs"]
mod desk_ui;
#[path = "app_detail.rs"]
mod detail_ui;
#[path = "app_dialog.rs"]
mod dialog_ui;
#[path = "app_directory.rs"]
mod directory_ui;
#[path = "app_display.rs"]
mod display_ui;
#[path = "app_editor.rs"]
mod editor_ui;
#[path = "app_export.rs"]
mod export_ui;
#[path = "app_icon.rs"]
mod icon_ui;
#[path = "app_info.rs"]
mod info_ui;
#[path = "app_inspector.rs"]
mod inspector_ui;
#[path = "app_intents.rs"]
mod intents_ui;
#[path = "app_layout.rs"]
mod layout_ui;
#[path = "app_library.rs"]
mod library_ui;
#[path = "app_load.rs"]
mod load_ui;
#[path = "app_markup.rs"]
mod markup;
#[path = "app_menu.rs"]
mod menu_ui;
#[path = "app_navigation.rs"]
mod navigation_ui;
#[path = "app_pdf.rs"]
mod pdf_ui;
#[path = "app_playback.rs"]
mod playback_ui;
#[cfg(windows)]
#[path = "app_probe.rs"]
pub(crate) mod probe_ui;
#[path = "app_recognition.rs"]
mod recognition_ui;
#[path = "app_file_rename.rs"]
mod rename_fs;
#[path = "app_rename.rs"]
mod rename_ui;
#[path = "app_screen.rs"]
mod screen_ui;
#[path = "app_selection.rs"]
mod selection;
#[path = "app_settings.rs"]
mod settings_ui;
#[cfg(windows)]
#[path = "app_shell.rs"]
mod shell_ui;
#[path = "app_shortcuts.rs"]
mod shortcuts_ui;
#[path = "app_stickers.rs"]
mod stickers_ui;
#[path = "app_strip.rs"]
mod strip_ui;
#[path = "app_tabs.rs"]
mod tab_ui;
#[path = "app_tasks.rs"]
mod tasks;
#[path = "app_tiff.rs"]
mod tiff_ui;
#[path = "app_update.rs"]
mod update_ui;
use crate::app_theme;
use crate::viewer_ui::{self, ActionButton, CompactAction, Icon, ToolbarLayout};
use eframe::egui::{self, Color32, Pos2, Rect, Vec2};
use light_image_tool::{
    Cancellation, ToolError,
    animation::{
        AnimationFrame, AnimationRequest, AnimationSource, AnimationWorker, PlaybackClock,
    },
    browsing::{self, DirectoryListing, Request as BrowserRequest, Worker as BrowserWorker},
    edit::{self, EditOp},
    export::{self, ExportFormat, ExportOptions},
    pipeline::LoadedImage,
    provenance::{self, CheckState, EvidenceCache, EvidenceReport, EvidenceState},
    settings::{self, Appearance, CanvasBackground, Preferences},
    worker::{LoadRequest, Loader},
};
use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
    time::Instant,
};

fn accessible_path_input(
    ui: &mut egui::Ui,
    text: &mut String,
    name: &str,
    width: f32,
) -> egui::Response {
    let id = egui::Id::new(name);
    let mut too_long = false;
    ui.ctx().input_mut(|input| {
        input.consume_accesskit_action_requests(id, |request| {
            if request.action == egui::accesskit::Action::SetValue
                && let Some(egui::accesskit::ActionData::Value(value)) = &request.data
            {
                if value.encode_utf16().count() <= 32767 {
                    *text = value.to_string();
                } else {
                    too_long = true;
                }
                true
            } else {
                false
            }
        })
    });
    if too_long {
        ui.colored_label(
            app_theme::palette(ui.ctx()).error,
            "路径超过 Windows 长度限制",
        );
    }
    let field = dialog_ui::text_field(ui, text, width).id(id);
    let response = if name == "open-path-input" {
        ui.add(field.hint_text(r"D:\图片\山间日落.jpg"))
    } else if ui.memory(|m| m.has_focus(id))
        || (ui.input(|i| i.pointer.any_pressed())
            && ui
                .ctx()
                .read_response(id)
                .is_some_and(|r| r.contains_pointer()))
    {
        // Hit testing, selection and editing must all see the original text.
        ui.add(field)
    } else {
        let mut layout = |ui: &egui::Ui, value: &dyn egui::TextBuffer, available: f32| {
            let text = if name == "export-path-input" {
                dialog_ui::short_path(ui, value.as_str(), available)
            } else {
                value.as_str().to_owned()
            };
            let mut job = egui::text::LayoutJob::simple_singleline(
                text,
                egui::TextStyle::Body.resolve(ui.style()),
                ui.visuals().widgets.inactive.text_color(),
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(available);
            ui.fonts_mut(|f| f.layout_job(job))
        };
        ui.add(field.layouter(&mut layout))
    };
    #[cfg(windows)]
    probe_ui::record(ui.ctx(), name.to_owned(), name, &response, false, true);
    response
}

#[derive(Clone, Debug, Default)]
enum DocumentSource {
    #[default]
    File,
    Clipboard,
    Generated(String),
    ExtractedFrame {
        name: String,
        frame: u32,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum PendingIntent {
    Open(PathBuf),
    Reload(PathBuf),
    OpenIconEntry(PathBuf, usize),
    ReloadIcon(PathBuf, [u32; 2], u16),
    OpenPdfPage(PathBuf, u32, bool),
    SearchMatch(PathBuf, Option<u32>, String, String),
    CompareFiles(PathBuf, tasks::Generated, PathBuf),
    Tabs(tab_ui::Command),
    OpenTiffPage(PathBuf, usize),
    ReloadTiff(PathBuf, usize),
    Clipboard,
    Generated(String, tasks::Generated),
    Restore,
    Close,
}

#[derive(Clone, Copy)]
enum ImageLoad {
    Reload,
    IconEntry(usize),
    IconReload([u32; 2], u16),
    PdfPage(u32, bool),
    TiffPage(usize),
    TiffReload(usize),
}

enum WorkResult {
    Edited(light_image_tool::Result<light_image_tool::memory::Pixels>),
    Exported(light_image_tool::Result<PathBuf>),
    ClipboardRead(light_image_tool::Result<light_image_tool::clipboard::ClipboardInput>),
    ClipboardCopied(light_image_tool::Result<String>),
    FileLocated(light_image_tool::Result<String>),
}
fn protected<T>(
    operation: impl FnOnce() -> light_image_tool::Result<T>,
    message: &str,
) -> light_image_tool::Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(operation))
        .unwrap_or_else(|_| Err(ToolError::Invalid(message.into())))
}
struct PreviewTask {
    generation: u64,
    key: export_ui::PreviewKey,
    cancel: Cancellation,
    receiver: mpsc::Receiver<light_image_tool::Result<light_image_tool::memory::Pixels>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
struct Work {
    generation: u64,
    cancel: Cancellation,
    receiver: mpsc::Receiver<WorkResult>,
    // Every operation is joined; the name is retained for v0.4 test compatibility.
    export_thread: Option<std::thread::JoinHandle<()>>,
}
impl Work {
    fn spawn_export(
        generation: u64,
        operation: impl FnOnce(Cancellation) -> light_image_tool::Result<PathBuf> + Send + 'static,
    ) -> Self {
        let cancel = Cancellation::default();
        let token = cancel.clone();
        let (tx, receiver) = mpsc::sync_channel(1);
        let export_thread = std::thread::spawn(move || {
            let result = protected(|| operation(token), "导出后台异常，原图未修改");
            // Exactly one result, no acknowledgement and no UI/context lock.
            let _ = tx.try_send(WorkResult::Exported(result));
        });
        Self {
            generation,
            cancel,
            receiver,
            export_thread: Some(export_thread),
        }
    }
}
impl Drop for Work {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(thread) = self.export_thread.take()
            && thread.join().is_err()
        {
            // Never panic during renderer unwinding. The worker has still exited
            // and unwound its owned temporary before join returns.
            log::error!("export worker panicked during shutdown");
        }
    }
}
struct ProvenanceTask {
    generation: u64,
    cancel: Cancellation,
    receiver: mpsc::Receiver<light_image_tool::Result<EvidenceReport>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Drop for PreviewTask {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            log::error!("shutdown: preview worker panicked");
        }
    }
}
impl Drop for ProvenanceTask {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            log::error!("shutdown: provenance worker panicked");
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EvidenceStage {
    NotStarted,
    Running,
    Complete,
    Cancelled,
    Failed,
}
fn evidence_check_label(state: &EvidenceState, check: &CheckState) -> &'static str {
    match check {
        CheckState::Passed => "通过",
        CheckState::Failed => "失败",
        CheckState::NotChecked if matches!(state, EvidenceState::NoCredential) => {
            "不适用（未发现凭证）"
        }
        CheckState::NotChecked => "未核验",
    }
}
fn evidence_stage_label(stage: EvidenceStage) -> &'static str {
    match stage {
        EvidenceStage::NotStarted => "尚未核验",
        EvidenceStage::Running => "正在离线核验…",
        EvidenceStage::Complete => "离线核验已结束",
        EvidenceStage::Cancelled => "核验已取消，可重新核验",
        EvidenceStage::Failed => "核验任务失败，可重新核验",
    }
}
struct Playback {
    source: Arc<AnimationSource>,
    clock: PlaybackClock,
    cancel: Cancellation,
    pending: Option<AnimationFrame>,
    in_flight: Option<u64>,
    sequence: u64,
    manual_paused: bool,
    requires_restart: bool,
    suspended: bool,
    step_requested: bool,
    scrub: Option<u32>,
    ended: bool,
    eof_pending: bool,
    frame_delay: std::time::Duration,
    frame_index: u32,
    traversal: u32,
    elapsed: std::time::Duration,
    warning: Option<String>,
}
impl Playback {
    fn new(source: Arc<AnimationSource>) -> Self {
        let frame_delay = source.first_delay;
        let mut clock = PlaybackClock::new(frame_delay);
        clock.resume(Instant::now());
        Self {
            source,
            clock,
            cancel: Cancellation::default(),
            pending: None,
            in_flight: None,
            sequence: 0,
            manual_paused: false,
            requires_restart: false,
            suspended: false,
            step_requested: false,
            scrub: None,
            ended: false,
            eof_pending: false,
            frame_delay,
            frame_index: 1,
            traversal: 1,
            elapsed: std::time::Duration::ZERO,
            warning: None,
        }
    }
}
#[derive(Clone)]
struct Tile {
    _reservation: Arc<light_image_tool::memory::Reservation>,
    _display: Arc<light_image_tool::memory::PreparedDisplay>,
    texture: egui::TextureHandle,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}
pub struct Smoke {
    pub directory: PathBuf,
    pub scale: f32,
    pub show_info: bool,
    pub isolated_input: bool,
    pub show_more: bool,
    pub show_edit: bool,
    pub tool: Option<String>,
    tool_frames: u32,
    tool_settled: Option<Instant>,
    pub show_export: bool,
    pub show_error: bool,
    pub jpeg_preview: bool,
    pub crop_preview: bool,
    pub background: Option<CanvasBackground>,
    pub appearance: Option<Appearance>,
    pub icon_entry: Option<usize>,
    pub tiff_page: Option<usize>,
    pub hide_list: bool,
    pub compare_image: Option<PathBuf>,
    pub inspect_pixels: bool,
    pub alpha_view: bool,
    pub nearest_pixels: bool,
    pub reference_on_top: bool,
    pub show_sticker: bool,
    pub sticker_image: Option<PathBuf>,
    pub show_context_menu: bool,
    pub show_rename: bool,
    pub sticker_zoom_smoke: Option<egui::Align2>,
    pub sticker_read_smoke: bool,
    pub sticker_select_smoke: bool,
    context_menu_started: Option<Instant>,
    feature_stage: u8,
    pub destroy_device: bool,
    pub destroy_during_export: bool,
    pub cjk_fallback: bool,
    fault_requested: bool,
    pub workflow_image: Option<PathBuf>,
    pub workflow_opens: u16,
    pub workflow_delay_ms: u64,
    workflow_not_before: Instant,
    workflow_stage: u16,
    workflow_frame: u64,
    workflow_original: Option<(PathBuf, String, [u32; 2])>,
    workflow_records: Vec<serde_json::Value>,
    workflow_result: Option<serde_json::Value>,
    state_prepared: bool,
    root_reply: Option<mpsc::Receiver<Arc<egui::ColorImage>>>,
    pub idle_seconds: u64,
    idle_start: Option<(Instant, u64)>,
    idle_frames: Option<u64>,
    idle_wake: Arc<std::sync::atomic::AtomicBool>,
    idle_focus_start: Option<bool>,
    idle_lost_focus: bool,
}
impl Smoke {
    pub fn new(directory: PathBuf, scale: f32, show_info: bool) -> Self {
        Self {
            directory,
            scale,
            show_info,
            isolated_input: false,
            show_more: false,
            show_edit: false,
            tool: None,
            tool_frames: 0,
            tool_settled: None,
            show_export: false,
            show_error: false,
            jpeg_preview: false,
            crop_preview: false,
            background: None,
            appearance: None,
            icon_entry: None,
            tiff_page: None,
            hide_list: true,
            compare_image: None,
            inspect_pixels: false,
            alpha_view: false,
            nearest_pixels: false,
            reference_on_top: false,
            show_sticker: false,
            sticker_image: None,
            show_context_menu: false,
            show_rename: false,
            sticker_zoom_smoke: None,
            sticker_read_smoke: false,
            sticker_select_smoke: false,
            context_menu_started: None,
            feature_stage: 0,
            destroy_device: false,
            destroy_during_export: false,
            cjk_fallback: false,
            fault_requested: false,
            workflow_image: None,
            workflow_opens: 4,
            workflow_delay_ms: 0,
            workflow_not_before: Instant::now(),
            workflow_stage: 0,
            workflow_frame: 0,
            workflow_original: None,
            workflow_records: Vec::new(),
            workflow_result: None,
            state_prepared: false,
            root_reply: None,
            idle_seconds: 0,
            idle_start: None,
            idle_frames: None,
            idle_wake: Arc::default(),
            idle_focus_start: None,
            idle_lost_focus: false,
        }
    }
}

struct ThumbnailEntry {
    path: PathBuf,
    texture: Option<egui::TextureHandle>,
    used: u64,
    retry_attempts: u8,
    retry_after: Option<Instant>,
}

pub struct ImageApp {
    #[cfg(windows)]
    shell_settings: shell_ui::Settings,
    #[cfg(windows)]
    probe: Option<probe_ui::Probe>,
    brand_texture: egui::TextureHandle,
    loader: Loader,
    browse: browse_ui::BrowseState,
    animation_worker: AnimationWorker,
    playback: Option<Playback>,
    extract_dialog: bool,
    generation: u64,
    load_cancel: Cancellation,
    loading: bool,
    load_started: Option<Instant>,
    loaded: Option<LoadedImage>,
    pixels: Option<Arc<light_image_tool::memory::Pixels>>,
    tiles: Vec<Tile>,
    /// Pyramid level the current tiles were cut from; 0 is full resolution.
    display_level: u32,
    levels: display_ui::LevelRequests,
    canvas_unavailable: bool,
    retired_texture_reservations: Vec<(u64, Arc<light_image_tool::memory::Reservation>)>,
    retired_displays: Vec<(u64, Arc<light_image_tool::memory::PreparedDisplay>)>,
    undo: Vec<Arc<light_image_tool::memory::Pixels>>,
    history_labels: Vec<(
        std::sync::Weak<light_image_tool::memory::Pixels>,
        &'static str,
    )>,
    edit_label: &'static str,
    redo: Vec<Arc<light_image_tool::memory::Pixels>>,
    inspector: inspector_ui::Inspector,
    reader: recognition_ui::Reader,
    detail: detail_ui::Detail,
    screen_preview: screen_ui::Screen,
    strip: Option<strip_ui::Strip>,
    tabs: tab_ui::Tabs,
    library: library_ui::Library,
    desk: Option<desk_ui::Desk>,
    text_index: Arc<light_image_tool::recognition::index::Book>,
    opening_hit: Option<(u64, String, String)>,
    opening_pair: Option<(u64, comparison_ui::PinnedImage)>,
    read_startup: bool,
    comparison: comparison_ui::Comparison,
    reference_on_top: bool,
    stickers: stickers_ui::Stickers,
    #[cfg(windows)]
    capture: capture_ui::Capture,
    edited: bool,
    source: DocumentSource,
    temporary_original: Option<Arc<light_image_tool::memory::Pixels>>,
    temporary_color_status: String,
    temporary_color_managed: bool,
    exported_pixels: Option<std::sync::Weak<light_image_tool::memory::Pixels>>,
    pending_intent: Option<PendingIntent>,
    pending_export: bool,
    pending_focus: bool,
    close_approved: bool,
    shutting_down: bool,
    siblings: Vec<PathBuf>,
    ai: light_image_tool::ai::Controller,
    ai_view: ai_ui::AiView,
    directory_worker: BrowserWorker<DirectoryListing>,
    directory_generation: u64,
    directory_path: Option<PathBuf>,
    directory_scanning: bool,
    directory_warning: Option<String>,
    requested_path: Option<PathBuf>,
    thumbnail_worker: BrowserWorker<image::RgbaImage>,
    thumbnail_sequence: u64,
    thumbnail_busy: Option<(u64, PathBuf)>,
    thumbnail_cache: Vec<ThumbnailEntry>,
    locate_current: bool,
    list_viewport_rect: Option<Rect>,
    selected_list_row_rect: Option<Rect>,
    preferences: Preferences,
    updater: light_image_tool::updater::client::Client,
    model_updater: light_image_tool::updater::model_client::ModelClient,
    update_health_sent: bool,
    update_health_probe: Option<light_image_tool::updater::launch::HealthProbe>,
    update_normal_exit: bool,
    update_modal_open: bool,
    update_shutdown_observed: bool,
    settings_path: Option<PathBuf>,
    settings_warning: Option<String>,
    position: usize,
    zoom: f32,
    fit: bool,
    long_image: bool,
    fit_width: bool,
    long_scroll: f32,
    long_to_bottom: bool,
    canvas_viewport: Option<Rect>,
    fullscreen_activity: f64,
    toolbar_hidden: bool,
    pan: Vec2,
    editing: bool,
    info_open: bool,
    fullscreen: bool,
    more_open: bool,
    restore_more_focus: bool,
    more_trigger_release_blocked: bool,
    more_button_rect: Option<Rect>,
    toolbar_layout: Option<ToolbarLayout>,
    menu_rect: Option<Rect>,
    #[cfg(test)]
    menu_list_rect: Option<Rect>,
    #[cfg(test)]
    menu_edit_rect: Option<Rect>,
    #[cfg(test)]
    sticker_button_rect: Option<Rect>,
    #[cfg(test)]
    title_name_rect: Option<Rect>,
    rename: rename_ui::RenameState,
    batch: Option<batch_ui::BatchDialog>,
    current_has_alpha: bool,
    preview_key: Option<export_ui::PreviewKey>,
    export_draft: export_ui::Draft,
    preview_task: Option<PreviewTask>,
    preview_texture: Option<egui::TextureHandle>,
    preview_reservation: Option<light_image_tool::memory::Reservation>,
    crop: [u32; 4],
    crop_selecting: bool,
    crop_anchor: Option<[f64; 2]>,
    canvas_image_rect: Option<Rect>,
    #[cfg(test)]
    crop_apply_rect: Option<Rect>,
    resize: [u32; 2],
    keep_ratio: bool,
    resize_text: bool,
    resize_tool: bool,
    marks: annotation_ui::Tools,
    format: ExportFormat,
    quality: u8,
    matte: [u8; 3],
    export_dialog: bool,
    export_generation: Option<u64>,
    export_name: String,
    commands: commands_ui::Commands,
    settings_page: Option<settings_ui::Page>,
    path_dialog: bool,
    open_path: String,
    status: String,
    notice_until: Option<Instant>,
    error: Option<String>,
    work: Option<Work>,
    evidence: Option<EvidenceReport>,
    evidence_task: Option<ProvenanceTask>,
    evidence_attempted: bool,
    evidence_stage: EvidenceStage,
    evidence_cache: EvidenceCache,
    adapter: String,
    start: Instant,
    frames: u64,
    smoke: Option<Smoke>,
    _browser_reservation: light_image_tool::memory::Reservation,
    _ui_reservation: light_image_tool::memory::Reservation,
}

pub fn configure(ctx: &egui::Context) {
    let candidates = if cfg!(windows) {
        vec![
            "C:\\Windows\\Fonts\\msyh.ttc",
            "C:\\Windows\\Fonts\\simhei.ttf",
        ]
    } else {
        vec!["/System/Library/Fonts/PingFang.ttc"]
    };
    configure_with_font_candidates(ctx, &candidates);
}
fn configure_with_font_candidates(ctx: &egui::Context, candidates: &[&str]) -> Option<String> {
    let mut fonts = egui::FontDefinitions::default();
    let mut selected = None;
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert(
                "cjk-system".into(),
                Arc::new(app_theme::system_face(path, bytes)),
            );
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts
                    .families
                    .entry(family)
                    .or_default()
                    .push("cjk-system".into());
            }
            log::info!("CJK font loaded from {path}");
            selected = Some(path.to_string());
            break;
        }
    }
    app_theme::configure_type(ctx, &mut fonts, selected.as_deref());
    ctx.set_fonts(fonts);
    app_theme::configure(ctx);
    selected
}

impl ImageApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        initial: Option<PathBuf>,
        smoke: Option<Smoke>,
    ) -> Self {
        if cfg!(windows) && smoke.as_ref().is_some_and(|s| s.cjk_fallback) {
            let missing = "C:\\Windows\\Fonts\\__light_image_qa_missing__.ttf";
            let selected = configure_with_font_candidates(
                &cc.egui_ctx,
                &[missing, "C:\\Windows\\Fonts\\simhei.ttf"],
            );
            let report = serde_json::json!({"controlled_primary_unavailable":!std::path::Path::new(missing).exists(),"selected_font":selected,"native_input_tested":false,"all_cjk_fonts_absent_tested":false});
            let _ = std::fs::write(
                smoke.as_ref().unwrap().directory.join("font-fallback.json"),
                serde_json::to_vec_pretty(&report).unwrap_or_default(),
            );
        } else {
            configure(&cc.egui_ctx);
        }
        if let Some(smoke) = &smoke {
            cc.egui_ctx.set_zoom_factor(smoke.scale);
        }
        let adapter = cc
            .wgpu_render_state
            .as_ref()
            .map(|r| {
                let info = r.adapter.get_info();
                format!("{} / {:?}", info.name, info.backend)
            })
            .unwrap_or_else(|| "GPU 未初始化".into());
        log::info!("render adapter: {adapter}");
        if let Some(smoke) = &smoke
            && smoke.destroy_device
            && let Some(state) = &cc.wgpu_render_state
        {
            let directory = smoke.directory.clone();
            let wake = cc.egui_ctx.clone();
            state.device.set_device_lost_callback(move |reason,message| {
                let report = serde_json::json!({"callback_observed":true,"reason":format!("{reason:?}"),"message":message,"controlled_logical_device_destroy":true,"real_driver_loss_tested":false});
                if let Err(error) = std::fs::write(directory.join("gpu-loss.json"),serde_json::to_vec_pretty(&report).unwrap_or_default()) {log::error!("GPU diagnostic write failed: {error}");}
                log::error!("controlled GPU device callback: {reason:?}");
                wake.request_repaint();
            });
        }
        let persistent = smoke.is_none();
        let mut app = Self::from_context(cc.egui_ctx.clone(), adapter, initial, smoke);
        app.update_shutdown_observed =
            light_image_tool::updater::platform::install_shutdown_observer(cc).is_ok();
        if persistent {
            app.settings_path = settings::user_settings_path();
            app.commands.load(app.settings_path.as_deref());
            #[cfg(windows)]
            {
                app.capture.initialize(
                    &cc.egui_ctx,
                    app.settings_path.as_deref(),
                    &app.commands.bindings,
                );
                if let Some(error) = app.capture.registration_error() {
                    let fallback = app
                        .commands
                        .bindings
                        .named(settings::bindings::Action::Capture, "窗口内截图");
                    app.toast(&cc.egui_ctx, format!("{error}  ·  {fallback}"));
                }
                app.stickers.auto_read = app.capture.auto_read();
            }
            app.updater = light_image_tool::updater::client::Client::load(
                light_image_tool::updater::launch::state_directory()
                    .and_then(|p| p.parent().map(|d| d.join("update-settings.json"))),
            );
            app.ai = light_image_tool::ai::Controller::new(
                app.settings_path
                    .as_ref()
                    .map(|path| path.with_file_name("ai-records.sqlite")),
            );
            app.ai_sync_scope();
            app.load_session_preferences();
            cc.egui_ctx
                .set_zoom_factor(app.browse.options.ui_percent as f32 / 100.);
        }
        cc.egui_ctx
            .set_theme(app_theme::preference(app.preferences.appearance));
        app
    }
    fn cancel_background(&mut self) {
        if let Some(playback) = &self.playback {
            playback.cancel.cancel();
        }
        self.animation_worker.stop();
        self.directory_worker.cancel();
        self.thumbnail_worker.cancel();
        self.levels.reset();
        self.load_cancel.cancel();
        if let Some(work) = &self.work {
            work.cancel.cancel();
        }
        if let Some(task) = &self.evidence_task {
            task.cancel.cancel();
        }
        if let Some(task) = &self.preview_task {
            task.cancel.cancel();
        }
    }
    fn shutdown_background(&mut self) {
        if self.shutting_down {
            return;
        }
        self.shutting_down = true;
        self.clear_detail();
        #[cfg(windows)]
        {
            self.capture = Default::default();
        }
        self.rename.shutdown();
        drop(self.batch.take());
        let started = Instant::now();
        log::info!("shutdown: admission stopped; cancellation begins");
        self.cancel_background();
        drop(self.work.take());
        log::info!(
            "shutdown: edit/export owners joined; elapsed_ms={}",
            started.elapsed().as_millis()
        );
        self.export_draft.shutdown();
        drop(self.preview_task.take());
        drop(self.evidence_task.take());
        log::info!(
            "shutdown: preview/provenance owners joined; elapsed_ms={}",
            started.elapsed().as_millis()
        );
        self.animation_worker.shutdown();
        self.playback = None;
        log::info!(
            "shutdown: animation joined; elapsed_ms={}",
            started.elapsed().as_millis()
        );
        self.browse.maintenance.shutdown();
        self.loader.shutdown();
        self.levels.worker.shutdown();
        self.directory_worker.shutdown();
        self.thumbnail_worker.shutdown();
        self.ai.shutdown();
        self.reader.close();
        self.inspector.shutdown();
        self.comparison.clear();
        self.stickers.shutdown();
        log::info!(
            "shutdown: loader/browser joined; elapsed_ms={}",
            started.elapsed().as_millis()
        );
        self.tiles.clear();
        self.thumbnail_cache.clear();
        self.preview_texture = None;
        log::info!(
            "shutdown: app textures released to renderer; GPU teardown follows outside app; elapsed_ms={}",
            started.elapsed().as_millis()
        );
    }
    fn from_context(
        ctx: egui::Context,
        adapter: String,
        initial: Option<PathBuf>,
        smoke: Option<Smoke>,
    ) -> Self {
        let mut app = Self {
            #[cfg(windows)]
            shell_settings: shell_ui::Settings::default(),
            #[cfg(windows)]
            probe: None,
            brand_texture: viewer_ui::load_brand_texture(&ctx),
            loader: Loader::new(ctx.clone()),
            browse: browse_ui::BrowseState::new(ctx.clone()),
            animation_worker: AnimationWorker::new(ctx.clone()),
            playback: None,
            extract_dialog: false,
            generation: 0,
            load_cancel: Cancellation::default(),
            loading: false,
            load_started: None,
            loaded: None,
            pixels: None,
            tiles: Vec::new(),
            display_level: 0,
            levels: display_ui::LevelRequests::new(ctx.clone()),
            canvas_unavailable: false,
            retired_texture_reservations: Vec::new(),
            retired_displays: Vec::new(),
            undo: Vec::new(),
            history_labels: Vec::new(),
            edit_label: "编辑",
            redo: Vec::new(),
            inspector: inspector_ui::Inspector::default(),
            reader: recognition_ui::Reader::default(),
            detail: Default::default(),
            screen_preview: Default::default(),
            strip: None,
            tabs: Default::default(),
            library: Default::default(),
            desk: None,
            text_index: Arc::default(),
            opening_hit: None,
            opening_pair: None,
            read_startup: false,
            comparison: comparison_ui::Comparison::default(),
            reference_on_top: false,
            stickers: stickers_ui::Stickers::new(ctx.clone()),
            #[cfg(windows)]
            capture: Default::default(),
            edited: false,
            source: DocumentSource::File,
            temporary_original: None,
            temporary_color_status: String::new(),
            temporary_color_managed: true,
            exported_pixels: None,
            pending_intent: None,
            pending_export: false,
            pending_focus: false,
            close_approved: false,
            shutting_down: false,
            siblings: Vec::new(),
            ai: light_image_tool::ai::Controller::new(None),
            ai_view: ai_ui::AiView::default(),
            directory_worker: BrowserWorker::new("directory-scanner", ctx.clone(), browsing::scan),
            directory_generation: 0,
            directory_path: None,
            directory_scanning: false,
            directory_warning: None,
            requested_path: None,
            thumbnail_worker: BrowserWorker::new(
                "thumbnail-loader",
                ctx.clone(),
                browsing::thumbnail,
            ),
            thumbnail_sequence: 0,
            thumbnail_busy: None,
            thumbnail_cache: Vec::new(),
            locate_current: true,
            list_viewport_rect: None,
            selected_list_row_rect: None,
            preferences: Preferences::default(),
            updater: light_image_tool::updater::client::Client::default(),
            model_updater: light_image_tool::updater::model_client::ModelClient::default(),
            update_health_sent: false,
            update_health_probe: None,
            update_normal_exit: false,
            update_modal_open: false,
            update_shutdown_observed: false,
            settings_path: None,
            settings_warning: None,
            position: 0,
            zoom: 1.0,
            fit: true,
            long_image: false,
            fit_width: false,
            long_scroll: 0.0,
            long_to_bottom: false,
            canvas_viewport: None,
            fullscreen_activity: 0.0,
            toolbar_hidden: false,
            pan: Vec2::ZERO,
            editing: false,
            info_open: false,
            fullscreen: false,
            more_open: false,
            restore_more_focus: false,
            more_trigger_release_blocked: false,
            more_button_rect: None,
            toolbar_layout: None,
            menu_rect: None,
            #[cfg(test)]
            menu_list_rect: None,
            #[cfg(test)]
            menu_edit_rect: None,
            #[cfg(test)]
            sticker_button_rect: None,
            #[cfg(test)]
            title_name_rect: None,
            rename: rename_ui::RenameState::default(),
            batch: None,
            current_has_alpha: false,
            preview_key: None,
            export_draft: export_ui::Draft::default(),
            preview_task: None,
            preview_texture: None,
            preview_reservation: None,
            crop: [0, 0, 1, 1],
            crop_selecting: false,
            crop_anchor: None,
            canvas_image_rect: None,
            #[cfg(test)]
            crop_apply_rect: None,
            resize: [1, 1],
            keep_ratio: true,
            resize_text: false,
            resize_tool: false,
            marks: annotation_ui::Tools::default(),
            format: ExportFormat::Png,
            quality: 92,
            matte: [255; 3],
            export_dialog: false,
            export_generation: None,
            export_name: String::new(),
            commands: Default::default(),
            settings_page: None,
            path_dialog: false,
            open_path: String::new(),
            status: "本地处理 · 不上传图片".into(),
            notice_until: None,
            error: None,
            work: None,
            evidence: None,
            evidence_task: None,
            evidence_attempted: false,
            evidence_stage: EvidenceStage::NotStarted,
            evidence_cache: EvidenceCache::default(),
            adapter,
            start: Instant::now(),
            frames: 0,
            smoke,
            _browser_reservation: light_image_tool::memory::reserve(16 * 1024 * 1024)
                .expect("bounded browser allocation budget"),
            _ui_reservation: light_image_tool::memory::reserve(64 * 1024 * 1024)
                .expect("UI initial allocation budget"),
        };
        if let Some(smoke) = &app.smoke {
            if let Some(background) = smoke.background {
                app.preferences.background = background;
            }
            if let Some(appearance) = smoke.appearance {
                app.preferences.appearance = appearance;
            }
            app.preferences.list_visible = !smoke.hide_list;
            app.more_open = smoke.show_more;
        }
        if app.smoke.as_ref().is_some_and(|s| s.show_info) {
            app.info_open = true;
        }
        if app.smoke.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        if let Some(path) = initial {
            if let Some(index) = app.smoke.as_ref().and_then(|smoke| smoke.icon_entry) {
                app.open_with_icon_entry(path, Some(index));
            } else if let Some(index) = app.smoke.as_ref().and_then(|smoke| smoke.tiff_page) {
                app.open_with_image_request(path, Some(ImageLoad::TiffPage(index)));
            } else {
                app.open(path);
            }
        }
        app
    }

    fn unsaved(&self) -> bool {
        self.edited
            && !self
                .exported_pixels
                .as_ref()
                .zip(self.pixels.as_ref())
                .is_some_and(|(saved, current)| saved.ptr_eq(&Arc::downgrade(current)))
    }
    fn original_pixels(&self) -> Option<Arc<light_image_tool::memory::Pixels>> {
        self.temporary_original
            .clone()
            .or_else(|| self.loaded.as_ref().map(|l| l.pixels.clone()))
    }
    fn load_feedback(&self, now: Instant) -> Option<String> {
        if !self.loading
            || self.load_started.is_none_or(|started| {
                now.saturating_duration_since(started) < std::time::Duration::from_millis(200)
            })
        {
            return None;
        }
        Some(if self.pixels.is_some() {
            format!("画面仍是上一张 · {}", self.status)
        } else {
            self.status.clone()
        })
    }
    fn unsaved_dialog(&mut self, ctx: &egui::Context) {
        if self.pending_intent.is_none() || self.pending_export {
            return;
        }
        use dialog_ui::{Dialog, Tone, action};
        let mut choice = 0;
        let outcome = Dialog::new("unsaved-image", Icon::Export, "要保留这次编辑吗？", 464.).show(
            ctx,
            |ui, layout| {
                layout.body(ui, "unsaved-body", |ui| {
                    ui.label("可以先导出副本，再继续操作。");
                    dialog_ui::note(ui, "放弃后无法恢复这次编辑。原图保持不变。");
                });
                layout.footer(ui);
                dialog_ui::right(ui, |ui| {
                    if action(ui, Tone::Primary, "导出副本", self.work.is_none()).clicked() {
                        choice = 1;
                    }
                    let cancel = action(ui, Tone::Secondary, "取消", true);
                    if self.pending_focus {
                        self.pending_focus = false;
                        cancel.request_focus();
                    }
                    if cancel.clicked() {
                        choice = 3;
                    }
                    let p = app_theme::palette(ctx);
                    let discard = ui.add_enabled(
                        self.work.is_none(),
                        egui::Button::new(egui::RichText::new("放弃更改").color(p.error))
                            .frame(false),
                    );
                    if discard.clicked() {
                        choice = 2;
                    }
                });
            },
        );
        if outcome.dismissed {
            choice = 3;
        }
        self.resolve_pending_choice(choice, ctx);
    }
    fn resolve_pending_choice(&mut self, choice: u8, ctx: &egui::Context) {
        let closed_focus = (matches!(choice, 2 | 3) && self.pending_intent.is_some())
            .then(|| ctx.memory(|memory| memory.focused()))
            .flatten();
        match choice {
            1 => {
                self.pending_export = true;
                if !self.export_dialog {
                    self.begin_export();
                }
                if !self.export_dialog {
                    self.pending_export = false;
                    self.pending_intent = None;
                }
            }
            2 => {
                if let Some(intent) = self.pending_intent.take() {
                    self.perform_intent(intent, ctx);
                }
            }
            3 => self.pending_intent = None,
            _ => {}
        }
        if let Some(focused) = closed_focus {
            // A closed confirmation button must not consume the next viewer shortcut.
            ctx.memory_mut(|memory| memory.surrender_focus(focused));
            ctx.request_repaint();
        }
    }
    fn open_dialog(&mut self) {
        if self.document_blocked() {
            return;
        }
        if let Some(path) = rfd::FileDialog::new()
            .set_title("gloamere-image · 打开图片")
            .add_filter("图片 / RAW 内嵌预览 / PDF", browsing::EXTENSIONS)
            .pick_file()
        {
            self.open(path);
        }
    }
    fn close_export(&mut self) {
        self.export_dialog = false;
        self.export_generation = None;
        self.export_draft.cancel();
        self.preview_key = None;
        self.preview_texture = None;
        self.preview_reservation = None;
        if let Some(task) = &self.preview_task {
            task.cancel.cancel();
        }
    }
    fn resident_estimate(&self) -> u64 {
        let mut unique: Vec<&Arc<light_image_tool::memory::Pixels>> = Vec::new();
        for pixels in self
            .loaded
            .as_ref()
            .map(|l| &l.pixels)
            .into_iter()
            .chain(self.pixels.iter())
            .chain(self.temporary_original.iter())
            .chain(self.undo.iter())
            .chain(self.redo.iter())
            .chain(self.comparison.pinned.as_ref().map(|p| &p.pixels))
        {
            if !unique.iter().any(|p| Arc::ptr_eq(p, pixels)) {
                unique.push(pixels);
            }
        }
        let images: u64 = unique.iter().map(|p| p.as_raw().len() as u64).sum();
        let mut texture_ids = std::collections::HashSet::new();
        let textures: u64 = self
            .tiles
            .iter()
            .chain(self.comparison.pinned.iter().flat_map(|p| &p.tiles))
            .chain(self.stickers.tiles())
            .filter(|tile| texture_ids.insert(tile.texture.id()))
            .map(|t| u64::from(t.w) * u64::from(t.h) * 8)
            .sum();
        images
            + textures
            + 64 * 1024 * 1024
            + self._browser_reservation.bytes()
            + self.stickers.window_bytes()
    }
    fn evict_history(&mut self, extra: u64) {
        self.evict_edit_history(extra);
    }
    fn memory_breakdown(&self) -> serde_json::Value {
        let original = self.loaded.as_ref().map_or(0, |l| l.pixels.as_raw().len());
        let current = self.pixels.as_ref().map_or(0, |p| p.as_raw().len());
        let shared = self
            .loaded
            .as_ref()
            .zip(self.pixels.as_ref())
            .is_some_and(|(l, p)| Arc::ptr_eq(&l.pixels, p));
        let texture_bytes: u64 = self
            .tiles
            .iter()
            .map(|t| u64::from(t.w) * u64::from(t.h) * 4)
            .sum();
        serde_json::json!({
            "original_rgba_bytes": original,
            "current_rgba_bytes": current,
            "original_and_current_share_one_allocation": shared,
            "history_entries": self.undo.len(),
            "redo_entries": self.redo.len(),
            "stickers": self.stickers.diagnostics(),
            "edit_history_with_display_bytes": self.edit_history_bytes(),
            "pinned_reference_rgba_bytes": self.comparison.pinned.as_ref().map_or(0, |p| p.pixels.as_raw().len()),
            "pinned_reference_texture_bytes": self.comparison.pinned.as_ref().map_or(0, |p| p.tiles.iter().filter(|t| !self.tiles.iter().any(|current| current.texture.id() == t.texture.id())).map(|t| u64::from(t.w) * u64::from(t.h) * 4).sum::<u64>()),
            "history_referenced_bytes_not_deduplicated": self.undo.iter().map(|p| p.as_raw().len()).sum::<usize>(),
            "texture_cpu_colorimage_estimate_bytes": texture_bytes,
            "texture_gpu_estimate_bytes": texture_bytes,
            "ui_fixed_reservation_bytes": 64 * 1024 * 1024,
            "browser_fixed_reservation_bytes": self._browser_reservation.bytes(),
            "thumbnail_cpu_gpu_estimate_bytes": self.thumbnail_cache.iter().filter_map(|entry| entry.texture.as_ref()).map(|texture| texture.size()[0] as u64 * texture.size()[1] as u64 * 8).sum::<u64>(),
            "preview_reservation_bytes": self.preview_reservation.as_ref().map_or(0, |r| r.bytes()),
            "texture_handoff_reservations_bytes": self.retired_texture_reservations.iter().map(|(_, r)| r.bytes()).sum::<u64>(),
            "total_resident_logical_estimate_bytes": self.resident_estimate(),
            "owned_total_bytes": light_image_tool::memory::in_use(),
            "owned_peak_bytes": light_image_tool::memory::peak(),
            "driver_allocator_and_delayed_resource_release": "not measured separately; logical estimates are not process memory limits"
        })
    }
    fn navigate(&mut self, step: isize) {
        if let Some(next) = self.ai_navigation_target(step) {
            self.select_image(next);
        }
    }
    fn select_image(&mut self, position: usize) {
        if self.document_blocked() {
            return;
        }
        if let Some(path) = self.siblings.get(position).cloned() {
            if self.requested_path.as_ref() == Some(&path)
                && (self.loading
                    || self.error.is_none()
                        && self.loaded.as_ref().is_some_and(|image| image.path == path))
            {
                return;
            }
            self.open(path);
        }
    }
    fn save_preferences(&mut self) {
        if let Some(path) = &self.settings_path {
            self.settings_warning = settings::save(path, &self.preferences)
                .err()
                .map(|error| format!("设置未保存，本次仍可使用：{error}"));
        }
    }
    fn set_appearance(&mut self, ctx: &egui::Context, appearance: Appearance) {
        if self.preferences.appearance == appearance {
            return;
        }
        self.preferences.appearance = appearance;
        ctx.set_theme(app_theme::preference(appearance));
        self.save_preferences();
        ctx.request_repaint();
    }
    fn canvas_colors(
        &self,
        ctx: &egui::Context,
    ) -> (settings::Rgb, Option<settings::CheckerColors>) {
        if self.preferences.background == CanvasBackground::Automatic {
            let color = app_theme::palette(ctx).canvas;
            ([color.r(), color.g(), color.b()], None)
        } else {
            self.preferences.background.colors()
        }
    }
    fn load_session_preferences(&mut self) {
        if let Some(path) = &self.settings_path {
            match settings::ViewerOptions::load(&path.with_file_name("viewer.json")) {
                Ok(options) => self.browse.options = options,
                Err(ToolError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => self.settings_warning = Some(error.to_string()),
            }
            match settings::load(path) {
                Ok(preferences) => self.preferences = preferences,
                Err(ToolError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => self.settings_warning = Some(error.to_string()),
            }
        }
        // Each launch starts with the picture in focus, including older saved layouts.
        self.preferences.list_visible = false;
    }
    fn dimensions(&self) -> [u32; 2] {
        self.pixels
            .as_ref()
            .map(|p| [p.width(), p.height()])
            .unwrap_or([1, 1])
    }
    fn undo_edit(&mut self, ctx: &egui::Context) {
        self.undo_image_edit(ctx);
    }
    fn refresh_texture(&mut self, ctx: &egui::Context) {
        self.crop_selecting = false;
        self.crop_anchor = None;
        self.close_export();
        self.levels.reset();
        if let Some(image) = self.pixels.clone() {
            if let Err(error) = self.upload_pixels(&image, ctx, &Cancellation::default()) {
                // Edits have already changed document identity; never label old pixels as the edit.
                self.canvas_unavailable = true;
                self.retire_tiles();
                self.error = Some(error.to_string());
            }
        } else {
            self.retire_tiles();
        }
    }
    fn retire_tiles(&mut self) {
        self.screen_preview.clear();
        for tile in self.tiles.drain(..) {
            self.retired_texture_reservations
                .push((self.frames + 2, tile._reservation));
            self.retired_displays.push((self.frames + 2, tile._display));
        }
    }
    fn create_sticker(&mut self, ctx: &egui::Context) {
        if !self.canvas_actions_ready() || self.tiles.is_empty() {
            return;
        }
        // A sticker is an independent window that pans on its own, so it must capture
        // full resolution: a level chosen for this window's zoom would visibly blur
        // as soon as the sticker is zoomed in.
        if !self.ensure_full_resolution(ctx) {
            return;
        }
        let Some(pixels) = self.pixels.clone() else {
            return;
        };
        self.status = match self.stickers.push(
            self.document_name(),
            pixels,
            self.tiles.clone(),
            self.preferences.background,
        ) {
            Ok(()) => "已创建独立贴图；主窗口可继续切图".into(),
            Err(error) => {
                let message = error.to_string();
                if self.smoke.is_some() {
                    self.error = Some(message.clone());
                }
                message
            }
        };
        self.notice_until = Some(Instant::now() + std::time::Duration::from_secs(5));
        ctx.request_repaint();
    }
    fn poll(&mut self, ctx: &egui::Context) {
        self.poll_rename(ctx);
        self.poll_library(ctx);
        self.inspector.set_alpha_available(
            !self.comparison.active()
                && !self.marks.enabled
                && self.playback.is_none()
                && !self.loading
                && self.work.is_none(),
        );
        self.inspector.poll(ctx, self.pixels.as_ref(), self.frames);
        self.ai_poll(ctx);
        self.poll_animation(ctx);
        self.poll_browser(ctx);
        self.poll_preview(ctx);
        let evidence_result = self.evidence_task.as_ref().map(|t| t.receiver.try_recv());
        if let Some(Err(mpsc::TryRecvError::Disconnected)) = &evidence_result {
            let task = self.evidence_task.take().unwrap();
            if task.generation == self.generation {
                self.evidence_stage = EvidenceStage::Failed;
                self.evidence = Some(EvidenceReport::incomplete(
                    self.loaded
                        .as_ref()
                        .map(|l| l.source_sha256.clone())
                        .unwrap_or_default(),
                    "来源后台意外退出，可重新核验",
                ));
            }
        }
        if let Some(Ok(result)) = evidence_result {
            let task = self.evidence_task.take().unwrap();
            if task.generation == self.generation {
                let result = if task.cancel.check().is_err() {
                    Err(ToolError::Cancelled)
                } else {
                    result
                };
                let hash = self
                    .loaded
                    .as_ref()
                    .map(|i| i.source_sha256.clone())
                    .unwrap_or_default();
                let report = match result {
                    Ok(r) => {
                        self.evidence_stage = EvidenceStage::Complete;
                        r
                    }
                    Err(e) => {
                        self.evidence_stage = if matches!(e, ToolError::Cancelled) {
                            EvidenceStage::Cancelled
                        } else {
                            EvidenceStage::Failed
                        };
                        EvidenceReport::incomplete(hash, e.to_string())
                    }
                };
                if matches!(
                    report.state,
                    EvidenceState::Signed | EvidenceState::NoCredential
                ) {
                    self.evidence_cache.insert(report.clone());
                }
                self.evidence = Some(report);
            }
        }
        if let Some(response) = self.loader.take_result() {
            self.apply_load_response(response, ctx);
        }
        if self.loading && !self.loader.is_busy() {
            self.loading = false;
            self.opening_pair = None;
            self.load_started = None;
            if self.load_cancel.check().is_err() {
                self.restore_browser_selection();
                self.status = "已取消打开".into();
            }
        }
        if self.thumbnail_busy.is_some() && !self.thumbnail_worker.is_busy() {
            self.thumbnail_busy = None;
        }
        if self.directory_scanning && !self.directory_worker.is_busy() {
            self.directory_scanning = false;
        }
        let done = self.work.as_ref().map(|w| w.receiver.try_recv());
        if let Some(Err(mpsc::TryRecvError::Disconnected)) = &done {
            self.work = None;
            self.pending_intent = None;
            self.pending_export = false;
            self.error = Some("后台操作意外退出；可以重新打开、编辑或导出".into());
            self.status = "操作已结束，原图未修改".into();
            return;
        }
        let done = done.and_then(|r| r.ok());
        if let Some(result) = done {
            let work = self.work.take().unwrap();
            if work.generation != self.generation {
                return;
            }
            if matches!(
                &result,
                WorkResult::Edited(_) | WorkResult::ClipboardRead(_)
            ) && work.cancel.check().is_err()
            {
                self.status = "操作已取消".into();
                return;
            }
            match result {
                WorkResult::Edited(Ok(image)) => {
                    if let Err(e) = self.commit_pixels(Arc::new(image), self.edit_label, ctx) {
                        self.error = Some(e.to_string());
                    }
                }
                WorkResult::Exported(Ok(path)) => {
                    self.exported_pixels = self.pixels.as_ref().map(Arc::downgrade);
                    self.status = format!("已导出新副本：{}", path.display());
                    self.notice_until = Some(Instant::now() + std::time::Duration::from_secs(6));
                    ctx.request_repaint_after(std::time::Duration::from_secs(6));
                    log::info!("export committed: {}", path.display());
                    if self.pending_export {
                        self.pending_export = false;
                        if let Some(intent) = self.pending_intent.take() {
                            self.perform_intent(intent, ctx);
                        }
                    }
                }
                WorkResult::ClipboardRead(Ok(input)) => match input {
                    light_image_tool::clipboard::ClipboardInput::Pixels(image) => {
                        self.set_temporary_image(image, ctx)
                    }
                    light_image_tool::clipboard::ClipboardInput::File(path) => self.open_now(path),
                },
                WorkResult::ClipboardCopied(Ok(message)) | WorkResult::FileLocated(Ok(message)) => {
                    self.status = message;
                    self.notice_until = Some(Instant::now() + std::time::Duration::from_secs(2));
                    ctx.request_repaint_after(std::time::Duration::from_secs(2));
                }
                WorkResult::Edited(Err(ToolError::Cancelled))
                | WorkResult::Exported(Err(ToolError::Cancelled))
                | WorkResult::ClipboardRead(Err(ToolError::Cancelled))
                | WorkResult::ClipboardCopied(Err(ToolError::Cancelled))
                | WorkResult::FileLocated(Err(ToolError::Cancelled)) => {
                    self.pending_intent = None;
                    self.pending_export = false;
                    self.status = "操作已取消".into()
                }
                WorkResult::Edited(Err(e))
                | WorkResult::Exported(Err(e))
                | WorkResult::ClipboardRead(Err(e))
                | WorkResult::ClipboardCopied(Err(e))
                | WorkResult::FileLocated(Err(e)) => {
                    self.pending_intent = None;
                    self.pending_export = false;
                    self.error = Some(e.to_string())
                }
            }
        }
    }
    fn apply_load_response(
        &mut self,
        response: light_image_tool::worker::LoadResponse,
        ctx: &egui::Context,
    ) {
        if response.generation != self.generation {
            return;
        }
        let reference = self
            .opening_pair
            .take()
            .filter(|(generation, _)| *generation == self.generation)
            .map(|(_, pinned)| pinned);
        self.loading = false;
        self.load_started = None;
        let result = if self.load_cancel.check().is_err() {
            Err(ToolError::Cancelled)
        } else {
            response.result
        };
        match result {
            Ok(image) => {
                if reference.is_some() && image.animation.is_some() {
                    self.restore_browser_selection();
                    self.error = Some("请先将动图导出为静态帧再对比".into());
                    return;
                }
                if let Err(error) =
                    self.upload_pixels(&image.pixels, ctx, &self.load_cancel.clone())
                {
                    self.error = Some(error.to_string());
                    self.status = if self.loaded.is_some() {
                        "新图片尚未完成显示准备；上一张图片仍可查看"
                    } else {
                        "图片显示准备失败；可重新打开"
                    }
                    .into();
                    return;
                }
                if image.animation.is_some() {
                    self.close_comparison();
                } else if let Some(pinned) = reference {
                    self.close_comparison();
                    self.comparison.pinned = Some(pinned);
                }
                if !self.siblings.contains(&image.path) {
                    // A failed/limited scan must still allow the explicitly opened image.
                    if self.siblings.len() >= browsing::MAX_DIRECTORY_IMAGES {
                        self.siblings.pop();
                    }
                    self.siblings.push(image.path.clone());
                }
                self.position = self
                    .siblings
                    .iter()
                    .position(|p| p == &image.path)
                    .unwrap_or(0);
                self.status = format!("已打开 · {} ms · 原图只读", image.load_ms);
                ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
                    "gloamere-image · {}",
                    image.path.file_name().unwrap_or_default().to_string_lossy()
                )));
                self.pixels = Some(image.pixels.clone());
                self.evidence = self.evidence_cache.get(&image.source_sha256);
                self.evidence_attempted = self.evidence.is_some();
                self.evidence_stage = if self.evidence.is_some() {
                    EvidenceStage::Complete
                } else {
                    EvidenceStage::NotStarted
                };
                self.playback = image.animation.clone().map(Playback::new);
                self.loaded = Some(image);
                self.source = DocumentSource::File;
                self.record_file(ctx);
                self.temporary_original = None;
                self.exported_pixels = None;
                self.clear_edit_history();
                self.edited = false;
                self.long_image = false;
                self.fit_width = false;
                self.long_scroll = 0.0;
                self.fit = true;
                self.pan = Vec2::ZERO;
                let [w, h] = self.dimensions();
                self.crop = [0, 0, w, h];
                self.resize = [w, h];
                self.commit_tab();
            }
            Err(ToolError::Cancelled) => {
                self.restore_browser_selection();
                self.status = "已取消打开".into();
            }
            Err(e) => {
                // Retain the attempted row after failure so Next can move beyond a bad file.
                self.error = Some(e.to_string());
                self.status = if self.loaded.is_some() {
                    "打开失败；上一张图片仍可查看"
                } else {
                    "打开失败；请选择另一张 JPEG / PNG / APNG / GIF / WebP / BMP / ICO / TIFF 图片"
                }
                .into();
            }
        }
    }
    fn start_edit(&mut self, op: EditOp, _ctx: &egui::Context) {
        if self.document_blocked() {
            return;
        }
        if self.playback.is_some() {
            self.extract_dialog = true;
            return;
        }
        if self.work.is_some() || self.loading {
            return;
        }
        let Some(pixels) = self.pixels.clone() else {
            return;
        };
        self.close_export();
        self.loader.clear_cache();
        self.edit_label = match &op {
            EditOp::Rotate90 => "向右旋转",
            EditOp::Rotate270 => "向左旋转",
            EditOp::FlipHorizontal => "水平翻转",
            EditOp::Crop { .. } => "裁剪",
            EditOp::Resize { .. } => "调整尺寸",
            EditOp::ResizeText { .. } => "缩小并增强文字",
            EditOp::Annotate(_) => "标注",
        };
        let extra = match edit::extra_bytes(&pixels, &op) {
            Ok(e) => e,
            Err(e) => {
                self.error = Some(e.to_string());
                return;
            }
        };
        let (output_w, output_h) = match &op {
            EditOp::Crop { width, height, .. }
            | EditOp::Resize { width, height }
            | EditOp::ResizeText { width, height } => (*width, *height),
            EditOp::Rotate90 | EditOp::Rotate270 => (pixels.height(), pixels.width()),
            EditOp::FlipHorizontal | EditOp::Annotate(_) => pixels.dimensions(),
        };
        let display_peak = light_image_tool::memory::rgba_bytes(output_w, output_h) * 3
            + light_image_tool::memory::OVERHEAD;
        let backdrop = if matches!(op, EditOp::Annotate(_)) {
            self.marks.background(&pixels)
        } else {
            None
        };
        self.evict_history(extra.max(display_peak));
        let cancel = Cancellation::default();
        let token = cancel.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let thread = std::thread::spawn(move || {
            let result = protected(
                || {
                    let edited = edit::apply_over(
                        &pixels,
                        &op,
                        backdrop.as_deref().map(std::ops::Deref::deref),
                        &token,
                    )?;
                    edited.prepare_display(&token)?;
                    Ok(edited)
                },
                "编辑异常；原图未修改",
            );
            let _ = tx.send(WorkResult::Edited(result));
        });
        self.work = Some(Work {
            generation: self.generation,
            cancel,
            receiver: rx,
            export_thread: Some(thread),
        });
        self.status = "正在处理编辑副本…".into();
    }
    fn request_animation_frame(&mut self, restart: bool) {
        let Some(playback) = &mut self.playback else {
            return;
        };
        if playback.in_flight.is_some() || playback.ended {
            return;
        }
        playback.sequence = playback.sequence.wrapping_add(1);
        let id = playback.sequence;
        playback.in_flight = Some(id);
        self.animation_worker.request(AnimationRequest {
            generation: self.generation,
            request_id: id,
            source: playback.source.clone(),
            cancel: playback.cancel.clone(),
            restart,
        });
    }
    fn capture_running(&self) -> bool {
        #[cfg(windows)]
        {
            self.capture.busy()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
    fn capture_modal(&self) -> bool {
        #[cfg(windows)]
        {
            self.capture.modal()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
    fn dismiss_capture(&mut self) {
        #[cfg(windows)]
        self.capture.escape();
    }
    fn dialog_open(&self) -> bool {
        self.capture_running()
            || self.capture_modal()
            || self.document_blocked()
            || self.settings_page.is_some()
            || self.path_dialog
            || self.export_dialog
            || self.error.is_some()
            || self.pending_intent.is_some()
            || self.extract_dialog
            || self.ai_view.confirm.is_some()
    }
    fn fit_window(&mut self) {
        self.fit = true;
        self.fit_width = false;
        self.long_image = false;
        self.long_scroll = 0.0;
        self.pan = Vec2::ZERO;
    }
    fn enter_long_image(&mut self) {
        if self.pixels.is_none() {
            return;
        }
        self.long_image = true;
        self.fit_width = true;
        self.fit = false;
        self.long_scroll = 0.0;
        self.pan = Vec2::ZERO;
        self.status = "长图模式：滚轮纵向滚动，Ctrl+滚轮缩放；F 返回适应窗口".into();
        self.notice_until = Some(Instant::now() + std::time::Duration::from_secs(3));
    }
    fn actual_pixels(&mut self) {
        self.zoom_preset(self.detail_scale().unwrap_or(1.));
    }
    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.fullscreen = !self.fullscreen;
        self.fullscreen_activity = ctx.input(|i| i.time);
        self.toolbar_hidden = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
        if self.fullscreen {
            self.status = "全屏 · Esc 逐层返回；F11 退出全屏".into();
            self.notice_until = Some(Instant::now() + std::time::Duration::from_secs(2));
        }
    }
    fn document_name(&self) -> String {
        match &self.source {
            DocumentSource::File => self
                .loaded
                .as_ref()
                .map(|l| {
                    l.path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                })
                .unwrap_or_else(|| "未打开图片".into()),
            DocumentSource::Clipboard => "剪贴板图片".into(),
            DocumentSource::Generated(name) => name.clone(),
            DocumentSource::ExtractedFrame { name, frame } => {
                format!("{name} · 第 {frame} 帧 · 静态副本")
            }
        }
    }
    fn color_managed(&self) -> bool {
        self.loaded
            .as_ref()
            .map_or(self.temporary_color_managed, |l| l.color_managed)
    }
    fn suggested_export(&self) -> String {
        if let Some(image) = &self.loaded {
            if image.raw.is_some() || image.preview_source.is_some() || image.pdf.is_some() {
                let stem = image.path.file_stem().unwrap_or_default().to_string_lossy();
                let extension = self.format.extension();
                let detail = image
                    .pdf
                    .map_or_else(|| "预览".to_owned(), |pdf| format!("第{}页", pdf.page));
                return image
                    .path
                    .with_file_name(format!("{stem}-{detail}-副本.{extension}"))
                    .to_string_lossy()
                    .into_owned();
            }
            return export::suggest_path(&image.path, self.format)
                .to_string_lossy()
                .into();
        }
        // A suggested destination is not a claimed source path.
        let stem = match self.source {
            DocumentSource::Generated(_) => "图片-副本",
            DocumentSource::ExtractedFrame { .. } => "当前帧-副本",
            _ => "剪贴板图片-副本",
        };
        format!("{stem}.{}", self.format.extension())
    }
    fn raw_preview_metadata(&self) -> Option<serde_json::Value> {
        let image = self.loaded.as_ref()?;
        let raw = image.raw.as_ref()?;
        Some(serde_json::json!({
            "format": raw.format.label(),
            "embedded_preview_only": true,
            "raw_dimensions": raw.raw_dimensions,
            "encoded_preview_dimensions": raw.preview.as_ref().map(|preview| preview.dimensions),
            "preview_dimensions": image.pixels.dimensions(),
            "display_dimensions": self.dimensions(),
        }))
    }
    fn begin_export(&mut self) {
        if self.document_blocked() {
            return;
        }
        if self.playback.is_some() {
            self.extract_dialog = true;
            return;
        }
        if self.loading || self.work.is_some() || self.pixels.is_none() {
            return;
        }
        if !self.color_managed() {
            self.error = Some("此图片的 ICC 未完整处理，暂不能导出校准的色彩副本".into());
            return;
        }
        self.export_name = self.suggested_export();
        self.export_draft.reset(&self.export_name);
        self.export_dialog = true;
        self.export_generation = Some(self.generation);
    }
    fn start_export(&mut self, ctx: &egui::Context) {
        if self.work.is_some() || self.loading || self.document_blocked() {
            return;
        }
        let Some(pixels) = self.pixels.clone() else {
            return;
        };
        if self.export_generation != Some(self.generation) || !self.color_managed() {
            self.close_export();
            self.pending_intent = None;
            self.pending_export = false;
            self.error = Some("导出确认已失效或 ICC 未校准，请重新打开当前图片的导出窗口".into());
            return;
        }
        let original = self.loaded.as_ref().map(|l| l.path.clone());
        self.loader.clear_cache();
        self.evict_history(pixels.as_raw().len() as u64 * 4 + light_image_tool::memory::OVERHEAD);
        let options = self.export_options();
        self.close_export();
        self.work = Some(Work::spawn_export(
            self.generation,
            move |token| match original {
                Some(original) => export::save_new(&pixels, &original, &options, &token),
                None => export::save_temporary(&pixels, &options, &token),
            },
        ));
        ctx.request_repaint();
        self.status = "正在导出新副本…".into();
    }

    fn start_provenance(&mut self, _ctx: &egui::Context) {
        if self.document_blocked() {
            return;
        }
        if self.loading || self.evidence_task.is_some() || self.evidence_attempted {
            return;
        }
        let Some(image) = &self.loaded else {
            return;
        };
        let path = image.path.clone();
        let hash = image.source_sha256.clone();
        let cancel = Cancellation::default();
        let token = cancel.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let thread = std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                provenance::inspect(&path, &hash, &token)
            }))
            .unwrap_or_else(|_| Err(ToolError::Invalid("来源核验异常；结果不完整".into())));
            let _ = tx.send(result);
        });
        self.evidence_task = Some(ProvenanceTask {
            generation: self.generation,
            cancel,
            receiver: rx,
            thread: Some(thread),
        });
        self.evidence_attempted = true;
        self.evidence_stage = EvidenceStage::Running;
    }

    fn evidence_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(evidence_stage_label(self.evidence_stage));
        if let Some(report) = &self.evidence {
            ui.label(match report.state {
                EvidenceState::NoCredential => "无嵌入凭证",
                EvidenceState::Signed => "存在签名凭证",
                EvidenceState::Incomplete if self.evidence_stage == EvidenceStage::Complete => {
                    "离线资料不足 · 核验不完整"
                }
                EvidenceState::Incomplete => "未生成完整核验报告",
                EvidenceState::Error => "核验错误",
            });
            ui.label(format!(
                "签名：{}",
                evidence_check_label(&report.state, &report.signature)
            ));
            ui.label(format!(
                "资产绑定：{}",
                evidence_check_label(&report.state, &report.asset_binding)
            ));
            ui.label(format!(
                "信任：{}",
                if matches!(report.state, EvidenceState::NoCredential) {
                    "不适用（未发现凭证）"
                } else {
                    &report.trust
                }
            ));
            ui.label(&report.details);
            if !report.signed_declarations.is_empty() {
                ui.collapsing("凭证声明", |ui| {
                    ui.small("请结合签名、资产绑定与信任状态解读。");
                    for field in &report.signed_declarations {
                        ui.label(format!("{}：{}", field.label, field.value));
                    }
                });
            }
            if !report.unsigned_claims.is_empty() {
                ui.collapsing("未签名声明", |ui| {
                    ui.small("这些声明不能认证生成来源。");
                    for field in &report.unsigned_claims {
                        ui.label(&field.label);
                        ui.small(&field.value);
                    }
                });
            }
            ui.collapsing("离线核验记录", |ui| {
                for limitation in &report.offline_limitations {
                    ui.small(limitation);
                }
                ui.small(format!(
                    "检查时间 UTC Unix：{}",
                    report.checked_unix_seconds
                ));
                ui.small(format!("载入快照 SHA-256：{}", report.file_sha256));
                ui.small(format!(
                    "策略 {} / 信任 {}",
                    report.policy_version, report.trust_snapshot
                ));
                for code in &report.status_codes {
                    ui.small(code);
                }
            });
        }
        if ui
            .add_enabled(
                self.evidence_task.is_none(),
                CompactAction::new(Icon::Recheck, "重新核验来源"),
            )
            .clicked()
        {
            self.evidence = None;
            self.evidence_attempted = false;
            self.evidence_stage = EvidenceStage::NotStarted;
        }
        ui.small("来源证据不等于画面内容真实；无证据不等于非 AI。");
    }

    fn toggle_list(&mut self) {
        self.preferences.list_visible = !self.preferences.list_visible;
        if self.preferences.list_visible {
            self.locate_current = true;
        } else {
            self.thumbnail_worker.cancel();
            self.thumbnail_busy = None;
            self.list_viewport_rect = None;
            self.selected_list_row_rect = None;
        }
        self.save_preferences();
    }
    fn toolbar_metadata(&self, compact: bool) -> String {
        let Some(image) = &self.loaded else {
            return "JPEG / PNG / APNG / GIF / WebP / BMP / ICO / TIFF".into();
        };
        // Navigation selects its target before decoding; metadata follows the
        // image that is still visible until the new image is committed.
        let sequence = self
            .siblings
            .iter()
            .position(|path| path == &image.path)
            .map(|index| format!("{} / {}", index + 1, self.siblings.len()));
        let edited = if self.edited { " · 已编辑" } else { "" };
        if self.browse.running {
            return format!(
                "幻灯片 · {} 秒 · Esc 停止",
                self.browse.options.slideshow_seconds
            );
        }
        if let Some([w, h]) = image.preview_source {
            return format!("预览 · 原图 {w} × {h}{edited}");
        }
        if compact && let Some(sequence) = &sequence {
            return format!("{sequence}{edited}");
        }
        let [w, h] = self.dimensions();
        let size = if image.file_bytes >= 1024 * 1024 {
            format!("{:.1} MB", image.file_bytes as f64 / 1048576.0)
        } else {
            format!("{} KB", image.file_bytes.div_ceil(1024))
        };
        let prefix = sequence.map_or_else(String::new, |sequence| format!("{sequence} · "));
        format!("{prefix}{w} × {h} · {size}{edited}")
    }
    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let colors = app_theme::palette(&ctx);
        let ready = self.pixels.is_some() && !self.loading && self.work.is_none();
        let modal = self.dialog_open();
        let (area, _) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), viewer_ui::TOOLBAR_HEIGHT),
            egui::Sense::hover(),
        );
        let layout = ToolbarLayout::new(area);
        ui.painter().rect(
            layout.island,
            8.0,
            colors.toolbar,
            egui::Stroke::new(1.0, colors.border),
            egui::StrokeKind::Inside,
        );
        if let Some(rect) = layout.metadata {
            let text = self.toolbar_metadata(rect.width() < 270.0);
            viewer_ui::edge_label(ui, rect, &text, false).on_hover_text(text);
        }
        if let Some(rect) = layout.zoom {
            self.toolbar_end(ui, rect, ready, modal);
        }
        for x in &layout.separators {
            ui.painter().line_segment(
                [
                    Pos2::new(*x, area.center().y - 8.0),
                    Pos2::new(*x, area.center().y + 8.0),
                ],
                egui::Stroke::new(1.0, colors.separator),
            );
        }
        for (index, icon) in Icon::ALL.into_iter().enumerate() {
            if !layout.visible[index] {
                continue;
            }
            let enabled = !(modal || icon == Icon::More && self.more_trigger_release_blocked)
                && match icon {
                    Icon::Previous | Icon::Next => self.ai_visible_count() > 0,
                    Icon::Undo => ready && !self.undo.is_empty(),
                    Icon::Rotate | Icon::Export => ready,
                    Icon::Minus | Icon::Plus | Icon::Fit | Icon::Actual => self.pixels.is_some(),
                    Icon::Open | Icon::More => true,
                    _ => false,
                };
            let response = viewer_ui::icon_button(
                ui,
                layout.buttons[index],
                icon,
                enabled,
                icon == Icon::More && self.more_open,
            );
            if icon == Icon::More {
                self.more_button_rect = Some(response.rect);
            }
            if enabled && response.clicked() {
                if icon != Icon::More {
                    self.more_open = false;
                }
                match icon {
                    Icon::Open => self.open_dialog(),
                    Icon::Previous => self.navigate(-1),
                    Icon::Next => self.navigate(1),
                    Icon::Minus => {
                        self.fit_width = false;
                        self.fit = false;
                        self.zoom = (self.zoom / 1.25).max(0.01);
                    }
                    Icon::Plus => {
                        self.fit_width = false;
                        self.fit = false;
                        self.zoom = (self.zoom * 1.25).min(32.0);
                    }
                    Icon::Fit => self.fit_window(),
                    Icon::Actual => self.actual_pixels(),
                    Icon::Rotate => self.start_edit(EditOp::Rotate90, &ctx),
                    Icon::Undo => self.undo_edit(&ctx),
                    Icon::Export => self.begin_export(),
                    Icon::More => self.more_open = !self.more_open,
                    _ => {}
                }
            }
        }
        self.toolbar_layout = Some(layout);
    }
    fn bottom_controls(&mut self, ui: &mut egui::Ui) {
        if self.toolbar_hidden {
            return;
        }
        let ctx = ui.ctx().clone();
        let (background, _) = self.canvas_colors(&ctx);
        egui::Panel::bottom("viewer-toolbar")
            .exact_size(viewer_ui::TOOLBAR_HEIGHT)
            .frame(egui::Frame::NONE.fill(Color32::from_rgb(
                background[0],
                background[1],
                background[2],
            )))
            .show(ui, |ui| {
                if self.document_blocked() {
                    ui.disable();
                }
                self.toolbar(ui)
            });
        if let Some(pdf) = self.pdf_page() {
            egui::Panel::bottom("pdf-controls")
                .exact_size(36.0)
                .frame(egui::Frame::NONE.fill(app_theme::palette(&ctx).window))
                .show(ui, |ui| self.pdf_controls(ui, pdf));
        }
        if self.playback.is_some() {
            egui::Panel::bottom("animation-controls")
                .exact_size(44.0)
                .frame(egui::Frame::NONE.fill(app_theme::palette(&ctx).window))
                .show(ui, |ui| self.playback_controls(ui));
        }
    }
    fn more_menu(&mut self, ctx: &egui::Context) {
        let newly_opened = self.menu_rect.is_none();
        self.menu_rect = None;
        if !self.more_open {
            return;
        }
        ctx.memory_mut(|memory| {
            memory.set_modal_layer(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("viewer-more-menu"),
            ))
        });
        let ready = self.pixels.is_some() && !self.loading && self.work.is_none();
        let mut close = false;
        let anchor = self
            .more_button_rect
            .map(|rect| rect.right_top())
            .unwrap_or_else(|| ctx.viewport_rect().right_bottom() - Vec2::new(12.0, 52.0));
        let output = egui::Area::new(egui::Id::new("viewer-more-menu"))
            .order(egui::Order::Foreground)
            .default_height((ctx.viewport_rect().height() - 80.0).max(120.0))
            .pivot(egui::Align2::RIGHT_BOTTOM)
            .fixed_pos(anchor - Vec2::new(0.0, 10.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .inner_margin(10)
                    .corner_radius(12)
                    .show(ui, |ui| {
                        ui.set_width((ctx.viewport_rect().width() - 46.).clamp(214., 304.));
                        ui.spacing_mut().interact_size.y = 34.0;
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.spacing_mut().button_padding = Vec2::new(6.0, 4.0);
                        egui::ScrollArea::vertical()
                            .max_height((ctx.viewport_rect().height() - 92.0).max(120.0))
                            .show(ui, |ui| {
                                close |= self.more_menu_contents(ui, ready, newly_opened, ctx);
                            });
                    });
            });
        self.menu_rect = Some(output.response.rect);
        // An open modal can suppress the underlying toolbar response. Handle
        // its trigger explicitly, and suppress the matching release so one
        // press cannot close and immediately reopen the menu.
        let trigger_pressed = ctx.input(|input| {
            input.pointer.primary_pressed()
                && input
                    .pointer
                    .interact_pos()
                    .is_some_and(|pos| self.more_button_rect.is_some_and(|rect| rect.contains(pos)))
        });
        let outside = !egui::Popup::is_any_open(ctx)
            && ctx.input(|input| {
                (input.pointer.any_pressed() || input.pointer.any_click())
                    && input.pointer.interact_pos().is_some_and(|pos| {
                        !output.response.rect.contains(pos)
                            && !self.more_button_rect.is_some_and(|rect| rect.contains(pos))
                    })
            });
        if close || outside || trigger_pressed {
            self.more_open = false;
            egui::Popup::close_all(ctx);
            self.more_trigger_release_blocked = trigger_pressed;
            ctx.memory_mut(|memory| memory.request_focus(viewer_ui::icon_id(Icon::More)));
        }
    }
    fn inspector_close(&mut self, ui: &mut egui::Ui) {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(CompactAction::new(Icon::Close, "关闭面板").help("关闭面板 · Esc"))
                .clicked()
            {
                self.close_inspector();
            }
        });
    }
    fn inspector_panel(&mut self, ui: &mut egui::Ui) {
        let short =
            self.editing && ui.available_height() < if self.marks.enabled { 330. } else { 235. };
        if short {
            ui.spacing_mut().item_spacing = Vec2::splat(3.);
        } else {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.heading(if self.editing {
                    "编辑副本"
                } else {
                    "图片信息"
                });
                self.inspector_close(ui);
            });
        }
        let sticky_crop = self.editing && self.crop_selecting;
        #[cfg(test)]
        {
            self.crop_apply_rect = None;
        }
        let footer = if short {
            43.
        } else if self.editing {
            58.
        } else {
            0.
        };
        let height = (ui.available_height() - footer).max(16.0);
        egui::ScrollArea::vertical()
            .id_salt((
                "inspector-body",
                self.editing,
                self.resize_tool,
                self.marks.enabled,
            ))
            .max_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| self.inspector(ui));
        if self.editing {
            ui.separator();
            ui.horizontal(|ui| {
                if sticky_crop {
                    let response = ui.add_enabled(
                        self.work.is_none() && !self.loading,
                        CompactAction::new(Icon::CropApply, "应用裁剪").caption("应用裁剪"),
                    );
                    #[cfg(test)]
                    {
                        self.crop_apply_rect = Some(response.rect);
                    }
                    if response.clicked() {
                        self.apply_crop(&ui.ctx().clone());
                    }
                }
                if ui
                    .add_enabled(
                        self.work.is_none() && !self.loading,
                        CompactAction::new(Icon::Export, "导出新副本").caption(if sticky_crop {
                            "导出"
                        } else {
                            "导出副本"
                        }),
                    )
                    .clicked()
                {
                    self.begin_export();
                }
                if short {
                    self.inspector_close(ui);
                } else if !sticky_crop {
                    ui.small(if self.unsaved() {
                        "未导出"
                    } else {
                        "原图不变"
                    });
                }
            });
        }
    }
    fn inspector(&mut self, ui: &mut egui::Ui) {
        if self.pixels.is_some() {
            let path = self.loaded.as_ref().map(|l| l.path.clone());
            if self.editing {
                ui.add_enabled_ui(self.work.is_none() && !self.loading, |ui| {
                    self.editor_contents(ui)
                });
                ui.separator();
                if ui
                    .add(ActionButton::new(Icon::Info, "信息与来源").menu())
                    .clicked()
                {
                    self.toggle_info_panel();
                }
                return;
            }
            self.file_info(ui);
            ui.small("仅在本地处理 · 无上传或遥测");
            ui.small(concat!("未签名测试版 ", env!("CARGO_PKG_VERSION")));
            ui.collapsing("运行信息", |ui| {
                ui.small(&self.adapter);
                ui.small(format!("UI 绘制次数：{}", self.frames));
                ui.small(format!(
                    "本次运行 {:.0} 秒",
                    self.start.elapsed().as_secs_f64()
                ));
                if let Some(path) = &path {
                    ui.small(path.to_string_lossy());
                }
            });
        } else {
            ui.label("打开一张本地图片后，在这里核对尺寸、透明度与来源。");
            ui.separator();
            ui.small("支持 JPEG / PNG / APNG / GIF / WebP / BMP / ICO / TIFF / AVIF / HEIC / HEIF、RAW 内嵌预览和 PDF。");
            ui.small("文件上限 64 MiB。超过 1600 万像素的 JPEG 和非隔行静态 PNG 可按缩小预览打开，最高 1 亿像素。");
        }
    }

    fn apply_crop(&mut self, ctx: &egui::Context) {
        self.start_edit(
            EditOp::Crop {
                x: self.crop[0],
                y: self.crop[1],
                width: self.crop[2],
                height: self.crop[3],
            },
            ctx,
        );
    }

    fn qa_workflow(&mut self, ctx: &egui::Context) -> light_image_tool::Result<()> {
        let Some(smoke) = &self.smoke else {
            return Ok(());
        };
        if smoke.workflow_image.is_none() || smoke.workflow_result.is_some() {
            return Ok(());
        }
        if self.loading
            && smoke.workflow_original.is_some()
            && (self.pixels.is_none() || self.tiles.is_empty() || self.canvas_unavailable)
        {
            return Err(ToolError::Invalid(
                "QA navigation lost the previous canvas before replacement".into(),
            ));
        }
        if let Some(error) = &self.error {
            return Err(ToolError::Invalid(error.clone()));
        }
        if self.loading
            || self.work.is_some()
            || self.preview_task.is_some()
            || self.loaded.is_none()
        {
            return Ok(());
        }
        if self.frames < smoke.workflow_frame + 2 {
            ctx.request_repaint();
            return Ok(());
        }
        if Instant::now() < smoke.workflow_not_before {
            ctx.request_repaint_after(
                smoke
                    .workflow_not_before
                    .saturating_duration_since(Instant::now()),
            );
            return Ok(());
        }
        let stage = smoke.workflow_stage;
        let opens = smoke.workflow_opens.clamp(4, 1000) & !1;
        let action = if stage >= 4 + opens {
            stage - (opens - 4)
        } else {
            stage
        };
        let opening = stage >= 4 && stage < 4 + opens;
        let directory = smoke.directory.clone();
        let second = smoke.workflow_image.clone().unwrap();
        let original = smoke.workflow_original.clone();
        let formats = smoke.isolated_input && smoke.tool.as_deref() == Some("formats");
        if opening {
            self.open(if stage % 2 == 0 {
                second
            } else {
                original.as_ref().unwrap().0.clone()
            });
        } else {
            match action {
                0 => {
                    std::fs::create_dir_all(&directory)?;
                    let loaded = self.loaded.as_ref().unwrap();
                    self.smoke.as_mut().unwrap().workflow_original = Some((
                        loaded.path.clone(),
                        loaded.source_sha256.clone(),
                        self.dimensions(),
                    ));
                }
                1 => {
                    self.fit = false;
                    self.zoom = 1.0;
                    self.pan = Vec2::ZERO;
                }
                2 => {
                    self.fit = false;
                    self.zoom = 4.0;
                    self.pan = Vec2::new(200.0, 100.0);
                }
                3 => {
                    self.fit = true;
                    self.pan = Vec2::ZERO;
                }
                8 => self.start_edit(EditOp::Rotate90, ctx),
                9 => {
                    let [w, h] = original.as_ref().unwrap().2;
                    if self.dimensions() != [h, w] {
                        return Err(ToolError::Invalid("QA rotation dimensions mismatch".into()));
                    }
                    self.undo_edit(ctx);
                }
                10 => {
                    let [w, h] = original.as_ref().unwrap().2;
                    if self.dimensions() != [w, h] {
                        return Err(ToolError::Invalid("QA undo dimensions mismatch".into()));
                    }
                    self.start_edit(
                        EditOp::Crop {
                            x: w / 4,
                            y: h / 4,
                            width: (w / 2).max(1),
                            height: (h / 2).max(1),
                        },
                        ctx,
                    );
                }
                11 => {
                    self.format = ExportFormat::Png;
                    self.begin_export();
                    self.export_name = directory
                        .join("workflow-crop.png")
                        .to_string_lossy()
                        .into_owned();
                    self.start_export(ctx);
                }
                12 => {
                    let png = light_image_tool::pipeline::load(
                        &directory.join("workflow-crop.png"),
                        &Cancellation::default(),
                    )?;
                    if png.pixels.as_raw() != self.pixels.as_ref().unwrap().as_raw()
                        || png.pixels.dimensions() != self.pixels.as_ref().unwrap().dimensions()
                    {
                        return Err(ToolError::Invalid("QA PNG pixels mismatch".into()));
                    }
                    self.close_export();
                    self.format = ExportFormat::Jpeg;
                    self.begin_export();
                    self.export_name = directory
                        .join("workflow-crop.jpg")
                        .to_string_lossy()
                        .into_owned();
                    self.start_export(ctx);
                }
                13 | 14 if formats => {
                    self.close_export();
                    self.format = if action == 13 {
                        ExportFormat::Webp
                    } else {
                        ExportFormat::Avif
                    };
                    self.begin_export();
                    self.export_name = directory
                        .join(format!("workflow-crop.{}", self.format.extension()))
                        .to_string_lossy()
                        .into_owned();
                    self.start_export(ctx);
                }
                13 | 15 => {
                    if formats {
                        let src = self.pixels.as_ref().unwrap();
                        for ext in ["webp", "avif"] {
                            let result = light_image_tool::pipeline::load(
                                &directory.join(format!("workflow-crop.{ext}")),
                                &Cancellation::default(),
                            )?;
                            if result.pixels.dimensions() != src.dimensions()
                                || ext == "webp" && result.pixels.as_raw() != src.as_raw()
                                || src.pixels().any(|p| p[3] < 220)
                                    && result.pixels.pixels().all(|p| p[3] == 255)
                            {
                                return Err(ToolError::Invalid(format!(
                                    "QA {ext} readback mismatch"
                                )));
                            }
                        }
                    }
                    let jpeg = light_image_tool::pipeline::load(
                        &directory.join("workflow-crop.jpg"),
                        &Cancellation::default(),
                    )?;
                    if jpeg.pixels.dimensions() != self.pixels.as_ref().unwrap().dimensions()
                        || jpeg.pixels.pixels().any(|p| p[3] != 255)
                        || !jpeg.color_managed
                    {
                        return Err(ToolError::Invalid(
                            "QA JPEG dimensions/alpha/ICC mismatch".into(),
                        ));
                    }
                    let (path, hash, _) = original.as_ref().unwrap();
                    let source = light_image_tool::pipeline::load(path, &Cancellation::default())?;
                    if &source.source_sha256 != hash {
                        return Err(ToolError::Invalid("QA original identity changed".into()));
                    }
                    self.pixels = self.loaded.as_ref().map(|loaded| loaded.pixels.clone());
                    self.clear_edit_history();
                    self.edited = false;
                    self.refresh_texture(ctx);
                    let [w, h] = self.dimensions();
                    self.crop = [0, 0, w, h];
                    self.resize = [w, h];
                    self.fit = true;
                    self.pan = Vec2::ZERO;
                }
                _ => {
                    let dimensions = original.as_ref().unwrap().2;
                    if self.dimensions() != dimensions || self.edited {
                        return Err(ToolError::Invalid("QA restore failed".into()));
                    }
                    let result = serde_json::json!({"success":true,"native_input_tested":false,"original_unchanged":true,"png_exact_pixels":true,"jpeg_dimensions_alpha_icc":true,"previous_canvas_retained_during_navigation":true,"loader_cache":self.loader.cache_stats(),"records":self.smoke.as_ref().unwrap().workflow_records});
                    std::fs::write(
                        directory.join("workflow.json"),
                        serde_json::to_vec_pretty(&result)
                            .map_err(|error| ToolError::Invalid(error.to_string()))?,
                    )?;
                    self.smoke.as_mut().unwrap().workflow_result = Some(result);
                    return Ok(());
                }
            }
        }
        let record = serde_json::json!({"stage":stage,"elapsed_app_ms":self.start.elapsed().as_millis(),"frames":self.frames,"dimensions":self.dimensions(),"logical_owned_bytes":light_image_tool::memory::in_use()});
        let smoke = self.smoke.as_mut().unwrap();
        smoke.workflow_records.push(record);
        smoke.workflow_stage += 1;
        smoke.workflow_frame = self.frames;
        smoke.workflow_not_before = Instant::now()
            + std::time::Duration::from_millis(if opening {
                smoke.workflow_delay_ms.min(2000)
            } else {
                0
            });
        if stage % 20 == 0 {
            std::fs::write(
                directory.join("workflow-progress.json"),
                serde_json::to_vec_pretty(&smoke.workflow_records)
                    .map_err(|e| ToolError::Invalid(e.to_string()))?,
            )?;
        }
        ctx.request_repaint();
        Ok(())
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        use dialog_ui::{Dialog, Tone, action};
        if self.commands.search.is_some() {
            self.command_dialog(ctx);
            return;
        }
        if self.strip.is_some() {
            self.strip_dialog(ctx);
            return;
        }
        if self.tabs.previewing() {
            self.quick_look(ctx);
            return;
        }
        if self.library.open() {
            self.library_dialog(ctx);
            return;
        }
        if self.desk.is_some() {
            self.desk_dialog(ctx);
            return;
        }
        // A native close request or a worker error can arrive while a form is open.
        // Draw one layer, in the same order as Escape, and keep other drafts intact.
        if self.batch.is_some() {
            self.batch_dialog(ctx);
            return;
        }
        if self.rename.blocks_document() {
            self.rename_dialog(ctx);
            return;
        }
        if let Some(error) = self.error.clone() {
            let outcome = Dialog::new("image-error", Icon::Info, "操作未完成", 466.)
                .danger()
                .show(ctx, |ui, layout| {
                    layout.body(ui, "error-body", |ui| {
                        ui.label(&error);
                        dialog_ui::note(ui, "请检查文件、访问权限与可用空间。");
                    });
                    layout.footer(ui);
                    dialog_ui::right(ui, |ui| action(ui, Tone::Primary, "知道了", true).clicked())
                });
            if outcome.dismissed || outcome.inner {
                self.error = None;
            }
            return;
        }
        if self.ai_view.confirm.is_some() {
            self.ai_clear_dialog(ctx);
            return;
        }
        #[cfg(windows)]
        if self.capture.modal() {
            self.capture_dialog(ctx);
            return;
        }
        if self.settings_page.is_some() {
            self.settings_dialog(ctx);
            return;
        }
        if self.extract_dialog {
            let mut extract = false;
            let mut save = false;
            let outcome = Dialog::new("extract-frame", Icon::Step, "提取当前帧", 462.).show(
                ctx,
                |ui, layout| {
                    layout.body(ui, "extract-body", |ui| {
                        ui.label("把当前画面作为静态图片编辑，可导出为 PNG 或 JPEG。");
                        dialog_ui::note(ui, "保留原动画。静态副本不包含动画和原文件签名。");
                    });
                    layout.footer(ui);
                    dialog_ui::right(ui, |ui| {
                        extract = action(ui, Tone::Primary, "提取并编辑", true).clicked();
                        save =
                            action(ui, Tone::Secondary, "直接保存", self.color_managed()).clicked();
                        action(ui, Tone::Secondary, "取消", true).clicked()
                    })
                },
            );
            self.extract_dialog = !outcome.dismissed && !outcome.inner;
            if save {
                self.extract_dialog = false;
                self.export_frame();
            } else if extract {
                self.extract_current_frame(ctx);
            }
            return;
        }
        if self.pending_intent.is_some() && !self.pending_export {
            self.unsaved_dialog(ctx);
            return;
        }
        if self.path_dialog && !self.pending_export {
            let mut open = false;
            let outcome = Dialog::new("open-local", Icon::Open, "通过路径打开", 548.).show(
                ctx,
                |ui, layout| {
                    let mut enter = false;
                    layout.body(ui, "open-body", |ui| {
                        dialog_ui::field_label(ui, "本地文件路径");
                        let input = accessible_path_input(
                            ui,
                            &mut self.open_path,
                            "open-path-input",
                            ui.available_width(),
                        );
                        if ui.is_sizing_pass() {
                            input.request_focus();
                        }
                        enter = input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        dialog_ui::note(ui, "粘贴图片或 PDF 的完整路径，可以包含双引号。");
                    });
                    let ready = !self.open_path.trim().trim_matches('"').trim().is_empty();
                    layout.footer(ui);
                    dialog_ui::right(ui, |ui| {
                        open =
                            (ready && enter) || action(ui, Tone::Primary, "打开", ready).clicked();
                        action(ui, Tone::Secondary, "取消", true).clicked()
                    })
                },
            );
            self.path_dialog = !outcome.dismissed && !outcome.inner && !open;
            if open {
                self.open(PathBuf::from(self.open_path.trim().trim_matches('"')));
            }
            return;
        }
        if self.export_dialog {
            let title = if self.pdf_page().is_some() {
                "导出 PDF 当前页"
            } else if self
                .loaded
                .as_ref()
                .is_some_and(|image| image.preview_source.is_some())
            {
                "导出缩小预览副本"
            } else if self
                .loaded
                .as_ref()
                .is_some_and(|image| image.raw.is_some())
            {
                "导出 RAW 预览副本"
            } else {
                "导出副本"
            };
            let outcome = Dialog::new("export-image", Icon::Export, title, 752.)
                .show(ctx, |ui, layout| self.export_content(ui, layout));
            let (save, cancel) = outcome.inner;
            if outcome.dismissed || cancel {
                self.close_export();
                self.pending_intent = None;
                self.pending_export = false;
            } else if save {
                self.start_export(ctx);
            }
        }
    }
}

// wgpu may deliver a root capture to the sticker being redrawn. Pass a
// single-use reply channel with the request so either viewport can return it.
struct RootCapture(mpsc::SyncSender<Arc<egui::ColorImage>>);
fn route_root_capture(event: &egui::Event) -> bool {
    if let egui::Event::Screenshot {
        viewport_id,
        user_data,
        image,
    } = event
        && *viewport_id == egui::ViewportId::ROOT
        && let Some(channel) = user_data
            .data
            .as_ref()
            .and_then(|data| data.downcast_ref::<RootCapture>())
    {
        return channel.0.try_send(image.clone()).is_ok();
    }
    false
}

fn capture_viewport(ctx: &egui::Context, frame: &eframe::Frame, token: egui::UserData) {
    ctx.send_viewport_cmd_to(
        egui::ViewportId::ROOT,
        egui::ViewportCommand::Screenshot(token),
    );
    if let Some(state) = frame.wgpu_render_state() {
        let device = state.device.clone();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            let result = device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(2)),
            });
            log::info!("one-shot screenshot GPU poll: {result:?}");
            wake.request_repaint_of(egui::ViewportId::ROOT);
        });
    }
}

impl eframe::App for ImageApp {
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        if let Some(smoke) = &self.smoke
            && smoke.isolated_input
        {
            // A diagnostic window must not receive a desktop user's editing or
            // clipboard shortcuts. Keep capture replies and inject probe events last.
            input
                .events
                .retain(|event| matches!(event, egui::Event::Screenshot { .. }));
            input.dropped_files.clear();
            input.hovered_files.clear();
            input.focused = true;
            if smoke.sticker_select_smoke {
                self.stickers.selection_smoke_input(input);
            }
            #[cfg(windows)]
            if let Some(preview) = &mut self.capture.overlay_preview {
                preview.input(ctx, input);
            }
        }
        #[cfg(windows)]
        self.probe_raw_input(ctx, input);
        #[cfg(not(windows))]
        let _ = (ctx, input);
    }
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(windows)]
        self.capture_logic(ctx, _frame);
        let appearance = app_theme::preference(self.preferences.appearance);
        if ctx.options(|options| options.theme_preference) != appearance {
            ctx.set_theme(appearance);
        }
        if self.smoke.is_some() {
            let screenshots = ctx.input(|input| {
                input
                    .events
                    .iter()
                    .filter(|event| matches!(event, egui::Event::Screenshot { .. }))
                    .cloned()
                    .collect::<Vec<_>>()
            });
            for event in &screenshots {
                route_root_capture(event);
            }
            self.stickers.handle_smoke_screenshots(&screenshots);
        }
        self.poll(ctx);
        self.update_reader(ctx);
        self.prepare_feature_smoke(ctx);
        if self.loading
            || self.rename.is_busy()
            || self.directory_scanning
            || self.thumbnail_busy.is_some()
            || self.work.is_some()
            || self.preview_task.is_some()
            || self.evidence_task.is_some()
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
        if let Err(error) = self.qa_workflow(ctx) {
            if let Some(smoke) = &mut self.smoke {
                smoke.workflow_result = Some(
                    serde_json::json!({"success":false,"error":error.to_string(),"stage":smoke.workflow_stage}),
                );
                let _ = std::fs::write(
                    smoke.directory.join("workflow.json"),
                    serde_json::to_vec_pretty(&smoke.workflow_result).unwrap_or_default(),
                );
            }
            self.error = Some(error.to_string());
        }
        let qa_state = self.smoke.as_ref().and_then(|s| {
            let needs_list = matches!(s.tool.as_deref(), Some("reading" | "peek" | "tabs"));
            (!s.state_prepared
                && !self.loading
                && self.loaded.is_some()
                && !(needs_list && self.directory_scanning))
                .then_some((
                    s.show_edit,
                    s.show_export,
                    s.show_error,
                    s.jpeg_preview,
                    s.crop_preview,
                ))
        });
        if let Some((editing, exporting, error, jpeg, crop_preview)) = qa_state {
            self.smoke.as_mut().unwrap().state_prepared = true;
            self.editing = editing || crop_preview;
            if crop_preview {
                let [w, h] = self.dimensions();
                self.crop = [w / 4, h / 4, (w / 2).max(1), (h / 2).max(1)];
                self.crop_selecting = true;
            }
            if exporting {
                if jpeg {
                    self.format = ExportFormat::Jpeg;
                }
                self.begin_export();
            }
            if error {
                self.error =
                    Some("QA 渲染检查：目标名称已存在，请选择新的副本名称。原图未修改。".into());
            }
            ctx.request_repaint();
        }
        if self.smoke.is_some() {
            ctx.input(|i| {
                log::info!(
                    "smoke logic elapsed_ms={} frames={} loading={} viewport={:?}",
                    self.start.elapsed().as_millis(),
                    self.frames,
                    self.loading,
                    i.raw.viewports.get(&egui::ViewportId::ROOT)
                )
            });
        }
        if let Some(smoke) = &mut self.smoke
            && smoke.idle_start.is_some()
            && !smoke.idle_wake.load(std::sync::atomic::Ordering::Acquire)
            && !ctx.input(|i| i.raw.focused)
        {
            smoke.idle_lost_focus = true;
        }
        // A manual probe screenshot must not complete an unrelated smoke capture.
        if let Some(smoke) = &self.smoke
            && let Some(reply) = &smoke.root_reply
            && let Ok(screenshot) = reply.try_recv()
        {
            let result = (|| -> std::result::Result<(), Box<dyn std::error::Error>> {
                std::fs::create_dir_all(&smoke.directory)?;
                let bytes: Vec<u8> = screenshot
                    .pixels
                    .iter()
                    .flat_map(|p| p.to_array())
                    .collect();
                image::save_buffer(
                    smoke.directory.join("window.png"),
                    &bytes,
                    screenshot.size[0] as u32,
                    screenshot.size[1] as u32,
                    image::ColorType::Rgba8,
                )?;
                let mut report = serde_json::json!({"adapter":self.adapter,"image_dimensions":self.dimensions(),"image_loaded":self.loaded.is_some(),"error":self.error,"frames":self.frames,"elapsed_ms":self.start.elapsed().as_millis(),"ui_scale":smoke.scale,"ui_input_tested":false,"workflow":smoke.workflow_result,"idle_seconds":smoke.idle_seconds,"idle_frame_delta":smoke.idle_frames,"idle_focus_start":smoke.idle_focus_start,"idle_lost_focus":smoke.idle_lost_focus,"resident_estimate_bytes":self.resident_estimate(),"owned_budget_bytes":light_image_tool::memory::in_use(),"owned_budget_peak_bytes":light_image_tool::memory::peak(),"evidence":self.evidence});
                report["browser"] = serde_json::json!({"list_visible":self.preferences.list_visible,"directory_count":self.siblings.len(),"position":self.position,"directory_scanning":self.directory_scanning,"warning":self.directory_warning,"thumbnail_cache_entries":self.thumbnail_cache.len(),"thumbnail_busy":self.thumbnail_busy.is_some(),"background":self.preferences.background});
                report["appearance"] = serde_json::json!({"preference":self.preferences.appearance,"effective":format!("{:?}",ctx.theme()),"canvas_colors":self.canvas_colors(ctx),"toolbar_island":self.toolbar_layout.as_ref().map(|layout|[layout.island.left(),layout.island.top(),layout.island.width(),layout.island.height()])});
                report["image_format"] =
                    self.loaded.as_ref().map(tiff_ui::image_format_label).into();
                report["displayed_rgba_sha256"] = self
                    .pixels
                    .as_ref()
                    .map(|pixels| {
                        use sha2::Digest;
                        format!("{:x}", sha2::Sha256::digest(pixels.as_raw()))
                    })
                    .into();
                report["icon"] = self.loaded.as_ref().and_then(|image| image.icon.as_ref()).map(|icon| serde_json::json!({"selected_index":icon.selected_index,"entries":icon.entries.iter().map(|entry| serde_json::json!({"index":entry.index,"width":entry.width,"height":entry.height,"bit_depth":entry.bit_depth,"encoding":entry.encoding.label()})).collect::<Vec<_>>()})).into();
                report["tiff"] = self.loaded.as_ref().and_then(|image| image.tiff.as_ref()).map(|tiff| serde_json::json!({"selected_index":tiff.selected_index,"big_tiff":tiff.big_tiff,"entries":tiff.entries.iter().map(|page| serde_json::json!({"index":page.index,"width":page.width,"height":page.height,"bit_depth":page.bit_depth,"samples":page.samples,"orientation":page.orientation,"has_alpha":page.has_alpha})).collect::<Vec<_>>()})).into();
                report["raw"] = self.raw_preview_metadata().into();
                report["pdf"] = self
                    .pdf_page()
                    .map(|pdf| serde_json::json!({"page":pdf.page,"pages":pdf.pages}))
                    .into();
                report["preview_source"] = self
                    .loaded
                    .as_ref()
                    .and_then(|image| image.preview_source)
                    .into();
                #[cfg(windows)]
                {
                    report["capture"] = self.capture.panel_report();
                }
                #[cfg(windows)]
                if let Some(report_item) = self.capture.screenshot_report() {
                    report["screen_pin"] = report_item;
                }
                #[cfg(windows)]
                if let Some(preview) = &self.capture.overlay_preview {
                    report["selection"] = preview.report();
                }
                #[cfg(windows)]
                if let Some(state) = &self.capture.tray_probe {
                    report["tray"] = serde_json::json!({"hidden":state.load(std::sync::atomic::Ordering::Acquire)==1,"restored":!self.capture.tray_minimized});
                }
                report["original_detail"] =
                    serde_json::json!({"shown":self.detail.visible(),"error":self.detail.error()});
                if let Some(desk) = &self.desk {
                    report["tools"] = desk.smoke_report();
                }
                report["comparison_mode"] = self.comparison.layers.mode.into();
                report["comparison_changed_pixels"] = self.comparison.layers.changed.into();
                report["workspace"] = serde_json::json!({
                    "tabs": self.tabs.report(),
                    "reading": self.strip.is_some(),
                    "library": self.library.open(),
                    "commands": self.commands.search.is_some(),
                    "settings": self.settings_page.map(|page| format!("{page:?}")),
                    "export_preview": self.export_dialog && self.preview_texture.is_some(),
                });
                report["playback"] = self.playback.as_ref().map(|playback| serde_json::json!({"frame_index":playback.frame_index,"traversal":playback.traversal,"elapsed_ms":playback.elapsed.as_millis(),"frame_delay_ms":playback.frame_delay.as_millis(),"ended":playback.ended,"manual_paused":playback.manual_paused,"suspended":playback.suspended,"warning":playback.warning,"loop_policy":format!("{:?}",playback.source.loops)})).into();
                report["window_chrome"] = serde_json::json!({"custom_frame":true,"height":chrome_ui::HEIGHT,"pin_hit_size":chrome_ui::BUTTON,"pin_glyph_size":16,"document_name":self.document_name(),"file_path":self.current_file_path(),"rename_open":self.rename.is_open(),"rename_busy":self.rename.is_busy()});
                report["memory_breakdown"] = self.memory_breakdown();
                report["viewer_ui"] = serde_json::json!({"toolbar_buttons":self.toolbar_layout.as_ref().map(|layout| layout.buttons.map(|r| [r.min.x,r.min.y,r.max.x,r.max.y])),"more_menu_open":self.more_open,"context_menu_open":egui::Popup::is_any_open(ctx),"single_row_toolbar":true,"reference_on_top":self.reference_on_top,"stickers":self.stickers.diagnostics(),"comparison":{"active":self.comparison.active(),"swapped":self.comparison.swapped,"sync":self.comparison.sync,"reference_name":self.comparison.pinned.as_ref().map(|p| &p.name)},"inspector":self.inspector.diagnostics()});
                report["canvas"] = serde_json::json!({"scaled_preview":self.screen_preview.ready_size(),"annotation":self.marks.enabled,"image_rect":self.canvas_image_rect.map(|r| [r.min.x,r.min.y,r.max.x,r.max.y]),"crop":self.crop,"crop_selecting":self.crop_selecting,"zoom":self.zoom,"pan":[self.pan.x,self.pan.y]});
                if report["error"].is_null()
                    && let Some(message) = report["viewer_ui"]["stickers"]["error"].as_str()
                {
                    report["error"] = format!("贴图验证未完成 · {message}").into();
                }
                report["native_pixels_per_point"] =
                    serde_json::json!(ctx.native_pixels_per_point());
                std::fs::write(
                    smoke.directory.join("runtime.json"),
                    serde_json::to_vec_pretty(&report)?,
                )?;
                Ok(())
            })();
            match result {
                Ok(()) => log::info!(
                    "Windows rendering smoke saved to {}",
                    smoke.directory.display()
                ),
                Err(e) => log::error!("smoke output failed: {e}"),
            }
            self.rename.cancel_dialog();
            self.commands.search = None;
            self.settings_page = None;
            self.strip = None;
            self.tabs = Default::default();
            self.library = Default::default();
            self.desk = None;
            #[cfg(windows)]
            {
                self.capture = Default::default();
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.frames += 1;
        if !self.update_health_sent && self.frames >= 2 {
            self.update_health_probe = light_image_tool::updater::launch::start_ui_health(
                self.settings_warning.is_none(),
                self.frames,
            );
            self.update_health_sent = true;
        }
        self.retired_texture_reservations
            .retain(|(frame, _)| *frame >= self.frames);
        self.retired_displays
            .retain(|(frame, _)| *frame >= self.frames);
        self.update_animation_activity(ui.ctx());
        if self.smoke.is_some() && self.frames <= 12 {
            log::info!(
                "smoke frame={} elapsed_ms={} loading={} evidence_ready={} idle_started={}",
                self.frames,
                self.start.elapsed().as_millis(),
                self.loading,
                self.evidence.is_some(),
                self.smoke.as_ref().is_some_and(|s| s.idle_start.is_some())
            );
        }
        let ctx = ui.ctx().clone();
        #[cfg(windows)]
        if let Some(probe) = &mut self.probe
            && std::mem::take(&mut probe.capture_next_frame)
        {
            capture_viewport(&ctx, frame, egui::UserData::default());
        }
        self.update_modal_open = ctx.memory(|m| m.top_modal_layer().is_some());
        let colors = app_theme::palette(&ctx);
        self.updater.poll(
            self.start.elapsed().as_secs(),
            self.work.is_some() || self.ai.is_busy() || self.document_blocked(),
        );
        let blocked = self.document_blocked();
        self.model_updater.poll(
            &self.updater,
            &mut self.ai,
            self.start.elapsed().as_secs(),
            self.work.is_some() || blocked,
        );
        if !self.loading
            && self.work.is_none()
            && let Some(notice) = self.updater.take_completion_notice()
        {
            let duration = std::time::Duration::from_secs(5);
            self.status = notice;
            self.notice_until = Some(Instant::now() + duration);
            ctx.request_repaint_after(duration);
        }
        if self.updater.is_busy() || self.model_updater.is_busy() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        } else if self.updater.needs_completion_poll(
            self.update_health_probe.is_some(),
            self.start.elapsed().as_secs(),
        ) {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        } else if self.updater.is_waiting_for_resources()
            || (self.updater.is_configured()
                && (self.updater.preferences.automatic_app_updates
                    || self.updater.preferences.automatic_installed_model_updates))
        {
            ctx.request_repaint_after(std::time::Duration::from_secs(30));
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            self.commands.search = None;
        }
        if self.settings_page.is_some() && ctx.input(|i| i.viewport().close_requested()) {
            self.ai_view.confirm = None;
            self.dismiss_settings();
        }
        #[cfg(windows)]
        let minimize_capture = ctx.input(|i| i.viewport().close_requested())
            && self.capture.hide_on_close()
            && !self.unsaved()
            && !self.dialog_open()
            && !self.close_approved
            && !self.capture.busy();
        #[cfg(not(windows))]
        let minimize_capture = false;
        let closing_capture = ctx.input(|i| i.viewport().close_requested())
            && !self.close_approved
            && (self.capture_running() || self.capture_modal());
        if closing_capture {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            #[cfg(windows)]
            self.capture.request_close();
            ctx.request_repaint();
        } else if minimize_capture {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            #[cfg(windows)]
            {
                self.capture.tray_minimized = true;
            }
        } else if ctx.input(|i| i.viewport().close_requested()) && self.document_blocked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.status = if self.strip.is_some() {
                "请先退出连续阅读"
            } else if self.tabs.previewing() {
                "请先关闭快速预览"
            } else if self.library.open() {
                "请先关闭图片库"
            } else if self.desk.is_some() {
                "请先关闭图片工具箱"
            } else if self.batch.is_some() {
                "请先完成或取消批量处理，再关闭窗口"
            } else {
                "请先完成或取消重命名，再关闭窗口"
            }
            .into();
        } else if ctx.input(|i| i.viewport().close_requested()) && !self.unsaved() {
            self.update_normal_exit = true;
        }
        if ctx.input(|i| i.viewport().close_requested())
            && !closing_capture
            && !self.document_blocked()
            && !self.close_approved
            && self.unsaved()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.request_intent(PendingIntent::Close, &ctx);
        }
        let more_was_open = self.more_open;
        if self.restore_more_focus {
            ctx.request_repaint();
        }
        if self.restore_more_focus
            && !self.more_open
            && ctx.memory(|memory| memory.top_modal_layer().is_none())
        {
            ctx.memory_mut(|memory| memory.request_focus(viewer_ui::icon_id(Icon::More)));
            self.restore_more_focus = false;
        }
        #[cfg(windows)]
        self.capture_tick(&ctx);
        if !self.dialog_open()
            && !self.loading
            && self.work.is_none()
            && let Some((name, pixels)) = self.stickers.take_for_editor()
        {
            self.open_result(name, pixels, &ctx);
        }
        if !self.capture_running() {
            self.viewer_shortcuts(&ctx);
        }
        if !self.dialog_open() {
            let mut paths = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .take(25)
                    .map(|f| f.path().to_path_buf())
                    .collect::<Vec<_>>()
            });
            if paths.len() > 1 {
                self.tab_command(tab_ui::Command::Add(paths), &ctx);
            } else if let Some(path) = paths.pop() {
                self.open(path);
            }
        }
        self.update_preview(&ctx);
        let dialog_open = self.dialog_open();
        let now = ctx.input(|i| i.time);
        self.update_browsing(&ctx, now, dialog_open);
        let viewport_bottom = ctx.viewport_rect().bottom();
        let interacting = ctx.input(|i| {
            i.pointer.delta() != Vec2::ZERO
                || i.events
                    .iter()
                    .any(|e| matches!(e, egui::Event::Key { pressed: true, .. }))
        }) || ctx.input(|i| {
            i.pointer
                .hover_pos()
                .is_some_and(|p| p.y >= viewport_bottom - 60.0)
        });
        let pinned = dialog_open
            || self.more_open
            || egui::Popup::is_any_open(&ctx)
            || self.editing
            || self.info_open
            || ctx.memory(|m| m.focused().is_some());
        if interacting || pinned || !self.fullscreen {
            self.fullscreen_activity = now;
        }
        self.toolbar_hidden = self.fullscreen && !pinned && now - self.fullscreen_activity >= 1.8;
        if self.fullscreen && !self.toolbar_hidden && !pinned {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(
                (1.8 - (now - self.fullscreen_activity)).max(0.01),
            ));
        }
        self.window_chrome(ui);
        self.tab_strip(ui, dialog_open);
        self.viewer_panes(ui, dialog_open);
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                let area = ui.available_rect_before_wrap();
                if !self.comparison_canvas(ui) {
                    self.canvas(ui);
                }
                let current_area = self.canvas_viewport.unwrap_or(area);
                if !self.reader.active() {
                    self.ai_canvas_overlay(ui, current_area);
                }
                self.reference_badge(ui, area);
                let load_feedback = self.load_feedback(Instant::now());
                let busy = load_feedback.is_some() || !self.loading && self.work.is_some();
                if busy
                    || !self.loading
                        && self
                            .notice_until
                            .is_some_and(|until| Instant::now() < until)
                {
                    let rect = Rect::from_center_size(
                        area.center_bottom() - Vec2::new(0.0, 25.0),
                        Vec2::new(area.width().min(420.0) - 24.0, 34.0),
                    );
                    ui.painter().rect_filled(rect, 7.0, colors.popover);
                    let cancel_rect = Rect::from_center_size(
                        Pos2::new(rect.right() - 18.0, rect.center().y),
                        Vec2::splat(viewer_ui::ACTION_SIZE),
                    );
                    let text_rect = Rect::from_min_max(
                        rect.min + Vec2::new(8.0, 0.0),
                        Pos2::new(
                            if busy {
                                cancel_rect.left() - 4.0
                            } else {
                                rect.right() - 8.0
                            },
                            rect.bottom(),
                        ),
                    );
                    let status = load_feedback.as_deref().unwrap_or(&self.status);
                    ui.put(text_rect, egui::Label::new(status).truncate())
                        .on_hover_text(status);
                    if busy
                        && ui
                            .put(cancel_rect, CompactAction::new(Icon::Close, "取消当前操作"))
                            .clicked()
                    {
                        self.load_cancel.cancel();
                        if let Some(work) = &self.work {
                            work.cancel.cancel();
                        }
                    }
                }
            });
        self.more_menu(&ctx);
        if more_was_open && !self.more_open {
            self.restore_more_focus = !self.dialog_open();
            ctx.request_repaint();
        }
        if let Some(name) = self
            .smoke
            .as_ref()
            .filter(|s| s.isolated_input && s.state_prepared && s.tool_frames == 0)
            .and_then(|s| s.tool.clone())
        {
            match name.as_str() {
                #[cfg(windows)]
                "capture" | "capture-history" | "capture-settings" => {
                    self.preview_capture_panel(&name)
                }
                #[cfg(windows)]
                "tray" => self.probe_tray(frame, &ctx),
                #[cfg(windows)]
                "native-pin" => self.probe_capture(frame, &ctx),
                #[cfg(windows)]
                "pin-limit" => self.preview_pin_limit(&ctx),
                #[cfg(windows)]
                "overlay" | "overlay-mark" | "overlay-brush" | "lens" | "overlay-text"
                | "overlay-copy" | "overlay-codes" | "overlay-no-code" => {
                    self.preview_overlay(&ctx, &name)
                }
                "detail" => self.actual_pixels(),
                "sticker-menu" | "roll" | "roll-x" | "formats" => (),
                "brush" => self.open_brush(),
                "reading" => self.start_strip(&ctx),
                "commands" => self.search_tools(),
                "keys" => self.settings_page = Some(settings_ui::Page::Keyboard),
                "help" => self.settings_page = Some(settings_ui::Page::Help),
                "tabs" => self.preview_tabs(),
                "peek" => self.peek(self.position, &ctx),
                "library" => self.show_library(&ctx, false),
                "compare" | "wipe" | "blend" | "diff" => {
                    if !self.comparison.active() {
                        self.pin_comparison(&ctx);
                    }
                    self.comparison.layers.mode = match name.as_str() {
                        "wipe" => 1,
                        "blend" => 2,
                        "diff" => 3,
                        _ => 0,
                    };
                }
                _ => self.tool_smoke(ui, &name),
            }
        }
        self.dialogs(&ctx);
        #[cfg(windows)]
        if let Some(preview) = &mut self.capture.overlay_preview
            && let Err(error) = preview.show(&ctx)
        {
            self.error = Some(error.to_string());
        }
        #[cfg(windows)]
        self.scroll_smoke(&ctx);
        self.window_edges(&ctx);
        for tile in self.stickers.show(self.frames) {
            self.retired_texture_reservations
                .push((self.frames + 2, tile._reservation));
            self.retired_displays.push((self.frames + 2, tile._display));
        }
        if let Some(error) = self.stickers.take_error() {
            self.error = Some(error);
        }
        if !ctx.input(|input| input.pointer.primary_down()) {
            self.more_trigger_release_blocked = false;
        }
        let waiting_for_canvas = self.difference_pending() || self.tabs.loading_preview();
        if let Some(smoke) = &mut self.smoke {
            if smoke.destroy_device
                && (!smoke.destroy_during_export
                    || (self.format == ExportFormat::Jpeg && self.work.is_some()))
                && !smoke.fault_requested
                && !self.loading
                && self.loaded.is_some()
                && self.frames >= 2
                && let Some(state) = frame.wgpu_render_state()
            {
                smoke.fault_requested = true;
                let device = state.device.clone();
                let wake = ctx.clone();
                let directory = smoke.directory.clone();
                let report = serde_json::json!({"adapter":self.adapter,"original_sha256":self.loaded.as_ref().unwrap().source_sha256,"frames":self.frames,"controlled_logical_device_destroy":true,"export_in_flight":self.work.is_some(),"export_format":format!("{:?}",self.format)});
                let _ = std::fs::write(
                    directory.join("gpu-loss-ready.json"),
                    serde_json::to_vec_pretty(&report).unwrap_or_default(),
                );
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    device.destroy();
                    let _ = device.poll(wgpu::PollType::Poll);
                    wake.request_repaint();
                });
            }
            let mut ready = true;
            if smoke.tool.is_some() && smoke.isolated_input && smoke.state_prepared {
                smoke.tool_frames += 1;
                let detail_ready = smoke.tool.as_deref() != Some("detail")
                    || self.detail.visible()
                    || self.detail.error().is_some()
                    || self.error.is_some();
                #[cfg(windows)]
                let detail_ready = detail_ready
                    && self
                        .capture
                        .overlay_preview
                        .as_ref()
                        .is_none_or(|preview| preview.settled())
                    && !self.capture.gallery_loading()
                    && (smoke.tool.as_deref() != Some("tray") || !self.capture.tray_minimized)
                    && (smoke.tool.as_deref() != Some("native-pin") || !self.capture.busy());
                let idle = detail_ready
                    && !waiting_for_canvas
                    && self.desk.as_ref().is_none_or(|d| !d.busy());
                if !idle {
                    smoke.tool_settled = None;
                }
                ready = idle
                    && smoke
                        .tool_settled
                        .get_or_insert_with(Instant::now)
                        .elapsed()
                        >= std::time::Duration::from_millis(480);
                if !ready {
                    ctx.request_repaint_after(std::time::Duration::from_millis(55));
                }
            }
            let sources_ready =
                ready && (!smoke.show_info || self.evidence.is_some() || self.loaded.is_none());
            let sources_ready = sources_ready
                && (!smoke.jpeg_preview || self.preview_texture.is_some())
                && !self.directory_scanning
                && self.levels.pending.is_none()
                && self.thumbnail_busy.is_none()
                && (!smoke.alpha_view
                    || self.inspector.alpha_ready()
                    || !self.inspector.diagnostics()["error"].is_null())
                && smoke.feature_stage == 2;
            let sources_ready = sources_ready
                && (self.stickers.smoke_ready() || self.error.is_some())
                && (!smoke.show_context_menu
                    || smoke.context_menu_started.is_some_and(|started| {
                        started.elapsed() >= std::time::Duration::from_millis(250)
                    }));
            let idle_ready = if smoke.idle_seconds > 0
                && !self.loading
                && sources_ready
                && self.frames >= 2
                && (smoke.workflow_image.is_none() || smoke.workflow_result.is_some())
            {
                if smoke.idle_start.is_none() {
                    smoke.idle_start = Some((Instant::now(), self.frames));
                    smoke.idle_focus_start = Some(ctx.input(|i| i.raw.focused));
                    let wake = ctx.clone();
                    let signal = smoke.idle_wake.clone();
                    let seconds = smoke.idle_seconds;
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_secs(seconds));
                        log::info!("smoke one-shot idle wake fired");
                        signal.store(true, std::sync::atomic::Ordering::Release);
                        wake.send_viewport_cmd(egui::ViewportCommand::Focus);
                        wake.request_repaint();
                    });
                }
                let (started, frame) = smoke.idle_start.unwrap();
                let duration = std::time::Duration::from_secs(smoke.idle_seconds);
                if started.elapsed() >= duration
                    && smoke.idle_wake.load(std::sync::atomic::Ordering::Acquire)
                {
                    smoke.idle_frames = Some(self.frames - frame);
                    true
                } else {
                    false
                }
            } else {
                smoke.idle_seconds == 0
            };
            if !self.loading
                && self.frames >= 2
                && sources_ready
                && idle_ready
                && smoke.root_reply.is_none()
                && !smoke.destroy_device
                && (smoke.workflow_image.is_none() || smoke.workflow_result.is_some())
            {
                let (tx, rx) = mpsc::sync_channel(1);
                smoke.root_reply = Some(rx);
                capture_viewport(&ctx, frame, egui::UserData::new(RootCapture(tx)));
            }
            if smoke.show_sticker && !self.loading {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        if self.ai.is_busy() {
            // Commands can start a scan/import during UI, after this frame's logic ran.
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        // No periodic repaint while idle. Poll AI only while a bounded job is active.
    }
    fn on_exit(&mut self) {
        let conditions = light_image_tool::updater::client::ExitConditions {
            unsaved: self.unsaved() && !self.close_approved,
            exporting: self.work.is_some(),
            modal: self.capture_modal()
                || self.settings_page.is_some()
                || self.pending_intent.is_some()
                || self.document_blocked()
                || self.export_dialog
                || self.extract_dialog
                || self.ai_view.confirm.is_some()
                || self.update_modal_open,
            workers_active: false,
            other_instances: false,
        };
        #[cfg(windows)]
        {
            self.capture = Default::default();
        }
        self.model_updater.shutdown();
        self.shutdown_background();
        drop(self.update_health_probe.take());
        if self.update_normal_exit
            && self.update_shutdown_observed
            && !light_image_tool::updater::platform::session_ending()
            && let Err(error) = self.updater.record_exit(
                &conditions,
                light_image_tool::updater::client::ExitReason::NormalUserExit,
            )
        {
            log::info!("退出安装暂缓：{error}");
        }
        log::info!(
            "shutdown: frames={} elapsed_s={:.3}",
            self.frames,
            self.start.elapsed().as_secs_f64()
        );
    }
}

impl Drop for ImageApp {
    fn drop(&mut self) {
        self.shutdown_background();
    }
}

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "app_keyboard_tests.rs"]
mod keyboard_tests;
