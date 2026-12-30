//! The toolbox shares one modal, one task owner and one preview. All results
//! are copies until the user chooses where to put them.
use super::*;
use dialog_ui::{Dialog, Metrics, Tone, action, note};
use egui::{RichText, Ui};
use light_image_tool::{
    Result,
    clipboard::{ClipboardAdapter, SelectionText},
    memory::Pixels,
    recognition::{
        self, Document, Mode, Source, Zone, index,
        models::{self, Component},
        office,
    },
};
use std::sync::Mutex;
use tasks::Task;
#[path = "desk/arrange.rs"]
mod arrange;
#[path = "desk/office.rs"]
mod documents;
#[path = "desk/draw.rs"]
mod draw;
#[path = "desk/language.rs"]
mod language;
#[path = "desk/photos.rs"]
mod photos;
#[path = "desk/search.rs"]
mod search;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    Office,
    Find,
    Privacy,
    Translate,
    Qr,
    Markup,
    Tone,
    Scan,
    Matte,
    Watermark,
    Arrange,
    Pdf,
    History,
    Components,
}
pub(super) const PAGES: &[(Page, &str, Icon)] = &[
    (Page::Office, "文字与表格", Icon::ReadText),
    (Page::Find, "批量识别", Icon::List),
    (Page::Privacy, "信息与遮盖", Icon::Region),
    (Page::Translate, "离线翻译", Icon::Flip),
    (Page::Qr, "生成二维码", Icon::Qr),
    (Page::Markup, "图层标注", Icon::Rename),
    (Page::Tone, "颜色调整", Icon::Theme),
    (Page::Scan, "扫描校正", Icon::Fit),
    (Page::Matte, "主体抠图", Icon::Crop),
    (Page::Watermark, "添加水印", Icon::Copy),
    (Page::Arrange, "图片拼接", Icon::Plus),
    (Page::Pdf, "合成 PDF", Icon::Export),
    (Page::History, "编辑记录", Icon::Undo),
    (Page::Components, "离线组件", Icon::Settings),
];
enum Output {
    Image(&'static str, Pixels),
    Document(Document),
    Book(index::Book),
    Translation(String),
    Notice(String),
    Delivered(CopyKind, String),
    Logo(Arc<Pixels>),
    Cleared,
}
type Progress = Arc<Mutex<String>>;
#[derive(Clone, Copy)]
enum CopyKind {
    Text,
    Table,
    Preview,
    Other,
}
#[derive(Clone, Copy)]
enum Leave {
    Exit,
    Switch(Page),
}
#[derive(Default)]
struct Draft {
    text: bool,
    table: std::collections::BTreeSet<usize>,
    preview_saved: bool,
    saved_board: u64,
    pending: Option<Leave>,
}
pub(super) struct Desk {
    page: Page,
    draft: Draft,
    source: Option<Arc<Pixels>>,
    tiles: Vec<Tile>,
    screen: screen_ui::Screen,
    current: Option<PathBuf>,
    job: Option<Task<Output>>,
    message: String,
    failed: bool,
    progress: Progress,
    preview: Option<(&'static str, Arc<Pixels>, Vec<Tile>)>,
    book: Arc<index::Book>,
    query: String,
    matches: Vec<(usize, String)>,
    jump: Option<PendingIntent>,
    confirming: bool,
    doc: Option<Document>,
    corrected: String,
    table: Vec<Vec<String>>,
    table_selection: Vec<bool>,
    fields: Vec<office::Finding>,
    layout: usize,
    source_text: String,
    translation: String,
    to_chinese: bool,
    qr: String,
    size: u32,
    edge: i32,
    board: markup::Board,
    photo: photos::Photo,
    arrange: arrange::Files,
    edits: Vec<(isize, String)>,
    goto: Option<isize>,
    commit: bool,
    editable: bool,
    stamp: Option<light_image_tool::studio::watermark::Stamp>,
    isolated: bool,
    height: f32,
}
impl ImageApp {
    pub(super) fn show_desk(&mut self, ctx: &egui::Context, page: Page) {
        if self.dialog_open() || self.loading || self.work.is_some() {
            return;
        }
        self.browse.running = false;
        self.loader.cancel_prefetch();
        if let Some(play) = &mut self.playback {
            play.manual_paused = true;
            play.clock.pause();
        }
        let mut desk = Desk {
            page,
            draft: Draft::default(),
            source: self.pixels.clone(),
            tiles: self.tiles.clone(),
            screen: Default::default(),
            current: self.current_file_path(),
            job: None,
            message: String::new(),
            failed: false,
            progress: Progress::default(),
            preview: None,
            book: self.text_index.clone(),
            query: String::new(),
            matches: vec![],
            jump: None,
            confirming: false,
            doc: None,
            corrected: String::new(),
            table: vec![],
            table_selection: vec![],
            fields: vec![],
            layout: 0,
            source_text: String::new(),
            translation: String::new(),
            to_chinese: true,
            qr: String::new(),
            size: 640,
            edge: 0,
            board: markup::Board::default(),
            height: 420.,
            photo: Default::default(),
            arrange: arrange::Files::new(self.current_file_path()),
            edits: self.history_rows(),
            goto: None,
            commit: false,
            editable: self.pixels.is_some() && self.color_managed() && self.playback.is_none(),
            stamp: None,
            isolated: self.smoke.as_ref().is_some_and(|s| s.isolated_input),
        };
        if let Some((doc, text)) = self.pixels.as_ref().and_then(|p| self.reader.for_tools(p)) {
            desk.receive(doc, Some(text));
        }
        desk.search();
        self.desk = Some(desk);
        self.more_open = false;
        egui::Popup::close_all(ctx);
        ctx.request_repaint();
    }
    pub(super) fn tool_smoke(&mut self, ui: &mut Ui, name: &str) {
        let Some((page, _, _)) = PAGES
            .iter()
            .find(|(page, _, _)| format!("{page:?}").eq_ignore_ascii_case(name))
        else {
            self.error = Some("未找到静态预览页面".into());
            return;
        };
        self.show_desk(ui.ctx(), *page);
        if *page == Page::Markup
            && let Some(desk) = self.desk.as_mut()
        {
            desk.board.choose(markup::Tool::Pen);
        }
        if matches!(page, Page::Office | Page::Privacy | Page::Translate)
            && let Some(desk) = self.desk.as_mut()
        {
            desk.read(ui);
        }
    }
    pub(super) fn desk_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut desk) = self.desk.take() else {
            return;
        };
        desk.poll(ctx);
        self.text_index = desk.book.clone();
        if !desk.request_exit(ctx) {
            self.desk = Some(desk);
            return;
        }
        if let Some(step) = desk.goto {
            self.jump_edit(ctx, step);
            return;
        }
        if let Some(stamp) = desk.stamp.take() {
            self.stamped_batch(ctx, stamp);
            return;
        }
        if desk.commit
            && let Some((name, image, _)) = &desk.preview
        {
            if let Err(e) = self.commit_pixels(image.clone(), name, ctx) {
                desk.commit = false;
                desk.fail(e);
                self.desk = Some(desk);
            } else {
                self.toast(ctx, format!("{name}已应用，可按 Ctrl+Z 撤销"));
            }
            return;
        }
        if let Some(intent) = desk.jump.take() {
            self.request_intent(intent, ctx);
        }
    }
}
fn section(ui: &mut Ui, title: &str) {
    let p = app_theme::palette(ui.ctx());
    ui.label(
        RichText::new(title)
            .font(app_theme::emphasis(ui.ctx(), 16.))
            .color(p.text),
    );
}
fn minor(ui: &mut Ui, label: &str) -> bool {
    action(ui, Tone::Secondary, label, true).clicked()
}
fn primary(ui: &mut Ui, label: &str, enabled: bool) -> bool {
    action(ui, Tone::Primary, label, enabled).clicked()
}
fn picture(
    ui: &mut Ui,
    screen: &mut screen_ui::Screen,
    tiles: &[Tile],
    pixels: &Arc<Pixels>,
    h: f32,
    draw: bool,
) -> (selection::Map, egui::Response) {
    let p = app_theme::palette(ui.ctx());
    let (base, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), h.max(60.)),
        egui::Sense::hover(),
    );
    ui.painter().rect_filled(base, 9., p.canvas);
    let size = Vec2::new(pixels.width() as f32, pixels.height() as f32);
    let fit = base.shrink(8.).size() / size;
    let rect = Rect::from_center_size(base.center(), size * fit.x.min(fit.y));
    if tiles.first().is_some_and(|t| t._display.has_alpha) {
        let painter = ui.painter_at(rect);
        let step = 13.;
        for row in 0..(rect.height() / step).ceil() as i32 {
            for col in 0..(rect.width() / step).ceil() as i32 {
                let fill = if (row + col) % 2 == 0 {
                    p.panel
                } else {
                    p.border
                };
                painter.rect_filled(
                    Rect::from_min_size(
                        rect.min + Vec2::new(col as f32, row as f32) * step,
                        Vec2::splat(step),
                    ),
                    0.,
                    fill,
                );
            }
        }
    }
    let preview = screen.for_view(
        ui.ctx(),
        &light_image_tool::recognition::Source::Image(pixels.clone()),
        rect,
        tiles,
    );
    tasks::paint(ui, preview, rect);
    let res = ui.interact(
        rect,
        ui.next_auto_id().with("preview"),
        if draw {
            egui::Sense::click_and_drag()
        } else {
            egui::Sense::hover()
        },
    );
    (
        selection::Map {
            rect,
            size: pixels.dimensions().into(),
        },
        res,
    )
}
impl Desk {
    fn leaving_edits(&self) -> bool {
        let applying = self.commit || matches!(self.jump, Some(PendingIntent::Generated(..)));
        self.draft.text
            || !self.draft.table.is_empty()
            || (!applying && self.preview.is_some() && !self.draft.preview_saved)
            || (!(applying && self.page == Page::Markup)
                && !self.board.empty()
                && self.board.revision() != self.draft.saved_board)
    }

