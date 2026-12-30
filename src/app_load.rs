use super::*;

impl ImageApp {
    pub(super) fn open(&mut self, path: PathBuf) {
        self.open_or_request(path, None);
    }
    pub(super) fn open_or_request(&mut self, path: PathBuf, image_load: Option<ImageLoad>) {
        if self.shutting_down || self.pending_intent.is_some() || self.document_blocked() {
            return;
        }
        if self.unsaved() {
            self.pending_intent = Some(match image_load {
                Some(ImageLoad::Reload) => PendingIntent::Reload(path),
                Some(ImageLoad::IconEntry(index)) => PendingIntent::OpenIconEntry(path, index),
                Some(ImageLoad::IconReload(dimensions, bit_depth)) => {
                    PendingIntent::ReloadIcon(path, dimensions, bit_depth)
                }
                Some(ImageLoad::PdfPage(page, reload)) => {
                    PendingIntent::OpenPdfPage(path, page, reload)
                }
                Some(ImageLoad::TiffPage(index)) => PendingIntent::OpenTiffPage(path, index),
                Some(ImageLoad::TiffReload(index)) => PendingIntent::ReloadTiff(path, index),
                None => PendingIntent::Open(path),
            });
            self.pending_focus = true;
            return;
        }
        self.open_with_image_request(path, image_load);
    }
    pub(super) fn open_now(&mut self, path: PathBuf) {
        self.open_with_icon_entry(path, None);
    }
    pub(super) fn select_icon_entry(&mut self, index: usize) {
        if self.loading || self.work.is_some() {
            return;
        }
        let Some(image) = &self.loaded else {
            return;
        };
        let Some(icon) = &image.icon else {
            return;
        };
        if index >= icon.entries.len() || index == icon.selected_index {
            return;
        }
        self.open_or_request(image.path.clone(), Some(ImageLoad::IconEntry(index)));
    }
    pub(super) fn open_with_icon_entry(&mut self, path: PathBuf, icon_entry: Option<usize>) {
        self.open_with_image_request(path, icon_entry.map(ImageLoad::IconEntry));
    }
    pub(super) fn open_with_image_request(&mut self, path: PathBuf, image_load: Option<ImageLoad>) {
        if self.document_blocked() {
            return;
        }
        self.clear_detail();
        self.opening_pair = None;
        self.opening_hit = None;
        self.tabs.reset_request();
        if let Some(playback) = self.playback.take() {
            playback.cancel.cancel();
        }
        self.animation_worker.stop();
        self.levels.reset();
        self.extract_dialog = false;
        self.browse.reset_timer();
        self.marks.close();
        self.prepare_browser(&path);
        self.crop_selecting = false;
        self.crop_anchor = None;
        self.close_export();
        self.thumbnail_worker.cancel();
        self.thumbnail_busy = None;
        if let Some(entry) = self
            .thumbnail_cache
            .iter_mut()
            .find(|entry| entry.path == path)
        {
            // Keep the previous preview visible until a reload can replace it.
            entry.retry_attempts = 0;
            entry.retry_after = Some(Instant::now());
        }
        self.load_cancel.cancel();
        self.load_cancel = Cancellation::default();
        if let Some(work) = &self.work {
            work.cancel.cancel();
        }
        if let Some(task) = &self.evidence_task {
            task.cancel.cancel();
        }
        self.generation += 1;
        self.loading = true;
        self.load_started = Some(Instant::now());
        self.error = None;
        self.status = format!(
            "正在打开 {}",
            path.file_name().unwrap_or_default().to_string_lossy()
        );
        let request = LoadRequest {
            generation: self.generation,
            path,
            cancel: self.load_cancel.clone(),
        };
        match image_load {
            Some(ImageLoad::Reload) => self.loader.request_reload(request),
            Some(ImageLoad::IconEntry(index)) => self.loader.request_icon_entry(request, index),
            Some(ImageLoad::IconReload(dimensions, bit_depth)) => {
                self.loader
                    .request_icon_reload(request, dimensions, bit_depth);
            }
            Some(ImageLoad::PdfPage(page, reload)) => {
                self.loader.request_pdf_page(request, page, reload)
            }
            Some(ImageLoad::TiffPage(index)) => self.loader.request_tiff_page(request, index),
            Some(ImageLoad::TiffReload(index)) => self.loader.request_tiff_reload(request, index),
            None => self.loader.request(request),
        }
    }
}
