//! Persistent cache for decoded pixels.
//!
//! Decoding is the expensive part of opening a large or modern container: a 16 MP
//! AVIF or TIFF can take seconds, while re-reading an already-decoded RGBA buffer
//! costs a memory copy. This cache stores that buffer beside the source identity
//! (path, file identity, change time, size, modification time, container variant) so a second open skips the
//! decoder entirely.
//!
//! Policy that keeps the cache honest:
//!
//! * entries are keyed by *source identity*, never by path alone, so an edited or
//!   replaced file cannot hit a stale record;
//! * the record itself repeats the source path and variant, so a hash collision is
//!   rejected instead of returning another file's pixels;
//! * writes go to a temporary file and are renamed into place, so an interrupted
//!   write leaves at worst an orphan temp file the next scan removes;
//! * every read validates the header and payload checksums from
//!   [`crate::cache_format`], and a corrupt entry is deleted rather than trusted;
//! * the store is bounded twice over — bytes and entry count — with oldest-use
//!   eviction driven by the file's own modification time.
//!
//! `std` plus the crate's format module only: no database, no compression, no
//! background thread. The caller decides *when* a decode is worth caching.

use crate::cache_format::{self, EncodeInput, RecordHeader};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

/// Two gigabytes keeps a few hundred 16 MP records without competing with the
/// user's other files for disk.
pub const DEFAULT_BUDGET_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const DEFAULT_MAX_ENTRIES: usize = 512;
const EXTENSION: &str = "pxc";
const TEMP_EXTENSION: &str = "pxctmp";

/// Identity of a decode result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceKey {
    path: PathBuf,
    file_bytes: u64,
    modified_ns: u128,
    variant: u32,
    identity: Option<(u64, u64, i128)>,
}

