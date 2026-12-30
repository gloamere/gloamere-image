//! The owner of a tool also owns its cancellation and output lifetime.
use super::*;
use light_image_tool::{
    Result,
    memory::{self, Pixels},
};
use std::thread;

pub(super) struct Task<T> {
    token: Cancellation,
    result: mpsc::Receiver<Result<T>>,
    handle: Option<thread::JoinHandle<()>>,
}
impl<T: Send + 'static> Task<T> {
    pub fn spawn(
        ctx: &egui::Context,
        work: impl FnOnce(&Cancellation) -> Result<T> + Send + 'static,
    ) -> Self {
        let token = Cancellation::default();
        let cancel = token.clone();
        let (tx, result) = mpsc::sync_channel(1);
        // Do not let a worker call back into an egui context while its owner
        // is joining it under the renderer's memory lock.
        ctx.request_repaint_after(std::time::Duration::from_millis(12));
        let handle = thread::Builder::new()
            .name("image-tool".into())
            .spawn(move || {
                let value = protected(
                    || {
                        cancel.check()?;
                        work(&cancel)
                    },
                    "工具执行异常，请重试",
                );
                let _ = tx.try_send(value);
            })
            .ok();
        Self {
            token,
            result,
            handle,
        }
    }
    pub fn cancel(&self) {
        self.token.cancel();
    }
    pub fn finished(&self) -> bool {
        self.handle
            .as_ref()
            .is_none_or(thread::JoinHandle::is_finished)
    }
    pub fn poll(&self, ctx: &egui::Context) -> Option<Result<T>> {
        match self.result.try_recv() {
            Ok(value) => Some(value),
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err(ToolError::Invalid("无法启动任务".into())))
            }
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(36));
                None
            }
        }
    }
}
impl<T> Drop for Task<T> {
    fn drop(&mut self) {
        self.token.cancel();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

pub(super) fn tiles(ctx: &egui::Context, pixels: &Arc<Pixels>) -> Result<Vec<Tile>> {
    let display = pixels.prepare_display(&Cancellation::default())?;
    let mut permit =
        memory::reserve(memory::rgba_bytes(pixels.width(), pixels.height()) + memory::OVERHEAD)?;
    display
        .tiles
        .iter()
        .map(|part| {
            let [w, h] = part.image.size;
            Ok(Tile {
                _reservation: Arc::new(permit.split((w * h * 4) as u64)?),
                _display: display.clone(),
                texture: ctx.load_texture(
                    "tool-image",
                    part.image.clone(),
                    egui::TextureOptions::NEAREST,
                ),
                x: part.x,
                y: part.y,
                w: w as u32,
                h: h as u32,
            })
        })
        .collect()
}

pub(super) fn paint(ui: &egui::Ui, tiles: &[Tile], rect: Rect) {
    let p = ui.painter_at(rect);
    for tile in tiles {
        p.image(
            tile.texture.id(),
            tile.destination(rect),
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
            Color32::WHITE,
        );
    }
}

pub(super) fn copy(src: &Pixels, token: &Cancellation) -> Result<()> {
    if u64::from(src.width()) * u64::from(src.height()) > light_image_tool::pipeline::MAX_PIXELS {
        return Err(ToolError::Invalid(
            "超过剪贴板的 1600 万像素上限，请按 Ctrl+S 保存为 PNG".into(),
        ));
    }
    light_image_tool::clipboard::ClipboardAdapter::new()
        .copy_pixels_cancellable(src, token)
        .map_err(|e| ToolError::Invalid(e.to_string()))
}

pub(super) fn save(src: &Pixels, path: PathBuf, token: &Cancellation) -> Result<PathBuf> {
    let format = match path
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("jpg" | "jpeg") => ExportFormat::Jpeg,
        Some("png") => ExportFormat::Png,
        _ => return Err(ToolError::Invalid("请选择 .png 或 .jpg 文件名".into())),
    };
    export::save_temporary(
        src,
        &ExportOptions {
            destination: path,
            format,
            quality: 94,
            matte: [255; 3],
        },
        token,
    )
}
pub(super) fn destination(name: &str) -> Option<PathBuf> {
    capture_destination(name, false)
}

pub(super) fn large_capture(width: u32, height: u32) -> bool {
    u64::from(width) * u64::from(height) > light_image_tool::pipeline::MAX_PIXELS
}

pub(super) fn capture_destination(name: &str, png_only: bool) -> Option<PathBuf> {
    let dialog = rfd::FileDialog::new()
        .set_title("另存图片副本")
        .add_filter("PNG 图片", &["png"]);
    let dialog = if png_only {
        dialog
    } else {
        dialog.add_filter("JPEG 图片", &["jpg", "jpeg"])
    };
    dialog.set_file_name(format!("{name}.png")).save_file()
}

#[derive(Debug, Clone)]
pub(super) struct Generated(pub Arc<Pixels>);
impl PartialEq for Generated {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for Generated {}

impl ImageApp {
    pub(super) fn open_result(&mut self, name: String, pixels: Arc<Pixels>, ctx: &egui::Context) {
        self.request_intent(PendingIntent::Generated(name, Generated(pixels)), ctx);
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }
    pub(super) fn pin_pixels(
        &mut self,
        name: String,
        pixels: Arc<Pixels>,
        ctx: &egui::Context,
    ) -> Result<()> {
        let tiles = tiles(ctx, &pixels)?;
        self.stickers
            .push(name, pixels, tiles, self.preferences.background)
    }
    pub(super) fn toast(&mut self, ctx: &egui::Context, text: impl Into<String>) {
        self.status = text.into();
        self.notice_until = Some(Instant::now() + std::time::Duration::from_millis(2600));
        ctx.request_repaint();
    }
}
