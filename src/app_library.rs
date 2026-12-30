//! The library is local and opt-in. A directory scan only suggests pairs.
//! It never selects a file for deletion or changes the user's folder.
use super::*;
use dialog_ui::{Dialog, Tone, action, note};
use egui::Ui;
use light_image_tool::{
    Result,
    library::{Label, List, Record, Store, Transfer, duplicates},
};
use std::{
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};
use tasks::Task;

#[path = "library_ui/panel.rs"]
mod panel;
#[path = "library_ui/transfers.rs"]
mod transfers;

#[derive(Default)]
pub(super) struct Library {
    panel: Option<Box<Panel>>,
    recording: Option<Task<()>>,
    recent: Option<PathBuf>,
}
impl Library {
    pub fn open(&self) -> bool {
        self.panel.is_some()
    }
}
#[derive(Default)]
struct Panel {
    db: Option<PathBuf>,
    section: usize,
    catalog: List,
    filter: String,
    starred: bool,
    min_rating: u8,
    color: u8,
    folders: bool,
    current: Option<PathBuf>,
    sha: String,
    can_move: bool,
    folder: Option<PathBuf>,
    near: bool,
    matches: Option<duplicates::Matches>,
    progress: Arc<[AtomicUsize; 2]>,
    job: Option<Task<Output>>,
    confirm: Option<Confirm>,
    after_recycle: Option<PathBuf>,
    open: Option<PendingIntent>,
    message: String,
    failure: bool,
    thumbnails: panel::Thumbnails,
}

enum Output {
    Pairs(duplicates::Matches),
    Compare(PathBuf, tasks::Generated, PathBuf),
    Moved(Transfer, bool),
}
enum Confirm {
    Move(Transfer, bool),
    Clear,
    ClearMarks,
    Forget(Transfer),
}

fn absolute(path: PathBuf) -> Option<PathBuf> {
    std::path::absolute(path).ok()
}
fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn neighbor(files: &[PathBuf], visible: &[usize], position: usize) -> Option<PathBuf> {
    let current = visible.iter().position(|index| *index == position)?;
    let next = visible
        .get(current + 1)
        .or_else(|| visible.get(current.checked_sub(1)?))?;
    files
        .get(*next)
        .filter(|name| Some(*name) != files.get(position))
        .cloned()
}

