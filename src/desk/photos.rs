use super::*;
use light_image_tool::{
    annotation::Shape,
    memory,
    studio::{scan, tone::Tone as ColorSettings, watermark::Stamp},
};
use std::time::Duration;
type Adjusted = Option<(Arc<Pixels>, Vec<Tile>)>;
pub(super) struct Photo {
    color: ColorSettings,
    rendered: ColorSettings,
    adjust: Option<Task<(ColorSettings, Pixels)>>,
    changed: Option<Instant>,
    sample: Adjusted,
    corners: scan::Quad,
    auto: bool,
    angle: f32,
    paper: bool,
    image: bool,
    pub(super) logo: Option<Arc<Pixels>>,
    text: String,
    ink: [u8; 3],
    anchor: u8,
    opacity: u8,
    width: u32,
    spacing: u32,
    tilt: i32,
}
impl Default for Photo {
    fn default() -> Self {
        Self {
            color: Default::default(),
            rendered: Default::default(),
            adjust: None,
            changed: None,
            sample: None,
            corners: scan::FULL,
            auto: true,
            angle: 0.,
            paper: true,
            image: false,
            logo: None,
            text: String::new(),
            ink: [28, 38, 54],
            anchor: 8,
            opacity: 55,
            width: 24,
            spacing: 4,
            tilt: 0,
        }
    }
}
impl Photo {
    fn refresh(&mut self, ui: &mut Ui, image: &Arc<Pixels>) -> Result<()> {
        if let Some(result) = self.adjust.as_ref().and_then(|j| j.poll(ui.ctx())) {
            self.adjust = None;
            match result {
                Ok((key, pixels)) if key == self.color => {
                    let pixels = Arc::new(pixels);
                    self.sample = Some((pixels.clone(), tasks::tiles(ui.ctx(), &pixels)?));
                    self.rendered = key;
                }
                Ok(_) | Err(ToolError::Cancelled) => (),
                Err(e) => {
                    self.rendered = self.color;
                    return Err(e);
                }
            }
        }
        if self.color == ColorSettings::default() {
            self.sample = None;
            self.rendered = ColorSettings::default();
            return Ok(());
        }
        if self.rendered != self.color && self.adjust.is_none() {
            if self
                .changed
                .is_some_and(|time| time.elapsed() < Duration::from_millis(65))
            {
                ui.ctx().request_repaint_after(Duration::from_millis(66));
            } else {
                let color = self.color;
                let src = image.clone();
                self.adjust = Some(Task::spawn(ui.ctx(), move |t| {
                    let _budget = memory::reserve(src.as_raw().len() as u64 + 8 * 1024 * 1024)?;
                    let sample = light_image_tool::resample::fit_to_edge(&src, 980, t)?;
                    Ok((color, color.apply(&sample, t)?))
                }));
            }
        }
        Ok(())
    }
    fn sliders(&mut self, ui: &mut Ui) {
        let width = ui.available_width();
        ui.spacing_mut().slider_width = (width - 117.).clamp(58., 164.);
        let before = self.color;
        let c = &mut self.color;
        for (name, value) in [
            ("亮度", &mut c.brightness),
            ("对比度", &mut c.contrast),
            ("饱和度", &mut c.saturation),
            ("色温", &mut c.warmth),
        ] {
            ui.horizontal(|ui| {
                ui.add_sized([47., 28.], egui::Label::new(name));
                if controls::slider(ui, egui::Slider::new(value, -100..=100)).double_clicked() {
                    *value = 0;
                }
            });
        }
        ui.horizontal(|ui| {
            ui.add_sized([47., 28.], egui::Label::new("锐化"));
            if controls::slider(ui, egui::Slider::new(&mut c.sharpness, 0..=100)).double_clicked() {
                c.sharpness = 0;
            }
        });
        ui.checkbox(&mut c.monochrome, "黑白");
        if before != *c {
            self.changed = Some(Instant::now());
        }
    }
    fn watermark(&self, ctx: &egui::Context) -> Result<Stamp> {
        let graphic = if self.image {
            self.logo
                .clone()
                .ok_or_else(|| ToolError::Invalid("请先选择水印图片".into()))?
        } else {
            let Shape::Text {
                coverage, stride, ..
            } = annotation_ui::text_shape(ctx, &self.text, [0, 0], 80)?
            else {
                unreachable!()
            };
            Stamp::text(&coverage, stride, self.ink)?
        };
        Ok(Stamp {
            graphic,
            width_percent: self.width,
            opacity: self.opacity,
            anchor: self.anchor,
            tilt: self.tilt,
            spacing: self.spacing,
        })
    }
}
impl Desk {
    pub(super) fn color_ui(&mut self, ui: &mut Ui) {
        let Some(image) = self.source.clone() else {
            note(ui, "打开图片后可调整颜色。");
            return;
        };
        if let Err(e) = self.photo.refresh(ui, &image) {
            self.fail(e);
        }
        let mut original = false;
        ui.horizontal_wrapped(|ui| {
            section(ui, "颜色调整");
            original = action(ui, Tone::Secondary, "按住看原图", true).is_pointer_button_down_on();
            if minor(ui, "重置") {
                self.photo.color = Default::default();
            }
            if self.photo.adjust.is_some() {
                ui.spinner();
            }
        });
        let mut display = |ui: &mut Ui, p: &Photo, h: f32| {
            if !original && let Some((im, tiles)) = &p.sample {
                picture(ui, &mut self.screen, tiles, im, h, false);
            } else {
                picture(ui, &mut self.screen, &self.tiles, &image, h, false);
            }
        };
        let h = (self.height - 98.).max(280.);
        if ui.available_width() >= 580. {
            ui.horizontal_top(|ui| {
                let w = ui.available_width() - 274.;
                ui.allocate_ui(Vec2::new(w, h), |ui| {
                    ui.set_width(w);
                    display(ui, &self.photo, h);
                });
                ui.allocate_ui_with_layout(
                    Vec2::new(255., h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        self.photo.sliders(ui);
                        note(ui, "双击滑块恢复默认值。");
                    },
                );
            });
        } else {
            display(ui, &self.photo, 176.);
            self.photo.sliders(ui);
        }
        if primary(
            ui,
            "预览原尺寸效果",
            self.photo.color != ColorSettings::default(),
        ) {
            let color = self.photo.color;
            self.start(ui, "正在处理原图", move |t| {
                color.apply(&image, t).map(|p| Output::Image("调色", p))
            });
        }
    }
    pub(super) fn scan_ui(&mut self, ui: &mut Ui) {
        let Some(img) = self.source.clone() else {
            note(ui, "请先打开文档照片。");
            return;
        };
        ui.horizontal_wrapped(|ui| {
            section(ui, "拖动四角对齐纸张");
            if minor(ui, "重置四角") {
                self.photo.corners = scan::FULL;
            }
        });
        let (map, _) = picture(
            ui,
            &mut self.screen,
            &self.tiles,
            &img,
            (self.height - 144.).max(180.),
            false,
        );
        let p = app_theme::palette(ui.ctx());
        let rect = map.rect;
        let mut points = self
            .photo
            .corners
            .map(|[x, y]| rect.min + rect.size() * Vec2::new(x, y));
        for (i, point) in points.iter_mut().enumerate() {
            let res = ui
                .interact(
                    Rect::from_center_size(*point, Vec2::splat(30.)),
                    ui.id().with(("corner", i)),
                    egui::Sense::drag(),
                )
                .on_hover_cursor(egui::CursorIcon::Grab);
            if res.dragged()
                && let Some(pos) = res.interact_pointer_pos()
            {
                *point = rect.clamp(pos);
                let f = (*point - rect.min) / rect.size();
                self.photo.corners[i] = [f.x, f.y];
            }
        }
        for i in 0..4 {
            let edge = [points[i], points[(i + 1) % 4]];
            ui.painter()
                .line_segment(edge, egui::Stroke::new(3., Color32::from_black_alpha(130)));
            ui.painter()
                .line_segment(edge, egui::Stroke::new(1.6, p.accent));
        }
        for point in points {
            ui.painter()
                .circle(point, 6., Color32::WHITE, egui::Stroke::new(2.5, p.accent));
        }
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.photo.paper, "去灰底");
            ui.checkbox(&mut self.photo.auto, "自动纠偏");
            if !self.photo.auto {
                controls::slider(
                    ui,
                    egui::Slider::new(&mut self.photo.angle, -25.0..=25.).suffix("°"),
                );
            }
            if primary(ui, "预览校正", true) {
                let (q, a, d, p) = (
                    self.photo.corners,
                    self.photo.auto,
                    self.photo.angle,
                    self.photo.paper,
                );
                self.start(ui, "正在校正透视和纸张背景", move |t| {
                    scan::correct(&img, q, a, d, p, t).map(|p| Output::Image("扫描校正", p))
                });
            }
        });
    }
    pub(super) fn stamp_ui(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.photo.image, false, "文字水印");
            ui.selectable_value(&mut self.photo.image, true, "图片水印");
        });
        if self.photo.image {
            ui.horizontal_wrapped(|ui| {
                if minor(ui, "选择水印图片")
                    && let Some(path) = rfd::FileDialog::new()
                        .set_title("选择透明 PNG 或静态图")
                        .pick_file()
                {
                    self.start(ui, "读取水印图片", move |t| {
                        let img = light_image_tool::pipeline::load(&path, t)?;
                        if !img.color_managed
                            || img.preview_source.is_some()
                            || img.animation.is_some()
                        {
                            return Err(ToolError::Invalid("请选择色彩已校准的静态图片".into()));
                        }
                        Ok(Output::Logo(img.pixels))
                    });
                }
                if let Some(logo) = &self.photo.logo {
                    note(
                        ui,
                        format!("已选择 {} × {} px", logo.width(), logo.height()),
                    );
                }
            });
        } else {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.photo.text)
                        .char_limit(80)
                        .desired_width((ui.available_width() - 72.).max(80.))
                        .hint_text("输入水印内容"),
                );
                ui.color_edit_button_srgb(&mut self.photo.ink);
            });
        }
        let photo = &mut self.photo;
        ui.horizontal_wrapped(|ui| {
            ui.label("位置");
            for (i, name) in [
                "左上", "上", "右上", "左", "居中", "右", "左下", "下", "右下", "平铺",
            ]
            .iter()
            .enumerate()
            {
                ui.selectable_value(&mut photo.anchor, i as u8, *name);
            }
        });
        ui.spacing_mut().slider_width = (ui.available_width() - 143.).clamp(80., 310.);
        egui::Grid::new("watermark-values")
            .num_columns(2)
            .spacing([16., 12.])
            .show(ui, |ui| {
                ui.label("宽度占比");
                controls::slider(
                    ui,
                    egui::Slider::new(&mut photo.width, 2..=100).suffix(" %"),
                );
                ui.end_row();
                ui.label("不透明度");
                controls::slider(
                    ui,
                    egui::Slider::new(&mut photo.opacity, 1..=100).suffix(" %"),
                );
                ui.end_row();
                ui.label("旋转角度");
                controls::slider(ui, egui::Slider::new(&mut photo.tilt, -90..=90).suffix("°"));
                ui.end_row();
                ui.label(if photo.anchor == 9 {
                    "平铺间隔"
                } else {
                    "边距"
                });
                controls::slider(
                    ui,
                    egui::Slider::new(&mut photo.spacing, 0..=40).suffix(" %"),
                );
                ui.end_row();
            });
        note(ui, "批量添加会沿用当前样式，按各张图片宽度调整大小。");
        ui.horizontal_wrapped(|ui| {
            let preview = primary(ui, "预览水印", self.source.is_some());
            let batch = minor(ui, "批量添加…");
            if preview || batch {
                match self.photo.watermark(ui.ctx()) {
                    Ok(stamp) if batch => self.stamp = Some(stamp),
                    Ok(stamp) => {
                        if let Some(img) = self.source.clone() {
                            self.start(ui, "正在添加水印", move |t| {
                                stamp.apply(&img, t).map(|p| Output::Image("水印", p))
                            });
                        }
                    }
                    Err(e) => self.fail(e),
                }
            }
        });
    }
    pub(super) fn history_ui(&mut self, ui: &mut Ui) {
        section(ui, "当前图片的编辑记录");
        note(
            ui,
            "选择任意一步回到当时的画面。保留最近 32 步，超过 256 MiB 时提前移除最远的记录。",
        );
        if self.edits.is_empty() {
            note(ui, "还没有编辑记录。");
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("steps")
            .max_height((self.height - 90.).max(140.))
            .show(ui, |ui| {
                for (i, (offset, name)) in self.edits.iter().enumerate().rev() {
                    let suffix = match offset.cmp(&0) {
                        std::cmp::Ordering::Less => "",
                        std::cmp::Ordering::Greater => "    ·    可重做",
                        _ => "    ·    当前",
                    };
                    let label = format!("{:02}      {name}{suffix}", i + 1);
                    let r = ui.add_sized(
                        [ui.available_width(), 34.],
                        egui::Button::selectable(*offset == 0, label).truncate(),
                    );
                    if r.clicked() {
                        self.goto = Some(*offset);
                    }
                }
            });
    }
}