    fn resolve_leave(&mut self, leave: Leave, discard: bool) -> bool {
        self.draft.pending = None;
        if !discard {
            self.stamp = None;
            self.goto = None;
            self.commit = false;
            self.jump = None;
            return false;
        }
        if let Leave::Switch(page) = leave {
            self.preview = None;
            self.switch(page);
            return false;
        }
        true
    }

    fn request_exit(&mut self, ctx: &egui::Context) -> bool {
        if let Some(leave) = self.draft.pending {
            let switching = matches!(leave, Leave::Switch(_));
            let out = Dialog::new(
                "tools-discard",
                Icon::Close,
                if switching {
                    "放弃这次预览？"
                } else {
                    "还有未保存的内容"
                },
                432.,
            )
            .danger()
            .show(ctx, |ui, layout| {
                note(
                    ui,
                    if switching {
                        "切换工具会关闭当前预览。可以先返回，复制图片或另存为副本。"
                    } else if self.draft.text || !self.draft.table.is_empty() {
                        "校正后的文字或表格还没有复制或导出。离开后，未保存的修改将丢失。"
                    } else {
                        "图层标注或预览还没有保存。请先返回应用编辑、复制图片或另存为副本。"
                    },
                );
                layout.footer(ui);
                dialog_ui::right(ui, |ui| {
                    let lost = action(ui, Tone::Danger, "放弃并继续", true).clicked();
                    let stay = minor(ui, "返回调整");
                    (lost, stay)
                })
            });
            if out.inner.0 || out.inner.1 || out.dismissed || out.cancel_requested {
                ctx.request_repaint();
                return self.resolve_leave(leave, out.inner.0);
            }
            return false;
        }
        let busy = self.busy();
        let out = Dialog::new("image-tools", Icon::Filter, "图片工具箱", 1050.)
            .busy(busy)
            .show(ctx, |ui, layout| {
                self.height = (layout.body_limit - 8.).clamp(260., 546.);
                layout.body(ui, "tools-body", |ui| {
                    ui.add_enabled_ui(!busy, |ui| self.content(ui, layout));
                });
                layout.footer(ui);
                self.footer(ui)
            });
        if self.draft.pending.is_some() {
            ctx.request_repaint();
            return false;
        }
        let leaving = out.inner
            || out.dismissed
            || out.cancel_requested
            || self.commit
            || self.jump.is_some()
            || self.goto.is_some()
            || self.stamp.is_some();
        if !leaving || self.busy() {
            return false;
        }
        if self.leaving_edits() {
            self.draft.pending = Some(Leave::Exit);
            ctx.request_repaint();
            return false;
        }
        true
    }

