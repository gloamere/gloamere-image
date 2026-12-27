use super::*;

impl Loader {
    pub fn cancel_prefetch(&self) {
        self.neighbours.cancel();
    }

    pub fn prefetch(&self, generation: u64, next: PathBuf, previous: Option<PathBuf>) {
        let cache = self.cache.clone();
        self.neighbours.request_with_operation(
            Request {
                path: next,
                generation,
                cancel: Cancellation::default(),
            },
            move |first, cancel| {
                #[cfg(windows)]
                {
                    use windows_sys::Win32::System::Threading::{
                        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
                    };
                    // SAFETY: the pseudo handle refers only to this dedicated worker.
                    unsafe {
                        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
                    }
                }
                for path in
                    std::iter::once(first).chain(previous.as_deref().filter(|p| *p != first))
                {
                    cancel.check()?;
                    // Errors belong to an explicit open. Never pop up an error for a neighbour.
                    let _ = warm(&cache, path, cancel);
                }
                Ok(())
            },
        );
    }
}

fn warm(cache: &SharedRecentImages, path: &Path, cancel: &Cancellation) -> Result<()> {
    cancel.check()?;
    if path.to_string_lossy().starts_with(r"\\")
        || !path.extension().is_some_and(|ext| {
            ["jpg", "jpeg", "png", "bmp"]
                .iter()
                .any(|s| ext.eq_ignore_ascii_case(s))
        })
        || crate::memory::in_use() > crate::memory::OPERATION_BUDGET / 2
    {
        return Ok(());
    }
    #[cfg(windows)]
    if !crate::clipboard::verified_local_file(path) {
        return Ok(());
    }
    let mut file = File::open(path)?;
    let Some(stamp) = FileStamp::from_file(&file).filter(|s| s.bytes <= 12 * 1024 * 1024) else {
        return Ok(());
    };
    let epoch = {
        let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
        if cache.lookup(path, Some(&stamp)).is_some() {
            return Ok(());
        }
        cache.epoch
    };
    let Some(image) = pipeline::preload_still(path, &mut file, cancel)? else {
        return Ok(());
    };
    image
        .pixels
        .prepare_display_with_alpha(cancel, Some(image.has_alpha))?;
    if stamp.matches_current(&file, path) {
        let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
        cancel.check()?;
        if epoch == cache.epoch {
            cache.insert(stamp, &image);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};
    use std::time::Duration;

    #[cfg(windows)]
    #[test]
    fn prefetch_only_accepts_unambiguous_local_paths() {
        use crate::clipboard::verified_local_file;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("示例.png");
        assert!(!verified_local_file(&path));
        RgbaImage::new(2, 2).save(&path).unwrap();
        assert!(verified_local_file(&path));
        for name in [
            r"\\server\share\image.png",
            "//server/share/image.png",
            r"\\?\UNC\server\share\image.png",
            r"C:relative\image.png",
            r"C:\device.jpg:stream.png",
        ] {
            assert!(!verified_local_file(Path::new(name)));
        }
    }

    #[test]
    fn warms_both_neighbours_in_ram_and_discards_stale_paths() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.png");
        let b = dir.path().join("b.png");
        for path in [&a, &b] {
            RgbaImage::from_pixel(3, 2, Rgba([255, 0, 0, 255]))
                .save(path)
                .unwrap();
        }
        let mut loader = Loader::new(eframe::egui::Context::default());
        loader.prefetch(21, a.clone(), Some(b.clone()));
        let start = Instant::now();
        while loader.cache_stats().entries != 2 && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(loader.cache_stats().entries, 2);
        assert_eq!(loader.cache_stats().misses, 0);
        let cancel = Cancellation::default();
        assert!(load_recent(&loader.cache, &a, &cancel, |_, _, _| panic!("prefetched")).is_ok());
        assert_eq!(loader.cache_stats().hits, 1);
        RgbaImage::from_pixel(4, 2, Rgba([0, 0, 255, 255]))
            .save(&b)
            .unwrap();
        let updated = load_recent(&loader.cache, &b, &cancel, pipeline::load_open_file).unwrap();
        assert_eq!(updated.pixels.get_pixel(0, 0).0, [0, 0, 255, 255]);
        loader.clear_cache();
        let cancelled = Cancellation::default();
        cancelled.cancel();
        assert!(matches!(
            warm(&loader.cache, &a, &cancelled),
            Err(ToolError::Cancelled)
        ));
        assert_eq!(loader.cache_stats().entries, 0);
        loader.shutdown();
    }
}
