use super::*;

impl ImageApp {
    pub(super) fn request_intent(&mut self, intent: PendingIntent, ctx: &egui::Context) {
        if self.shutting_down || self.pending_intent.is_some() || self.document_blocked() {
            return;
        }
        if self.unsaved() {
            self.pending_intent = Some(intent);
            self.pending_focus = true;
            self.more_open = false;
        } else {
            self.perform_intent(intent, ctx);
        }
    }
    pub(super) fn perform_intent(&mut self, intent: PendingIntent, ctx: &egui::Context) {
        if self.document_blocked() {
            return;
        }
        match intent {
            PendingIntent::Open(path) => self.open_now(path),
            PendingIntent::Tabs(cmd) => self.perform_tab(cmd, ctx),
            PendingIntent::CompareFiles(a, pixels, b) => match tasks::tiles(ctx, &pixels.0) {
                Ok(tiles) => {
                    let next = comparison_ui::PinnedImage {
                        pixels: pixels.0,
                        tiles,
                        name: a
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned(),
                    };
                    self.open_now(b);
                    self.opening_pair = Some((self.generation, next));
                }
                Err(e) => self.error = Some(e.to_string()),
            },
            PendingIntent::Reload(path) => {
                self.open_with_image_request(path, Some(ImageLoad::Reload))
            }
            PendingIntent::OpenIconEntry(path, index) => {
                self.open_with_icon_entry(path, Some(index));
            }
            PendingIntent::ReloadIcon(path, dimensions, bit_depth) => {
                self.open_with_image_request(
                    path,
                    Some(ImageLoad::IconReload(dimensions, bit_depth)),
                );
            }
            PendingIntent::SearchMatch(path, page, sha, query) => {
                self.open_with_image_request(path, page.map(|n| ImageLoad::PdfPage(n, false)));
                self.opening_hit = Some((self.generation, sha, query));
            }
            PendingIntent::OpenPdfPage(path, page, reload) => {
                self.open_with_image_request(path, Some(ImageLoad::PdfPage(page, reload)));
            }
            PendingIntent::OpenTiffPage(path, index) => {
                self.open_with_image_request(path, Some(ImageLoad::TiffPage(index)));
            }
            PendingIntent::ReloadTiff(path, index) => {
                self.open_with_image_request(path, Some(ImageLoad::TiffReload(index)));
            }
            PendingIntent::Generated(name, pixels) => self.load_temporary(
                DocumentSource::Generated(name),
                pixels.0,
                "本地生成 · sRGB".into(),
                true,
                ctx,
            ),
            PendingIntent::Clipboard => self.open_clipboard_now(ctx),
            PendingIntent::Restore => {
                self.pixels = self.original_pixels();
                self.clear_edit_history();
                self.edited = !matches!(self.source, DocumentSource::File);
                self.exported_pixels = None;
                self.refresh_texture(ctx);
                let [w, h] = self.dimensions();
                self.resize = [w, h];
                self.crop = [0, 0, w, h];
            }
            PendingIntent::Close => {
                self.close_approved = true;
                self.update_normal_exit = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
}
