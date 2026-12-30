//! One action list drives the command search, shortcuts and the key editor.
use super::*;
use desk_ui::Page as Tool;
use egui::{Key, RichText, Ui};
use light_image_tool::settings::bindings::{self, Action, Bindings};
#[path = "commands/preferences.rs"]
mod preferences;

#[derive(Default)]
pub(super) struct Commands {
    pub bindings: Bindings,
    pub search: Option<Search>,
    pub recording: Option<Action>,
    warning: String,
}
#[derive(Default)]
pub(super) struct Search {
    query: String,
    index: usize,
    focus: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Action(Action),
    Desk(Tool),
    Settings(settings_ui::Page),
    Recognize(recognition_ui::Action),
    Open,
    Multi,
    CapturePanel,
    Edit,
    Export,
    Info,
    Rename,
    Reload,
}
impl Target {
    fn label(self) -> &'static str {
        match self {
            Self::Action(id) => id.title(),
            Self::Desk(id) => desk_ui::PAGES
                .iter()
                .find(|(p, _, _)| *p == id)
                .map_or("图片工具", |(_, name, _)| *name),
            Self::Settings(settings_ui::Page::Help) => "帮助与诊断",
            Self::Settings(settings_ui::Page::Keyboard) => "自定义快捷键",
            Self::Settings(_) => "应用设置",
            Self::Recognize(recognition_ui::Action::Text) => "识别图片文字",
            Self::Recognize(recognition_ui::Action::Region) => "框选文字",
            Self::Recognize(recognition_ui::Action::Codes) => "识别条码与二维码",
            Self::Open => "打开图片",
            Self::Multi => "新标签打开",
            Self::CapturePanel => "截图与贴图设置",
            Self::Edit => "编辑当前图片",
            Self::Export => "导出新副本",
            Self::Info => "查看图片信息",
            Self::Rename => "重命名原件",
            Self::Reload => "重新加载",
        }
    }
    fn hint(self, map: &Bindings) -> &str {
        match self {
            Self::Action(id) => map.get(id),
            Self::Open => "Ctrl+O",
            Self::Multi => "Ctrl+T",
            Self::Edit => "E",
            Self::Export => "Ctrl+Shift+S",
            Self::Info => "I",
            Self::Rename => "F2",
            Self::Reload => "F5",
            Self::Recognize(recognition_ui::Action::Text) => "Shift+C",
            Self::Recognize(recognition_ui::Action::Region) => "Shift+X",
            Self::Recognize(recognition_ui::Action::Codes) => "Shift+D",
            Self::Settings(settings_ui::Page::Help) => "F1",
            _ => "",
        }
    }
    fn metadata(self) -> (Icon, &'static str) {
        use Action::*;
        match self {
            Self::Action(Capture) => (Icon::Region, "截图 取色 截屏 屏幕 长截图 screenshot"),
            Self::CapturePanel => (Icon::Pin, "偏好 历史 延时截图 全屏 剪贴板 全局 快捷键"),
            Self::Action(Pin) => (Icon::Pin, "屏幕置顶 独立窗口 pin"),
            Self::Action(Library) => (
                Icon::List,
                "图片库 重复 相似 查重 最近 收藏 评分 颜色 文件管理 恢复 回收 删除 移动",
            ),
            Self::Action(Favorite) => (Icon::Pin, "收藏 标记"),
            Self::Action(Read) => (Icon::FitWidth, "PDF 漫画 滚动 书签 看图"),
            Self::Action(Compare) => (Icon::Flip, "A/B 对比 滑动 叠加 像素差异 比较"),
            Self::Action(Toolbox) | Self::Desk(Tool::Office) => {
                (Icon::ReadText, "OCR 字符 文字 表格 Excel TSV 导出 识别")
            }
            Self::Action(Translate) => (Icon::Flip, "英语 中文 翻译 translate"),
            Self::Action(Search) => (Icon::List, "批量 OCR PDF 全文搜索 索引"),
            Self::Action(Redact) => (Icon::Region, "隐私 脱敏 打码 马赛克 邮箱 手机号 提取"),
            Self::Action(Watermark) => (Icon::Copy, "文本 图片 平铺"),
            Self::Action(Batch) => (Icon::List, "批处理 转换 格式 重命名 水印"),
            Self::Action(Join) => (Icon::Plus, "长图 竖向 横向 拼图 宫格 自动拼接"),
            Self::Action(Qr) => (Icon::Qr, "扫码 QR 二维码生成"),
            Self::Action(Pdf) => (Icon::Export, "转文档 图片转PDF 打印"),
            Self::Action(Slide) => (Icon::Play, "自动播放 放映"),
            Self::Desk(id) => desk_ui::PAGES.iter().find(|(p, _, _)| *p == id).map_or(
                (Icon::Filter, ""),
                |(_, _, icon)| {
                    (
                        *icon,
                        match id {
                            Tool::Matte => "去背景 透明 抠图 去底",
                            Tool::History => "撤销 还原 历史",
                            Tool::Scan => "纠偏 透视 校正 扫描件",
                            Tool::Tone => "亮度 对比 饱和 锐化 灰度 调色",
                            Tool::Markup => {
                                "编辑 画笔 铅笔 荧光笔 橡皮擦 直线 箭头 矩形 标注 马赛克"
                            }
                            Tool::Components => "下载 模型包 组件 导入",
                            _ => "工具",
                        },
                    )
                },
            ),
            Self::Recognize(action) => (
                match action {
                    recognition_ui::Action::Text => Icon::ReadText,
                    recognition_ui::Action::Region => Icon::Region,
                    recognition_ui::Action::Codes => Icon::Qr,
                },
                "OCR 选字 复制 识别",
            ),
            Self::Open | Self::Multi => (Icon::Open, "浏览 标签"),
            Self::Export => (Icon::Export, "转换 保存 压缩 图片大小 PNG JPEG WebP AVIF"),
            Self::Edit => (Icon::Crop, "裁剪 调整尺寸 旋转 翻转"),
            Self::Info => (Icon::Info, "来源 EXIF ICC 属性"),
            Self::Rename => (Icon::Rename, "文件名"),
            Self::Reload => (Icon::Refresh, "刷新"),
            Self::Settings(_) => (Icon::Settings, "偏好 配置 帮助"),
        }
    }
}
const ALL: &[Target] = &[
    #[cfg(windows)]
    Target::Action(Action::Capture),
    Target::Action(Action::Pin),
    Target::Recognize(recognition_ui::Action::Text),
    Target::Action(Action::Library),
    Target::Action(Action::Toolbox),
    Target::Action(Action::Read),
    Target::Export,
    Target::Recognize(recognition_ui::Action::Region),
    Target::Recognize(recognition_ui::Action::Codes),
    Target::Open,
    Target::Multi,
    Target::Edit,
    Target::Info,
    Target::Rename,
    Target::Reload,
    Target::Action(Action::Favorite),
    Target::Action(Action::Compare),
    Target::Action(Action::Slide),
    Target::Action(Action::Batch),
    Target::Action(Action::Search),
    Target::Action(Action::Translate),
    Target::Action(Action::Redact),
    Target::Action(Action::Join),
    Target::Action(Action::Qr),
    Target::Action(Action::Pdf),
    Target::Action(Action::Watermark),
    Target::Desk(Tool::Tone),
    Target::Desk(Tool::Scan),
    Target::Desk(Tool::Markup),
    Target::Desk(Tool::Matte),
    Target::Desk(Tool::History),
    Target::Desk(Tool::Components),
    #[cfg(windows)]
    Target::CapturePanel,
    Target::Settings(settings_ui::Page::Appearance),
    Target::Settings(settings_ui::Page::Keyboard),
    Target::Settings(settings_ui::Page::Help),
];