    pub(super) fn busy(&self) -> bool {
        self.job.is_some()
    }
    pub(super) fn smoke_report(&self) -> serde_json::Value {
        serde_json::json!({
            "page": format!("{:?}", self.page),
            "busy": self.busy(),
            "failed": self.failed,
            "lines": self.doc.as_ref().map_or(0, |doc| doc.lines.len()),
            "table_rows": self.table.len(),
            "fields": self.fields.len(),
            "preview": self.preview.is_some()
        })
    }
    fn start(
        &mut self,
        ui: &Ui,
        what: &str,
        run: impl FnOnce(&Cancellation) -> Result<Output> + Send + 'static,
    ) {
        if self.job.is_some() {
            return;
        }
        self.failed = false;
        self.message.clear();
        *self.progress.lock().unwrap_or_else(|p| p.into_inner()) = what.into();
        self.job = Some(Task::spawn(ui.ctx(), run));
    }
    fn fail(&mut self, msg: impl ToString) {
        self.failed = true;
        self.message = msg.to_string();
    }
    fn poll(&mut self, ctx: &egui::Context) {
        let Some(result) = self.job.as_ref().and_then(|j| j.poll(ctx)) else {
            return;
        };
        self.job = None;
        match result {
            Ok(Output::Notice(msg)) => self.message = msg,
            Ok(Output::Delivered(kind, msg)) => {
                self.message = msg;
                match kind {
                    CopyKind::Text => self.draft.text = false,
                    CopyKind::Table => self.mark_exported_rows(),
                    CopyKind::Preview => {
                        self.draft.preview_saved = true;
                        if self.page == Page::Markup {
                            self.draft.saved_board = self.board.revision();
                        }
                    }
                    CopyKind::Other => (),
                }
            }
            Ok(Output::Logo(img)) => {
                self.photo.logo = Some(img);
                self.message = "图片水印已载入".into();
            }
            Ok(Output::Image(label, pixels)) => {
                let pixels = Arc::new(pixels);
                match tasks::tiles(ctx, &pixels) {
                    Ok(tiles) => {
                        self.draft.preview_saved = false;
                        self.preview = Some((label, pixels, tiles));
                    }
                    Err(e) => self.fail(e),
                }
            }
            Ok(Output::Translation(text)) => self.translation = text,
            Ok(Output::Document(doc)) => self.receive(doc, None),
            Ok(Output::Book(book)) => {
                self.book = Arc::new(book);
                self.search();
            }
            Ok(Output::Cleared) => {
                self.book = Arc::default();
                self.search();
                self.message = "已清空识别索引".into();
            }
            Err(ToolError::Cancelled) => self.message = "已取消".into(),
            Err(e) => self.fail(e),
        }
        ctx.request_repaint();
    }
    fn copy(&mut self, ui: &Ui, text: String) {
        let isolated = self.isolated;
        let kind = match (self.page, self.layout) {
            (Page::Office, 0) => CopyKind::Table,
            (Page::Office, 1) => CopyKind::Text,
            _ => CopyKind::Other,
        };
        self.start(ui, "正在复制", move |t| {
            let s = SelectionText::new(&text).map_err(|e| ToolError::Invalid(e.to_string()))?;
            if !isolated {
                ClipboardAdapter::new()
                    .copy_selection(&s, t)
                    .map_err(|e| ToolError::Invalid(e.to_string()))?;
            }
            Ok(Output::Delivered(
                kind,
                format!("已复制 {} 个字符", text.chars().count()),
            ))
        });
    }
    fn switch(&mut self, page: Page) {
        if self.page == page {
            return;
        }
        if self.preview.is_some() && !self.draft.preview_saved {
            self.draft.pending = Some(Leave::Switch(page));
            return;
        }
        self.page = page;
        self.message.clear();
        self.failed = false;
        self.confirming = false;
        self.preview = None;
    }
    fn content(&mut self, ui: &mut Ui, layout: Metrics) {
        ui.spacing_mut().item_spacing = Vec2::new(8., 9.);
        ui.spacing_mut().interact_size.y = 33.;
        let narrow = layout.compact || ui.available_width() < 720.;
        if narrow {
            egui::ComboBox::from_id_salt("page")
                .width(ui.available_width())
                .selected_text(PAGES.iter().find(|entry| entry.0 == self.page).unwrap().1)
                .show_ui(ui, |ui| {
                    for &(id, label, _) in PAGES {
                        if ui.selectable_label(self.page == id, label).clicked() {
                            self.switch(id);
                        }
                    }
                });
            self.page_body(ui);
        } else {
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(142., self.height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(142.);
                        ui.spacing_mut().item_spacing.y = 3.;
                        ui.spacing_mut().interact_size.y = 32.;
                        egui::ScrollArea::vertical()
                            .id_salt("rail")
                            .max_height(self.height)
                            .show(ui, |ui| {
                                for &(id, label, icon) in PAGES {
                                    if matches!(id, Page::Markup | Page::History) {
                                        ui.add_space(6.);
                                        ui.separator();
                                        ui.add_space(6.);
                                    }
                                    let style = if id == self.page {
                                        controls::Style::Active
                                    } else {
                                        controls::Style::Quiet
                                    };
                                    if controls::button(
                                        ui,
                                        &format!("tool_page_{id:?}"),
                                        label,
                                        Some(icon),
                                        style,
                                        132.,
                                    )
                                    .clicked()
                                    {
                                        self.switch(id);
                                    }
                                }
                            });
                    },
                );
                let p = app_theme::palette(ui.ctx());
                let (line, _) =
                    ui.allocate_exact_size(Vec2::new(1., self.height), egui::Sense::hover());
                ui.painter().rect_filled(line, 0., p.separator);
                ui.add_space(5.);
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), self.height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_min_height(self.height);
                        self.page_body(ui);
                    },
                );
            });
        }
    }
    fn page_body(&mut self, ui: &mut Ui) {
        ui.push_id(self.page as u8, |ui| {
            if let Some((name, image, tiles)) = &self.preview {
                let mut back = false;
                ui.horizontal_wrapped(|ui| {
                    back = minor(ui, "返回调整");
                    section(ui, name);
                    note(ui, format!("{} × {} px", image.width(), image.height()));
                });
                picture(ui, &mut self.screen, tiles, image, self.height - 52., false);
                if back {
                    self.preview = None;
                    self.message.clear();
                }
                return;
            }
            match self.page {
                Page::Find => self.find_ui(ui),
                Page::Office | Page::Privacy => self.office_ui(ui),
                Page::Translate => self.translate_ui(ui),
                Page::Qr => self.qr_ui(ui),
                Page::Markup => self.draw_ui(ui),
                Page::Tone => self.color_ui(ui),
                Page::Scan => self.scan_ui(ui),
                Page::Watermark => self.stamp_ui(ui),
                Page::Arrange | Page::Pdf => self.arrange_ui(ui),
                Page::History => self.history_ui(ui),
                Page::Matte => self.matte_ui(ui),
                Page::Components => self.components_ui(ui),
            }
        });
    }
    fn footer(&mut self, ui: &mut Ui) -> bool {
        let p = app_theme::palette(ui.ctx());
        dialog_ui::right(ui, |ui| {
            if let Some(job) = &self.job {
                if minor(ui, "取消任务") {
                    job.cancel();
                }
                ui.spinner();
                let progress = self
                    .progress
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                ui.add(egui::Label::new(progress).truncate());
                return false;
            }
            if let Some((label, pixels, _)) = self.preview.as_ref() {
                let (name, src) = (*label, pixels.clone());
                let apply = self.editable
                    && matches!(
                        self.page,
                        Page::Tone
                            | Page::Markup
                            | Page::Scan
                            | Page::Watermark
                            | Page::Matte
                            | Page::Privacy
                            | Page::Translate
                    );
                if primary(
                    ui,
                    if apply {
                        "应用编辑"
                    } else {
                        "打开副本"
                    },
                    true,
                ) {
                    if apply {
                        self.commit = true;
                    } else {
                        self.jump = Some(PendingIntent::Generated(
                            name.into(),
                            tasks::Generated(src.clone()),
                        ));
                    }
                }
                if minor(ui, "另存为")
                    && let Some(path) = tasks::destination(name)
                {
                    self.start(ui, "正在保存副本", move |t| {
                        let file = tasks::save(&src, path, t)?;
                        Ok(Output::Delivered(
                            CopyKind::Preview,
                            format!("已保存到 {}", file.display()),
                        ))
                    });
                } else if ui.available_width() > 90. && minor(ui, "复制图片") {
                    let isolated = self.isolated;
                    self.start(ui, "正在复制", move |t| {
                        if !isolated {
                            tasks::copy(&src, t)?;
                        }
                        Ok(Output::Delivered(CopyKind::Preview, "已复制图片".into()))
                    });
                }
            } else {
                if minor(ui, "关闭") {
                    return true;
                }
                if self.page == Page::Office && self.layout == 0 && !self.table.is_empty() {
                    let ready = self.table_selection.contains(&true);
                    let label = if ui.available_width() < 116. {
                        "复制"
                    } else {
                        "复制到 Excel"
                    };
                    if primary(ui, label, ready) {
                        self.copy(ui, self.selected_tsv());
                    }
                    if ui.ctx().viewport_rect().width() >= 345.
                        && ui.add_enabled_ui(ready, |ui| minor(ui, "导出 TSV")).inner
                    {
                        self.export_text(ui, "tsv", self.selected_tsv());
                    }
                }
            }
            let msg = if self.message.is_empty() {
                "在本机处理，保留原文件"
            } else {
                &self.message
            };
            if ui.available_width() > 48. {
                ui.add(
                    egui::Label::new(RichText::new(msg).size(13.).color(if self.failed {
                        p.error
                    } else {
                        p.muted
                    }))
                    .truncate(),
                )
                .on_hover_text(msg);
            }
            false
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desk() -> Desk {
        let ctx = egui::Context::default();
        let mut app = ImageApp::from_context(ctx.clone(), "desk-test".into(), None, None);
        app.show_desk(&ctx, Page::Office);
        app.desk.take().unwrap()
    }

    #[test]
    fn partial_table_copy_skips_the_title_and_retains_undelivered_edits() {
        let mut desk = desk();
        desk.table = vec![
            vec!["核对表".into(), "  ".into()],
            vec!["订单号".into(), "数量".into()],
            vec!["0001".into(), "42".into()],
            vec!["脚注".into(), "".into()],
        ];
        desk.table_selection = vec![true; 4];
        desk.draft.table.extend([0, 2]);
        desk.only_complete_rows();
        assert_eq!(desk.selected_tsv(), "订单号\t数量\r\n'0001\t42");
        desk.mark_exported_rows();
        assert!(desk.leaving_edits());
        assert_eq!(desk.draft.table.into_iter().collect::<Vec<_>>(), vec![0]);
    }

    #[test]
    fn aborting_discard_keeps_both_corrections_and_drops_deferred_navigation() {
        let mut desk = desk();
        assert!(!desk.leaving_edits());
        desk.corrected = "保留校正".into();
        desk.table = vec![vec!["修改后的单元格".into()]];
        desk.draft.text = true;
        desk.draft.table.insert(0);
        desk.switch(Page::History);
        desk.goto = Some(-1);
        assert!(desk.leaving_edits());
        desk.draft.pending = Some(Leave::Exit);
        assert!(!desk.resolve_leave(Leave::Exit, false));
        assert_eq!(desk.goto, None);
        assert!(desk.draft.pending.is_none());
        assert!(desk.leaving_edits());
        assert_eq!(desk.corrected, "保留校正");
        assert_eq!(desk.table[0][0], "修改后的单元格");
        assert!(desk.resolve_leave(Leave::Exit, true));
    }

    #[test]
    fn preview_is_kept_until_switch_is_confirmed_or_copy_succeeds() {
        let mut desk = desk();
        desk.switch(Page::Tone);
        let image = Arc::new(Pixels::from_image(image::RgbaImage::new(2, 2)).unwrap());
        desk.preview = Some(("调色预览", image, vec![]));
        assert!(desk.leaving_edits());
        desk.switch(Page::Watermark);
        assert_eq!(desk.page, Page::Tone);
        let pending = desk.draft.pending.unwrap();
        assert!(!desk.resolve_leave(pending, false));
        assert!(desk.preview.is_some());
        desk.commit = true;
        assert!(!desk.leaving_edits());
        desk.commit = false;
        desk.draft.preview_saved = true;
        assert!(!desk.leaving_edits());
        desk.switch(Page::Watermark);
        assert_eq!(desk.page, Page::Watermark);
        assert!(desk.preview.is_none());
    }
}