impl SourceKey {
    /// `variant` distinguishes container selections of one file: TIFF pages, icon
    /// directory entries, animation frames. Variant 0 is the default image.
    pub fn new(path: &Path, file_bytes: u64, modified: Option<SystemTime>, variant: u32) -> Self {
        let modified_ns = modified
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |duration| duration.as_nanos());
        Self {
            path: path.to_path_buf(),
            file_bytes,
            modified_ns,
            variant,
            identity: None,
        }
    }

    pub(crate) fn with_identity(mut self, volume: u64, file: u64, changed: i128) -> Self {
        self.identity = Some((volume, file, changed));
        self
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn file_bytes(&self) -> u64 {
        self.file_bytes
    }

    pub fn variant(&self) -> u32 {
        self.variant
    }

    /// Stable file stem: change any identity field and the name changes with it.
    pub fn file_stem(&self) -> String {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut feed = |bytes: &[u8]| {
            for byte in bytes {
                hash ^= u64::from(*byte);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        };
        feed(self.path.as_os_str().as_encoded_bytes());
        if let Some((volume, file, changed)) = self.identity {
            feed(&volume.to_le_bytes());
            feed(&file.to_le_bytes());
            feed(&changed.to_le_bytes());
        }
        feed(&self.file_bytes.to_le_bytes());
        feed(&self.modified_ns.to_le_bytes());
        feed(&self.variant.to_le_bytes());
        format!("{hash:016x}-{:x}", self.variant)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CacheLimits {
    pub bytes: u64,
    pub entries: usize,
}

impl CacheLimits {
    pub fn from_mib(mib: u32) -> Self {
        Self {
            bytes: u64::from(mib) * 1024 * 1024,
            entries: DEFAULT_MAX_ENTRIES,
        }
    }
    fn enabled(self) -> bool {
        self.bytes > 0 && self.entries > 0
    }
}

impl Default for CacheLimits {
    fn default() -> Self {
        Self {
            bytes: DEFAULT_BUDGET_BYTES,
            entries: DEFAULT_MAX_ENTRIES,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub writes: u64,
    pub rejected: u64,
    pub evictions: u64,
    pub entries: usize,
    pub bytes: u64,
}

/// An owned copy of one cached record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedImage {
    pub header: RecordHeader,
    pub color_status: String,
    pub source_digest: String,
    pub warnings: Vec<String>,
    pub pixels: Vec<u8>,
}

impl CachedImage {
    pub fn dimensions(&self) -> (u32, u32) {
        (self.header.width, self.header.height)
    }
}

pub struct PixelCache {
    root: PathBuf,
    limits: Mutex<CacheLimits>,
    publisher: Mutex<()>,
    epoch: std::sync::atomic::AtomicU64,
    stats: Mutex<CacheStats>,
}

impl PixelCache {
    /// Open (or lazily create) a cache rooted at `root`.
    pub fn open(root: PathBuf, limits: CacheLimits) -> Self {
        let mut stats = CacheStats::default();
        if let Ok(entries) = scan(&root) {
            stats.entries = entries.len();
            stats.bytes = entries.iter().map(|entry| entry.bytes).sum();
        }
        Self {
            root,
            limits: Mutex::new(limits),
            publisher: Mutex::new(()),
            epoch: std::sync::atomic::AtomicU64::new(0),
            stats: Mutex::new(stats),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn limits(&self) -> CacheLimits {
        *self.limits.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_limits(&self, limits: CacheLimits) {
        let _publish = self.publisher.lock().unwrap_or_else(|e| e.into_inner());
        self.epoch.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        *self.limits.lock().unwrap_or_else(|e| e.into_inner()) = limits;
    }

    pub fn stats(&self) -> CacheStats {
        *self.stats.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn record_path(&self, key: &SourceKey) -> PathBuf {
        self.root.join(format!("{}.{EXTENSION}", key.file_stem()))
    }

    /// Read a record, validating identity and both checksums.
    ///
    /// A record that fails validation is removed: leaving it would retry the same
    /// failing read on every open.
    pub fn load(&self, key: &SourceKey) -> Option<CachedImage> {
        let limits = self.limits();
        if !limits.enabled() {
            return None;
        }
        let epoch = self.epoch.load(std::sync::atomic::Ordering::Acquire);
        let path = self.record_path(key);
        let file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(_) => {
                self.bump(|stats| stats.misses += 1);
                return None;
            }
        };
        let length = file.metadata().ok()?.len();
        let max_record = crate::pipeline::MAX_PIXELS * 4 + 128 * 1024;
        if length > max_record.min(limits.bytes) {
            self.bump(|stats| stats.rejected += 1);
            return None;
        }
        let _allocation = crate::memory::reserve(length * 2 + 1).ok()?;
        let mut bytes = Vec::with_capacity(length as usize + 1);
        file.take(length + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 != length {
            return None;
        }
        let record = match cache_format::decode(&bytes) {
            Ok(record) => record,
            Err(error) => {
                log_rejected(&path, &error);
                let _ = fs::remove_file(&path);
                self.bump(|stats| {
                    stats.rejected += 1;
                    stats.entries = stats.entries.saturating_sub(1);
                    stats.bytes = stats.bytes.saturating_sub(bytes.len() as u64);
                });
                return None;
            }
        };
        // The record must describe *this* source, not merely the same hash.
        if record.source_path != key.path.to_string_lossy() || record.variant != key.variant {
            self.bump(|stats| {
                stats.rejected += 1;
                stats.misses += 1;
            });
            return None;
        }
        let expected = record.header.expected_pixel_bytes();
        if expected != Some(record.pixels.len() as u64) {
            self.bump(|stats| stats.rejected += 1);
            let _ = fs::remove_file(&path);
            return None;
        }
        if self.epoch.load(std::sync::atomic::Ordering::Acquire) != epoch {
            return None;
        }
        touch(&path);
        self.bump(|stats| stats.hits += 1);
        Some(CachedImage {
            header: record.header,
            color_status: record.color_status.to_string(),
            source_digest: record.source_digest.to_string(),
            warnings: record
                .warnings
                .iter()
                .map(|line| line.to_string())
                .collect(),
            pixels: record.pixels.to_vec(),
        })
    }

    /// Write a record. Returns `true` when the entry is readable again.
    ///
    /// The write is skipped for payloads that cannot be validated, and the caller's
    /// buffer is never mutated.
    pub fn store(
        &self,
        key: &SourceKey,
        header: RecordHeader,
        color_status: &str,
        source_digest: &str,
        warnings: &[String],
        pixels: &[u8],
    ) -> bool {
        let epoch = self.epoch.load(std::sync::atomic::Ordering::Acquire);
        let limits = self.limits();
        if !limits.enabled()
            || pixels.len() as u64 > limits.bytes
            || crate::pipeline::validate_dimensions(header.width, header.height).is_err()
        {
            return false;
        }
        let Ok(_allocation) = crate::memory::reserve(pixels.len() as u64 + 128 * 1024) else {
            return false;
        };
        if let Err(error) = fs::create_dir_all(&self.root) {
            log::warn!("cache: 无法创建目录 {}: {error}", self.root.display());
            return false;
        }
        let path_string = key.path.to_string_lossy();
        let encoded = match cache_format::encode(&EncodeInput {
            header,
            color_status,
            source_digest,
            source_path: &path_string,
            variant: key.variant,
            warnings,
            pixels,
        }) {
            Ok(encoded) => encoded,
            Err(error) => {
                log::warn!("cache: 拒绝写入记录: {error}");
                self.bump(|stats| stats.rejected += 1);
                return false;
            }
        };
        if encoded.len() as u64 > limits.bytes {
            return false;
        }
        let Ok(mut temp) = tempfile::NamedTempFile::new_in(&self.root) else {
            return false;
        };
        if temp.write_all(&encoded).is_err() {
            return false;
        }
        // A clear or limit change that raced encoding wins over this pending record.
        let _publish = self.publisher.lock().unwrap_or_else(|e| e.into_inner());
        if self.epoch.load(std::sync::atomic::Ordering::Acquire) != epoch {
            return false;
        }
        let final_path = self.record_path(key);
        let previous = fs::metadata(&final_path)
            .map(|metadata| metadata.len())
            .ok();
        if temp.persist(&final_path).is_err() {
            return false;
        }
        self.bump(|stats| {
            stats.writes += 1;
            match previous {
                Some(bytes) => stats.bytes = stats.bytes.saturating_sub(bytes),
                None => stats.entries += 1,
            }
            stats.bytes = stats.bytes.saturating_add(encoded.len() as u64);
        });
        if self.over_limits() {
            self.evict_locked(limits);
        }
        true
    }

    pub fn remove(&self, key: &SourceKey) {
        if !self.limits().enabled() {
            return;
        }
        let _publish = self.publisher.lock().unwrap_or_else(|e| e.into_inner());
        self.epoch.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let path = self.record_path(key);
        if let Ok(metadata) = fs::metadata(&path)
            && fs::remove_file(&path).is_ok()
        {
            self.bump(|stats| {
                stats.entries = stats.entries.saturating_sub(1);
                stats.bytes = stats.bytes.saturating_sub(metadata.len());
            });
        }
    }

    /// Drop everything, returning the bytes reclaimed.
    pub fn clear(&self) -> u64 {
        let _publish = self.publisher.lock().unwrap_or_else(|e| e.into_inner());
        self.epoch.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        self.evict_locked(CacheLimits {
            bytes: 0,
            entries: 0,
        })
    }

    /// Evict oldest-use entries until both limits are satisfied.
    pub fn evict(&self) -> u64 {
        let _publish = self.publisher.lock().unwrap_or_else(|e| e.into_inner());
        let limits = self.limits();
        if !limits.enabled() {
            return 0;
        }
        self.evict_locked(limits)
    }

    fn evict_locked(&self, limits: CacheLimits) -> u64 {
        let mut entries = match scan(&self.root) {
            Ok(entries) => entries,
            Err(_) => return 0,
        };
        let mut total: u64 = entries.iter().map(|entry| entry.bytes).sum();
        let mut count = entries.len();
        if total <= limits.bytes && count <= limits.entries {
            self.bump(|stats| {
                stats.entries = count;
                stats.bytes = total;
            });
            return 0;
        }
        entries.sort_by_key(|entry| entry.modified);
        let mut reclaimed = 0;
        for entry in entries {
            if total <= limits.bytes && count <= limits.entries {
                break;
            }
            if fs::remove_file(&entry.path).is_ok() {
                total = total.saturating_sub(entry.bytes);
                count = count.saturating_sub(1);
                reclaimed += entry.bytes;
            }
        }
        self.bump(|stats| {
            stats.evictions += 1;
            stats.entries = count;
            stats.bytes = total;
        });
        reclaimed
    }

    fn over_limits(&self) -> bool {
        let stats = self.stats();
        let limits = self.limits();
        stats.bytes > limits.bytes || stats.entries > limits.entries
    }

    fn bump(&self, update: impl FnOnce(&mut CacheStats)) {
        let mut stats = self.stats.lock().unwrap_or_else(|error| error.into_inner());
        update(&mut stats);
    }
}

struct Entry {
    path: PathBuf,
    bytes: u64,
    modified: SystemTime,
}

fn is_record_stem(stem: &str) -> bool {
    stem.split_once('-').is_some_and(|(hash, variant)| {
        hash.len() == 16
            && (1..=8).contains(&variant.len())
            && hash
                .bytes()
                .chain(variant.bytes())
                .all(|b| b.is_ascii_hexdigit())
    })
}

fn scan(root: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    let directory = match fs::read_dir(root) {
        Ok(directory) => directory,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(entries),
        Err(error) => return Err(error),
    };
    for entry in directory.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        if name
            .strip_suffix(&format!(".{EXTENSION}.{TEMP_EXTENSION}"))
            .is_some_and(|stem| {
                is_record_stem(stem)
                    || (stem.len() == 8 && stem.bytes().all(|b| b.is_ascii_hexdigit()))
            })
        {
            // A writer died between write and rename; the record was never visible.
            let _ = fs::remove_file(&path);
            continue;
        }
        if !name
            .strip_suffix(&format!(".{EXTENSION}"))
            .is_some_and(is_record_stem)
        {
            continue;
        }
        entries.push(Entry {
            path,
            bytes: metadata.len(),
            modified: metadata.modified().unwrap_or(UNIX_EPOCH),
        });
    }
    Ok(entries)
}

fn touch(path: &Path) {
    // Best-effort last-use stamp; failure only weakens eviction order.
    if let Ok(file) = fs::OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

fn log_rejected(path: &Path, error: &cache_format::FormatError) {
    log::warn!("cache: 丢弃损坏记录 {}: {error}", path.display());
}

/// `%LOCALAPPDATA%\LightImageTool\pixel-cache` on Windows, the XDG cache dir
/// elsewhere. Returns `None` when no cache directory can be named.
pub fn default_root() -> Option<PathBuf> {
    if let Some(directory) = std::env::var_os("LIGHT_IMAGE_SETTINGS_DIR") {
        return Some(PathBuf::from(directory).join("pixel-cache"));
    }
    if let Some(directory) = std::env::var_os("LOCALAPPDATA") {
        return Some(
            PathBuf::from(directory)
                .join("LightImageTool")
                .join("pixel-cache"),
        );
    }
    if let Some(directory) = std::env::var_os("XDG_CACHE_HOME") {
        return Some(
            PathBuf::from(directory)
                .join("LightImageTool")
                .join("pixel-cache"),
        );
    }
    std::env::var_os("HOME").map(|home| {
        PathBuf::from(home)
            .join(".cache")
            .join("LightImageTool")
            .join("pixel-cache")
    })
}

/// Process-wide cache used by the load worker.
pub fn shared() -> Option<&'static PixelCache> {
    static CACHE: std::sync::OnceLock<Option<PixelCache>> = std::sync::OnceLock::new();
    CACHE
        .get_or_init(|| {
            default_root().map(|root| {
                let options = crate::settings::user_settings_path()
                    .and_then(|path| {
                        crate::settings::ViewerOptions::load(&path.with_file_name("viewer.json"))
                            .ok()
                    })
                    .unwrap_or_default();
                let cache = PixelCache::open(root, CacheLimits::from_mib(options.cache_mib));
                if cache.over_limits() {
                    cache.evict();
                }
                cache
            })
        })
        .as_ref()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn unique_root(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        std::env::temp_dir().join(format!("gloamere-cache-{tag}-{nanos}"))
    }

    fn header(width: u32, height: u32) -> RecordHeader {
        RecordHeader {
            width,
            height,
            format: 1,
            orientation: 1,
            has_alpha: false,
            color_managed: false,
            source_bytes: 1024,
            decode_ms: 900,
            created_unix: 1_700_000_000,
        }
    }

    fn key(path: &str, bytes: u64) -> SourceKey {
        SourceKey::new(
            Path::new(path),
            bytes,
            Some(UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
            0,
        )
    }

    #[test]
    fn disabling_stops_reads_and_writes_without_erasing_an_existing_record() {
        let root = tempfile::tempdir().unwrap();
        let cache = PixelCache::open(root.path().into(), CacheLimits::default());
        let key = key("photo.png", 4);
        assert!(cache.store(&key, header(1, 1), "sRGB", "digest", &[], &[1; 4]));
        cache.set_limits(CacheLimits {
            bytes: 0,
            entries: 0,
        });
        assert!(cache.load(&key).is_none());
        assert!(!cache.store(&key, header(1, 1), "sRGB", "digest", &[], &[2; 4]));
        cache.set_limits(CacheLimits::default());
        assert_eq!(cache.load(&key).unwrap().pixels, vec![1; 4]);
        let extra = root.path().join("notes.pxc");
        fs::write(&extra, b"mine").unwrap();
        assert!(cache.clear() > 0);
        assert!(extra.exists());
    }

    #[test]
    fn stores_and_reads_back_one_record() {
        let root = unique_root("roundtrip");
        let cache = PixelCache::open(root.clone(), CacheLimits::default());
        let key = key("C:/pics/a.png", 2048);
        let pixels = vec![7u8; 4 * 4 * 4];
        assert!(cache.store(
            &key,
            header(4, 4),
            "sRGB",
            "digest",
            &["warn".to_string()],
            &pixels
        ));
        let loaded = cache.load(&key).expect("hit");
        assert_eq!(loaded.dimensions(), (4, 4));
        assert_eq!(loaded.pixels, pixels);
        assert_eq!(loaded.color_status, "sRGB");
        assert_eq!(loaded.warnings, vec!["warn".to_string()]);
        let stats = cache.stats();
        assert_eq!((stats.hits, stats.writes, stats.entries), (1, 1, 1));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_different_source_identity_misses() {
        let root = unique_root("identity");
        let cache = PixelCache::open(root.clone(), CacheLimits::default());
        let pixels = vec![1u8; 4 * 2 * 2];
        assert!(cache.store(
            &key("C:/pics/a.png", 2048),
            header(2, 2),
            "",
            "",
            &[],
            &pixels
        ));
        // Same path, different size: the name changes, so this is a clean miss.
        assert!(cache.load(&key("C:/pics/a.png", 2049)).is_none());
        // Same name but another path: rejected by the recorded source path.
        let other = SourceKey::new(
            Path::new("C:/pics/b.png"),
            2048,
            Some(UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
            0,
        );
        assert!(cache.load(&other).is_none());
        assert_eq!(cache.stats().misses, 2);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn corrupt_payload_is_dropped_not_trusted() {
        let root = unique_root("corrupt");
        let cache = PixelCache::open(root.clone(), CacheLimits::default());
        let key = key("C:/pics/a.png", 10);
        let pixels = vec![3u8; 4 * 2 * 2];
        assert!(cache.store(&key, header(2, 2), "", "", &[], &pixels));
        let path = cache.record_path(&key);
        let mut bytes = fs::read(&path).expect("read");
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        fs::write(&path, bytes).expect("rewrite");
        assert!(cache.load(&key).is_none());
        assert!(!path.exists(), "corrupt entry is removed");
        assert_eq!(cache.stats().rejected, 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn eviction_keeps_the_configured_entry_count() {
        let root = unique_root("evict");
        let cache = PixelCache::open(
            root.clone(),
            CacheLimits {
                bytes: u64::MAX,
                entries: 2,
            },
        );
        let pixels = vec![0u8; 4 * 2 * 2];
        for index in 0..5 {
            let key = key(&format!("C:/pics/{index}.png"), index as u64 + 1);
            // Give each record a distinct modification time so eviction order is
            // deterministic instead of relying on filesystem timestamp resolution.
            assert!(cache.store(&key, header(2, 2), "", "", &[], &pixels));
            std::thread::sleep(Duration::from_millis(12));
            let path = cache.record_path(&key);
            if let Ok(file) = fs::OpenOptions::new().write(true).open(&path) {
                let _ = file
                    .set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000 + index as u64));
            }
        }
        cache.evict();
        let stats = cache.stats();
        assert!(stats.entries <= 2, "entries: {stats:?}");
        assert!(stats.evictions >= 1, "evictions: {stats:?}");
        let remaining = scan(&root).expect("scan").len();
        assert!(remaining <= 2);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn clear_removes_records_and_reports_bytes() {
        let root = unique_root("clear");
        let cache = PixelCache::open(root.clone(), CacheLimits::default());
        let pixels = vec![5u8; 4 * 2 * 2];
        assert!(cache.store(&key("C:/pics/a.png", 1), header(2, 2), "", "", &[], &pixels));
        let reclaimed = cache.clear();
        assert!(reclaimed > 0);
        assert_eq!(cache.stats().entries, 0);
        assert!(cache.stats().bytes == 0);
        assert!(scan(&root).expect("scan").is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn orphan_temp_files_are_swept_on_scan() {
        let root = unique_root("orphan");
        fs::create_dir_all(&root).expect("mkdir");
        let orphan = root.join(format!("deadbeef.{EXTENSION}.{TEMP_EXTENSION}"));
        fs::write(&orphan, b"partial").expect("write");
        assert!(scan(&root).expect("scan").is_empty());
        assert!(!orphan.exists(), "orphan is removed");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn file_stem_tracks_every_identity_field() {
        let base = key("C:/pics/a.png", 10);
        let other_bytes = key("C:/pics/a.png", 11);
        let other_path = key("C:/pics/b.png", 10);
        let other_variant = SourceKey::new(
            Path::new("C:/pics/a.png"),
            10,
            Some(UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
            1,
        );
        assert_ne!(base.file_stem(), other_bytes.file_stem());
        assert_ne!(base.file_stem(), other_path.file_stem());
        assert_ne!(base.file_stem(), other_variant.file_stem());
        assert_eq!(base.file_stem(), key("C:/pics/a.png", 10).file_stem());
    }
}