fn find(query: &str, keys: &Bindings) -> Vec<Target> {
    let q = query.to_lowercase();
    let mut matches: Vec<_> = ALL
        .iter()
        .copied()
        .filter(|c| {
            let haystack =
                format!("{} {} {}", c.label(), c.metadata().1, c.hint(keys)).to_lowercase();
            q.split_whitespace().all(|token| haystack.contains(token))
        })
        .collect();
    if !q.trim().is_empty() {
        matches.sort_by_key(|c| !c.label().to_lowercase().contains(q.trim()));
    }
    matches
}
fn combination(key: Key, m: egui::Modifiers) -> String {
    format!(
        "{}{}{}{}",
        if m.command || m.ctrl { "Ctrl+" } else { "" },
        if m.alt { "Alt+" } else { "" },
        if m.shift { "Shift+" } else { "" },
        key.name()
    )
}
fn listen(ctx: &egui::Context) -> Option<String> {
    ctx.input(|i| {
        i.events.iter().find_map(|event| match event {
            egui::Event::Key {
                key,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } => Some(combination(*key, *modifiers)),
            _ => None,
        })
    })
}

impl Commands {
    pub(super) fn load(&mut self, path: Option<&std::path::Path>) {
        if let Some(path) = path {
            match Bindings::load(&path.with_file_name("keymap.json")) {
                Ok(map) => self.bindings = map,
                Err(_) => self.warning = "按键配置无法读取，暂用默认设置。原文件已保留。".into(),
            }
        }
    }
}
impl ImageApp {
    pub(super) fn search_tools(&mut self) {
        self.commands.search = Some(Search {
            focus: true,
            ..Search::default()
        });
        self.more_open = false;
    }