impl ImageApp {
    pub(super) fn library_db(&self) -> Option<PathBuf> {
        self.settings_path
            .as_ref()
            .map(|p| p.with_file_name("library.sqlite"))
    }
    pub(super) fn record_file(&mut self, ctx: &egui::Context) {
        if self.library_db().is_none_or(|p| !p.exists()) {
            return;
        }
        self.library.recent = self.current_file_path().and_then(absolute);
        self.poll_library(ctx);
    }
    pub(super) fn poll_library(&mut self, ctx: &egui::Context) {
        if let Some(reply) = self.library.recording.as_ref().and_then(|a| a.poll(ctx)) {
            self.library.recording = None;
            if let Err(e) = reply {
                log::warn!("Reading history unavailable: {e}");
            }
            if let Some(panel) = &mut self.library.panel {
                panel.refresh();
            }
        }
        if self.library.recording.is_none()
            && let Some(path) = self.library.recent.take()
            && let Some(db) = self.library_db()
        {
            self.library.recording = Some(Task::spawn(ctx, move |t| {
                t.check()?;
                Store::open(&db)?.recent(&path)
            }));
        }
    }
    pub(super) fn retarget_label(&mut self, source: &Path, target: &Path) {
        if let (Some(src), Some(dst)) = (absolute(source.into()), absolute(target.into())) {
            if self.library.recent.as_deref() == Some(src.as_path()) {
                self.library.recent = Some(dst.clone());
            }
            if let Some(db) = self.library_db()
                && db.exists()
                && let Err(e) = Store::open(&db).and_then(|mut s| s.retarget(&src, &dst))
            {
                log::warn!("Could not retarget image label: {e}");
            }
        }
    }
    pub(super) fn star_current(&mut self, ctx: &egui::Context) {
        let Some(path) = self.current_file_path().and_then(absolute) else {
            self.toast(ctx, "请先打开本地图片");
            return;
        };
        let Some(db) = self.library_db() else {
            self.toast(ctx, "当前会话未启用本地图片库");
            return;
        };
        match Store::open(&db).and_then(|mut s| {
            let mut label = s.get(&path)?;
            label.favorite = !label.favorite;
            s.set(&path, label)?;
            Ok(label.favorite)
        }) {
            Ok(true) => self.toast(
                ctx,
                self.commands
                    .bindings
                    .named(settings::bindings::Action::Library, "已收藏到图片库"),
            ),
            Ok(false) => self.toast(ctx, "已取消收藏"),
            Err(e) => self.error = Some(e.to_string()),
        }
    }
    pub(super) fn show_library(&mut self, ctx: &egui::Context, recycle: bool) {
        if self.dialog_open() || self.loading || self.shutting_down || self.work.is_some() {
            return;
        }
        let path = self.current_file_path().and_then(absolute);
        let can_move = !self.unsaved()
            && !self.ai.is_busy()
            && self.evidence_task.is_none()
            && self.preview_task.is_none();
        if recycle && (path.is_none() || !can_move) {
            self.toast(ctx, "请先保存修改并等待当前操作完成，再移动原文件");
            return;
        }
        self.loader.cancel_prefetch();
        self.browse.running = false;
        if let Some(play) = &mut self.playback {
            play.manual_paused = true;
            play.clock.pause();
        }
        let mut state = Panel {
            db: self.library_db(),
            sha: self
                .loaded
                .as_ref()
                .map(|x| x.source_sha256.clone())
                .unwrap_or_default(),
            folder: path.as_ref().and_then(|p| p.parent().map(Path::to_owned)),
            current: path,
            can_move,
            near: true,
            ..Default::default()
        };
        state.refresh();
        if recycle {
            state.section = 3;
            state.plan(None);
            if state.confirm.is_some() && !self.directory_scanning {
                state.after_recycle =
                    neighbor(&self.siblings, &self.ai_visible_indices(), self.position);
            }
        }
        self.library.panel = Some(Box::new(state));
        self.more_open = false;
        egui::Popup::close_all(ctx);
        ctx.request_repaint();
    }
    pub(super) fn library_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut view) = self.library.panel.take() else {
            return;
        };
        if let Some(reply) = view.job.as_ref().and_then(|j| j.poll(ctx)) {
            view.job = None;
            match reply {
                Ok(Output::Pairs(pairs)) => {
                    view.info(format!(
                        "已检查 {} 张 · 跳过 {} 张{}",
                        pairs.scanned,
                        pairs.skipped,
                        if pairs.truncated {
                            " · 已显示前 1000 组"
                        } else {
                            ""
                        }
                    ));
                    view.matches = Some(pairs);
                }
                Ok(Output::Compare(a, pix, b)) => {
                    view.open = Some(PendingIntent::CompareFiles(a, pix, b))
                }
                Ok(Output::Moved(entry, undone)) => {
                    if self.library.recent.as_ref() == Some(&entry.origin) {
                        self.library.recent = Some(entry.target.clone());
                    }
                    let current =
                        self.current_file_path().and_then(absolute) == Some(entry.origin.clone());
                    if current && let Some(path) = self.current_file_path() {
                        self.apply_renamed_path(&path, &entry.target, ctx);
                        view.current = Some(entry.target.clone());
                        if entry.recycled
                            && !undone
                            && !self.unsaved()
                            && let Some(next) = view.after_recycle.take()
                        {
                            self.request_intent(PendingIntent::Open(next), ctx);
                            self.toast(ctx, "已移入回收目录，可在图片库的「移动与恢复」找回");
                            return;
                        }
                    } else {
                        self.tabs.retarget(&entry.origin, &entry.target);
                        self.refresh_browser();
                    }
                    view.info(if undone {
                        "原文件已恢复"
                    } else if entry.recycled {
                        "已移入本地回收目录，可在下方恢复"
                    } else {
                        "已移动，可在下方撤销"
                    });
                    view.matches = None;
                    view.refresh();
                    view.thumbnails = Default::default();
                }
                Err(ToolError::Cancelled) => view.info("已取消"),
                Err(e) => view.fail(e),
            }
            view.after_recycle = None;
        }
        if let Some(intent) = view.open.take() {
            self.request_intent(intent, ctx);
            return;
        }
        let busy = view.job.is_some();
        let outcome = Dialog::new("library", Icon::List, "图片库", 852.)
            .busy(busy)
            .show(ctx, |ui, metrics| {
                metrics.body(ui, "library-body", |ui| {
                    ui.add_enabled_ui(!busy, |ui| view.content(ui, metrics))
                });
                metrics.footer(ui);
                view.footer(ui)
            });
        if let Some(intent) = view.open.take() {
            self.request_intent(intent, ctx);
            return;
        }
        if outcome.dismissed || outcome.cancel_requested || outcome.inner {
            if let Some(job) = &view.job {
                job.cancel();
            } else if view.confirm.take().is_none() {
                return;
            } else {
                view.after_recycle = None;
            }
        }
        self.library.panel = Some(view);
    }
}
impl Panel {
    fn fail(&mut self, error: impl ToString) {
        self.message = error.to_string();
        self.failure = true;
    }
    fn info(&mut self, text: impl Into<String>) {
        self.message = text.into();
        self.failure = false;
    }
    fn refresh(&mut self) {
        if let Some(db) = &self.db
            && db.exists()
        {
            match Store::open(db).and_then(|s| s.list()) {
                Ok(list) => self.catalog = list,
                Err(e) => self.fail(e),
            }
        }
    }
    fn update(&mut self, text: &str, write: impl FnOnce(&mut Store) -> Result<()>) {
        let Some(path) = &self.db else {
            self.fail("当前会话未启用本地图片库");
            return;
        };
        match Store::open(path).and_then(|mut s| write(&mut s)) {
            Ok(()) => {
                self.info(text);
                self.refresh();
            }
            Err(e) => self.fail(e),
        }
    }
    fn plan(&mut self, to: Option<PathBuf>) {
        self.after_recycle = None;
        if !self.can_move || self.db.is_none() {
            self.fail("请先保存修改，并确保当前会话可以写入图片库");
            return;
        }
        let Some(path) = self.current.clone() else {
            self.fail("请先打开本地文件");
            return;
        };
        match transfers::plan(path, self.sha.clone(), to) {
            Ok(entry) => {
                self.confirm = Some(Confirm::Move(entry, false));
                self.info("");
            }
            Err(e) => self.fail(e),
        }
    }
    fn execute(&mut self, ctx: &egui::Context) {
        match self.confirm.take() {
            Some(Confirm::Move(entry, undo)) => {
                let Some(db) = self.db.clone() else {
                    return;
                };
                self.info("正在检查原件和目标位置");
                self.job = Some(Task::spawn(ctx, move |t| {
                    transfers::perform(&db, entry, undo, t).map(|r| Output::Moved(r, undo))
                }));
            }
            Some(Confirm::ClearMarks) => {
                self.update("已移除阅读书签", |s| s.clear_bookmarks())
            }
            Some(Confirm::Clear) => self.update("已清除最近浏览", |s| s.clear_recents()),
            Some(Confirm::Forget(entry)) => self
                .update("已移除记录，磁盘文件未更改", |s| {
                    s.forget(entry.id)
                }),
            None => (),
        }
    }
    fn compare(&mut self, ctx: &egui::Context, a: PathBuf, b: PathBuf) {
        self.info("正在准备对比图");
        self.job = Some(Task::spawn(ctx, move |t| {
            let image = light_image_tool::pipeline::load(&a, t)?;
            if image.animation.is_some() {
                return Err(ToolError::Invalid("请先将动图提取为静态图片".into()));
            }
            Ok(Output::Compare(a, tasks::Generated(image.pixels), b))
        }));
    }
    fn scan(&mut self, ctx: &egui::Context) {
        let Some(folder) = self.folder.clone() else {
            return;
        };
        self.progress = Arc::default();
        let progress = self.progress.clone();
        let near = self.near;
        self.matches = None;
        self.info("正在检查同一目录下的图片");
        self.job = Some(Task::spawn(ctx, move |t| {
            duplicates::find(
                &folder,
                near,
                |i, n| {
                    progress[0].store(i, Ordering::Relaxed);
                    progress[1].store(n, Ordering::Relaxed);
                },
                t,
            )
            .map(Output::Pairs)
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_recycle_uses_visible_order_without_wrapping_or_opening_hidden_files() {
        let paths = ["A.png", "B.png", "C.png", "D.png"].map(PathBuf::from);
        let rows = [3, 1, 0];
        assert_eq!(neighbor(&paths, &rows, 3).unwrap(), paths[1]);
        assert_eq!(neighbor(&paths, &rows, 1).unwrap(), paths[0]);
        assert_eq!(neighbor(&paths, &rows, 0).unwrap(), paths[1]);
        assert_eq!(neighbor(&paths, &rows, 2), None);
        assert_eq!(neighbor(&paths, &[0], 0), None);
        assert_eq!(neighbor(&paths, &[], 0), None);
        assert_eq!(neighbor(&paths, &[0, 6], 0), None);
    }
}
