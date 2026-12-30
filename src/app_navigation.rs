use super::*;

impl ImageApp {
    pub(super) fn prepare_browser(&mut self, path: &PathBuf) {
        let parent = browsing::directory(path);
        let scope_changed =
            self.directory_path.as_ref() != Some(&parent) || !self.siblings.contains(path);
        if self.directory_path.as_ref() != Some(&parent) {
            self.browser_clear_metadata();
            self.directory_generation += 1;
            self.directory_path = Some(parent);
            self.directory_scanning = true;
            self.directory_warning = None;
            self.siblings = vec![path.clone()];
            self.position = 0;
            self.thumbnail_worker.cancel();
            self.thumbnail_busy = None;
            self.thumbnail_cache.clear();
            self.directory_worker.request(BrowserRequest {
                generation: self.directory_generation,
                path: path.clone(),
                cancel: Cancellation::default(),
            });
        }
        if !self.siblings.contains(path) {
            match browsing::ensure_current(std::mem::take(&mut self.siblings), path) {
                Ok(paths) => self.siblings = paths,
                Err(error) => self.directory_warning = Some(error.to_string()),
            }
        }
        self.requested_path = Some(path.clone());
        if scope_changed {
            self.ai_sync_scope();
        } else {
            self.ai.set_current(path);
            self.ai_refresh_current(path);
        }
        if let Some(position) = self.siblings.iter().position(|p| p == path) {
            self.position = position;
        }
        self.locate_current = true;
    }
    pub(super) fn restore_browser_selection(&mut self) {
        if let Some(path) = self.loaded.as_ref().map(|image| image.path.clone()) {
            self.prepare_browser(&path);
        }
    }
}