    pub(super) fn viewer_action_keys(&mut self, ctx: &egui::Context) -> bool {
        if ctx.text_edit_focused() {
            return false;
        }
        let Some(key) = listen(ctx) else { return false };
        let target = match key.as_str() {
            "Ctrl+K" => {
                self.search_tools();
                return true;
            }
            "F1" => Target::Settings(settings_ui::Page::Help),
            _ => match self.commands.bindings.action(&key) {
                Some(id) => Target::Action(id),
                None => return false,
            },
        };
        self.run_target(target, ctx);
        true
    }

    fn run_target(&mut self, target: Target, ctx: &egui::Context) {
        if self.loading || self.work.is_some() {
            self.toast(ctx, "当前任务还在处理，请稍后再试");
            return;
        }
        let needs_image = matches!(
            target,
            Target::Action(Action::Pin | Action::Read | Action::Compare | Action::Slide)
                | Target::Export
                | Target::Info
                | Target::Edit
                | Target::Recognize(_)
        );
        let needs_file = matches!(
            target,
            Target::Rename | Target::Reload | Target::Action(Action::Favorite)
        );
        if needs_image && self.pixels.is_none() || needs_file && self.current_file_path().is_none()
        {
            self.toast(
                ctx,
                if needs_file {
                    "请先打开已保存的图片文件"
                } else {
                    "请先打开图片"
                },
            );
            return;
        }
        match target {
            Target::Action(id) => match id {
                Action::Capture => {
                    #[cfg(windows)]
                    self.start_capture(ctx);
                    #[cfg(not(windows))]
                    self.toast(ctx, "截图仅在 Windows 可用");
                }
                Action::Pin => self.create_sticker(ctx),
                Action::Read => self.start_strip(ctx),
                Action::Slide => self.toggle_slideshow(),
                Action::Favorite => self.star_current(ctx),
                Action::Library => self.show_library(ctx, false),
                Action::Compare => self.pin_comparison(ctx),
                Action::Batch => self.begin_batch(ctx),
                Action::Toolbox => self.show_desk(ctx, Tool::Office),
                Action::Translate => self.show_desk(ctx, Tool::Translate),
                Action::Redact => self.show_desk(ctx, Tool::Privacy),
                Action::Watermark => self.show_desk(ctx, Tool::Watermark),
                Action::Search => self.show_desk(ctx, Tool::Find),
                Action::Join => self.show_desk(ctx, Tool::Arrange),
                Action::Pdf => self.show_desk(ctx, Tool::Pdf),
                Action::Qr => self.show_desk(ctx, Tool::Qr),
            },
            Target::CapturePanel => {
                #[cfg(windows)]
                self.show_capture_panel();
            }
            Target::Desk(page) => self.show_desk(ctx, page),
            Target::Settings(page) => self.settings_page = Some(page),
            Target::Recognize(action) => self.begin_reading(action, ctx),
            Target::Open => self.open_dialog(),
            Target::Multi => self.open_tabs_dialog(ctx),
            Target::Edit => {
                if !self.editing {
                    self.toggle_edit_panel();
                }
            }
            Target::Export => self.begin_export(),
            Target::Info => {
                if !self.info_open {
                    self.toggle_info_panel();
                }
            }
            Target::Reload => self.reload_current(),
            Target::Rename => self.begin_rename(),
        }
        ctx.request_repaint();
    }
    pub(super) fn command_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut search) = self.commands.search.take() else {
            return;
        };
        let p = app_theme::palette(ctx);
        let mut run = None;
        let out = dialog_ui::Dialog::new("command-search", Icon::List, "查找工具", 592.).show(
            ctx,
            |ui, layout| {
                let key = |k| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
                let up = key(Key::ArrowUp);
                let down = key(Key::ArrowDown);
                let invoke = key(Key::Enter);
                let field = dialog_ui::text_field(ui, &mut search.query, ui.available_width())
                    .id_salt("find-action")
                    .hint_text("输入工具名、用途或快捷键")
                    .char_limit(64);
                let input = ui.add(field);
                let moved = input.changed() || search.focus || up || down;
                if input.changed() {
                    search.index = 0;
                }
                if search.focus || up || down {
                    input.request_focus();
                    search.focus = false;
                }
                let options = find(&search.query, &self.commands.bindings);
                let count = options.len();
                if count > 0 {
                    if up {
                        search.index = (search.index + count - 1) % count;
                    }
                    if down {
                        search.index = (search.index + 1) % count;
                    }
                    search.index = search.index.min(count - 1);
                    if invoke {
                        run = Some(options[search.index]);
                    }
                }
                ui.add_space(2.);
                let height = (layout.body_limit - 52.).clamp(48., 315.);
                egui::ScrollArea::vertical()
                    .id_salt("found-actions")
                    .max_height(height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.;
                        for (i, option) in options.iter().copied().enumerate() {
                            let title = option.label();
                            let suffix = option.hint(&self.commands.bindings);
                            let label = if suffix.is_empty() {
                                title.into()
                            } else {
                                format!("{title} · {suffix}")
                            };
                            let selected = i == search.index;
                            let row = ui
                                .push_id(title, |ui| {
                                    ui.add(
                                        ActionButton::new(option.metadata().0, &label)
                                            .menu()
                                            .selected(selected),
                                    )
                                })
                                .inner;
                            if row.clicked() {
                                run = Some(option);
                            }
                            if selected && moved {
                                ui.scroll_to_rect(row.rect, None);
                            }
                        }
                        if count == 0 {
                            ui.vertical_centered(|ui| {
                                ui.add_space(16.);
                                ui.label(RichText::new("没有找到相关工具").strong().color(p.text));
                                dialog_ui::note(ui, "换个关键词试试，例如「表格」或「长图」");
                            });
                        }
                    });
                layout.footer(ui);
                dialog_ui::note(
                    ui,
                    if layout.compact {
                        "↑ ↓ 选择    Enter 打开    Esc 关闭".into()
                    } else {
                        format!("{count} 项        ↑ ↓ 选择       Enter 打开       Esc 关闭")
                    },
                );
            },
        );
        if out.dismissed || out.cancel_requested {
            return;
        }
        if let Some(target) = run {
            self.run_target(target, ctx);
        } else {
            self.commands.search = Some(search);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn commands_resolve_shortcut_and_content_using_the_active_map() {
        let mut map = Bindings::default();
        map.set(Action::Translate, "Alt+V".to_owned()).unwrap();
        assert_eq!(find("alt+v", &map), [Target::Action(Action::Translate)]);
        assert_eq!(find("表格 excel", &map), [Target::Action(Action::Toolbox)]);
        assert_eq!(find("抠图", &map)[0], Target::Desk(Tool::Matte));
        for id in bindings::ALL {
            assert!(ALL.contains(&Target::Action(id)) || id == Action::Capture && !cfg!(windows));
        }
        assert!(find("   \t   ", &map).len() > 28);
        assert!(find("zzzzzz", &map).is_empty());
    }
    #[test]
    fn chord_labels_match_the_global_settings_order() {
        let m = egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
        assert_eq!(combination(Key::Num2, m), "Ctrl+Shift+2");
        assert_eq!(combination(Key::F8, egui::Modifiers::NONE), "F8");
    }
}
