//! Flat image store compatible with the Python bridge's existing files, with
//! content-addressed dedupe.
//!
//! Layout: `<IMAGE_DIR>/<epoch>-<10 hex>.<png|jpg|jpeg|webp|gif>` plus a
//! `.<name>.json` sidecar `{mime, orig, size, at}`. Writes are atomic
//! (tmp + rename, a v3 improvement); quota enforcement is
//! oldest-first-by-mtime and counts sidecars, matching Python semantics.
//!
//! Dedupe: sha256 of the bytes is the blob identity. A repeat upload returns
//! the **existing URL/alias** (so old links stay stable) instead of writing a
//! duplicate file. The hash→alias index is persisted at
//! `<IMAGE_DIR>/.zen-dedupe-index.json` and rebuilt by scanning the store when
//! the index is absent or stale, so it also covers files created by the Python
//! bridge. Stats (hits, bytes saved) are exposed in the admin panel.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const INDEX_FILE: &str = ".zen-dedupe-index.json";

/// Strict name pattern: only files this bridge created may be served.
pub fn safe_image_name(name: &str) -> bool {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"^\d{10}-[0-9a-f]{10}\.(?:png|jpe?g|webp|gif)$")
            .expect("safe name regex")
    })
    .is_match(name)
}

pub fn mime_by_ext(ext: &str) -> Option<&'static str> {
    match ext {
        ".png" => Some("image/png"),
        ".jpg" | ".jpeg" => Some("image/jpeg"),
        ".webp" => Some("image/webp"),
        ".gif" => Some("image/gif"),
        _ => None,
    }
}

fn extension_for(orig_name: &str) -> String {
    let ext = Path::new(orig_name)
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy().to_ascii_lowercase()))
        .unwrap_or_default();
    if mime_by_ext(&ext).is_some() {
        ext
    } else {
        ".png".to_string()
    }
}

fn basename(orig_name: &str) -> String {
    Path::new(orig_name)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "image.png".to_string())
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sidecar {
    pub mime: String,
    pub orig: String,
    pub size: u64,
    pub at: String,
}

#[derive(Debug, Clone)]
pub struct StoredImage {
    pub name: String,
    pub path: String,
    pub url: String,
    pub mime: String,
    pub size: u64,
    /// True when the bytes already existed and the existing alias was returned.
    pub deduped: bool,
}

#[derive(Debug, Clone)]
pub struct StoredFile {
    pub name: String,
    pub mime: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("image exceeds {0} byte cap")]
    TooLarge(usize),
    #[error("store I/O failed: {0}")]
    Io(String),
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct StoreStats {
    pub dir: String,
    pub files: u64,
    pub images: u64,
    pub bytes: u64,
    pub quota_bytes: u64,
}

/// Dedupe accounting exposed via admin JSON.
#[derive(Debug, Clone, Default, Serialize)]
pub struct DedupeStats {
    pub hits: u64,
    pub saved_bytes: u64,
    pub indexed_blobs: u64,
}

struct DedupeState {
    index: Option<HashMap<String, String>>,
}

/// The flat public image store with content-addressed dedupe.
#[derive(Clone)]
pub struct ImageStore {
    pub dir: PathBuf,
    pub public_host: String,
    pub quota_bytes: u64,
    pub max_bytes: usize,
    dedupe: Arc<Mutex<DedupeState>>,
    dedupe_stats: Arc<Mutex<DedupeStats>>,
}

impl std::fmt::Debug for ImageStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageStore")
            .field("dir", &self.dir)
            .field("public_host", &self.public_host)
            .field("quota_bytes", &self.quota_bytes)
            .field("max_bytes", &self.max_bytes)
            .finish()
    }
}

impl ImageStore {
    pub fn new(dir: PathBuf, public_host: String, quota_bytes: u64, max_bytes: usize) -> Self {
        Self {
            dir,
            public_host,
            quota_bytes,
            max_bytes,
            dedupe: Arc::new(Mutex::new(DedupeState { index: None })),
            dedupe_stats: Arc::new(Mutex::new(DedupeStats::default())),
        }
    }

    fn count_image_files(&self) -> usize {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return 0;
        };
        entries
            .flatten()
            .filter(|e| safe_image_name(&e.file_name().to_string_lossy()))
            .count()
    }

    fn index_path(&self) -> PathBuf {
        self.dir.join(INDEX_FILE)
    }

    fn load_index_from_disk(&self) -> Option<HashMap<String, String>> {
        let raw = std::fs::read_to_string(self.index_path()).ok()?;
        serde_json::from_str::<HashMap<String, String>>(&raw).ok()
    }

    fn write_index_to_disk(&self, index: &HashMap<String, String>) {
        let Ok(json) = serde_json::to_vec(index) else {
            return;
        };
        let tmp = self
            .dir
            .join(format!(".tmp-index-{}", uuid::Uuid::new_v4().simple()));
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, self.index_path());
        }
    }

    /// Build the hash→alias map for the whole store (once per process until
    /// `rebuild_dedupe_index` is called). Covers files written by Python too.
    fn build_index(&self) -> HashMap<String, String> {
        let mut index: HashMap<String, String> = HashMap::new();
        let mut names: Vec<String> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if safe_image_name(&name) {
                    names.push(name);
                }
            }
        }
        // Newest name wins for duplicate content (deterministic enough).
        names.sort();
        for name in names {
            let path = self.dir.join(&name);
            if let Ok(bytes) = std::fs::read(&path) {
                index.insert(sha256_hex(&bytes), name);
            }
        }
        self.write_index_to_disk(&index);
        index
    }

    fn ensure_index_locked(&self, state: &mut DedupeState) -> HashMap<String, String> {
        if let Some(index) = &state.index {
            return index.clone();
        }
        let mut index = self.load_index_from_disk().unwrap_or_default();
        // Drop entries whose file disappeared (quota eviction/migration).
        index.retain(|_, name| self.dir.join(name).is_file());
        // Rebuild when the index is absent/empty or clearly incomplete (e.g.
        // files created by the Python bridge after the index was written).
        let image_files = self.count_image_files();
        let stale = index.is_empty() || index.len() < image_files;
        if stale {
            index = self.build_index();
        }
        state.index = Some(index.clone());
        index
    }

    /// Force a full rescan of the store (CLI `migrate-store --apply`).
    pub fn rebuild_dedupe_index(&self) -> DedupeStats {
        let mut state = self.dedupe.lock();
        state.index = None;
        let index = self.build_index();
        state.index = Some(index.clone());
        let mut stats = self.dedupe_stats.lock();
        stats.indexed_blobs = index.len() as u64;
        stats.clone()
    }

    pub fn dedupe_stats(&self) -> DedupeStats {
        let mut stats = self.dedupe_stats.lock().clone();
        let state = self.dedupe.lock();
        if let Some(index) = &state.index {
            stats.indexed_blobs = index.len() as u64;
        } else {
            stats.indexed_blobs = self
                .load_index_from_disk()
                .map(|i| i.len() as u64)
                .unwrap_or(0);
        }
        stats
    }

    /// Persist bytes as a store image; identical bytes return the existing
    /// alias (dedupe) instead of writing a duplicate file.
    pub fn persist_bytes(&self, orig_name: &str, raw: &[u8]) -> Result<StoredImage, StoreError> {
        self.persist_bytes_inner(orig_name, raw, true)
    }

    /// Internal variant used by tests/tools that want to bypass dedupe.
    pub fn persist_bytes_no_dedupe(
        &self,
        orig_name: &str,
        raw: &[u8],
    ) -> Result<StoredImage, StoreError> {
        self.persist_bytes_inner(orig_name, raw, false)
    }

    fn persist_bytes_inner(
        &self,
        orig_name: &str,
        raw: &[u8],
        dedupe: bool,
    ) -> Result<StoredImage, StoreError> {
        if raw.len() > self.max_bytes {
            return Err(StoreError::TooLarge(self.max_bytes));
        }
        if raw.is_empty() {
            return Err(StoreError::Io("empty upload".to_string()));
        }
        std::fs::create_dir_all(&self.dir).map_err(|e| StoreError::Io(e.to_string()))?;
        let hash = sha256_hex(raw);

        let mut dedupe_state = self.dedupe.lock();
        if dedupe {
            let index = self.ensure_index_locked(&mut dedupe_state);
            if let Some(existing) = index.get(&hash) {
                let path = self.dir.join(existing);
                if path.is_file() {
                    let mime = self
                        .sidecar(existing)
                        .map(|s| s.mime)
                        .or_else(|| {
                            Path::new(existing).extension().and_then(|e| {
                                mime_by_ext(&format!(".{}", e.to_string_lossy()))
                                    .map(|m| m.to_string())
                            })
                        })
                        .unwrap_or_else(|| "image/png".to_string());
                    let size = path.metadata().map(|m| m.len()).unwrap_or(raw.len() as u64);
                    {
                        let mut stats = self.dedupe_stats.lock();
                        stats.hits += 1;
                        stats.saved_bytes += raw.len() as u64;
                    }
                    let name = existing.clone();
                    let path_url = format!("/img/{}", name);
                    let url = format!("{}{}", self.public_host, path_url);
                    tracing::info!(
                        "[imghost] deduped {} -> {} ({} bytes saved)",
                        basename(orig_name),
                        name,
                        raw.len()
                    );
                    return Ok(StoredImage {
                        name,
                        path: path_url,
                        url,
                        mime,
                        size,
                        deduped: true,
                    });
                }
            }
        }

        let ext = extension_for(orig_name);
        let epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let random = uuid::Uuid::new_v4().simple().to_string();
        let name = format!("{}-{}{}", epoch, &random[..10], ext);
        let dest = self.dir.join(&name);

        // Atomic write: a crash or concurrent reader never sees a partial file.
        let tmp = self
            .dir
            .join(format!(".tmp-{}", uuid::Uuid::new_v4().simple()));
        std::fs::write(&tmp, raw).map_err(|e| StoreError::Io(e.to_string()))?;
        if let Err(e) = std::fs::rename(&tmp, &dest) {
            let _ = std::fs::remove_file(&tmp);
            return Err(StoreError::Io(e.to_string()));
        }

        let mime = mime_by_ext(&ext).unwrap_or("image/png");
        let meta = Sidecar {
            mime: mime.to_string(),
            orig: basename(orig_name),
            size: raw.len() as u64,
            at: crate::diagnostics::iso8601(SystemTime::now()),
        };
        let sidecar_tmp = self.dir.join(format!(".tmp-{}.json", random));
        let sidecar_dest = self.dir.join(format!("{}.json", name));
        if let Ok(json) = serde_json::to_vec(&meta) {
            if std::fs::write(&sidecar_tmp, json).is_ok() {
                let _ = std::fs::rename(&sidecar_tmp, &sidecar_dest);
            }
        }

        if dedupe {
            let mut index = dedupe_state.index.take().unwrap_or_default();
            index.insert(hash, name.clone());
            self.write_index_to_disk(&index);
            dedupe_state.index = Some(index);
        }
        drop(dedupe_state);

        self.enforce_quota();

        let path = format!("/img/{}", name);
        let url = format!("{}{}", self.public_host, path);
        tracing::info!(
            "[imghost] stored {} ({:.1} KB) -> {}",
            name,
            raw.len() as f64 / 1024.0,
            url
        );
        Ok(StoredImage {
            name,
            path,
            url,
            mime: mime.to_string(),
            size: raw.len() as u64,
            deduped: false,
        })
    }

    /// Read a stored image by its public name (strict pattern enforced).
    pub fn read(&self, name: &str) -> Option<StoredFile> {
        if !safe_image_name(name) {
            return None;
        }
        let path = self.dir.join(Path::new(name).file_name()?);
        if !path.is_file() {
            return None;
        }
        let bytes = std::fs::read(&path).ok()?;
        let mime = self
            .sidecar(name)
            .map(|s| s.mime)
            .or_else(|| {
                Path::new(name).extension().and_then(|e| {
                    mime_by_ext(&format!(".{}", e.to_string_lossy())).map(|m| m.to_string())
                })
            })
            .unwrap_or_else(|| "application/octet-stream".to_string());
        Some(StoredFile {
            name: name.to_string(),
            mime,
            bytes,
        })
    }

    pub fn sidecar(&self, name: &str) -> Option<Sidecar> {
        if !safe_image_name(name) {
            return None;
        }
        let raw = std::fs::read_to_string(self.dir.join(format!("{}.json", name))).ok()?;
        serde_json::from_str(&raw).ok()
    }

    /// Oldest-first eviction once the store exceeds the quota (sidecars count;
    /// the dedupe index file is bookkeeping and is excluded).
    pub fn enforce_quota(&self) {
        if self.quota_bytes == 0 {
            return;
        }
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) => {
                tracing::warn!("[imghost] quota check failed: {}", e);
                return;
            }
        };
        let mut files: Vec<(SystemTime, u64, PathBuf, bool)> = Vec::new();
        let mut total: u64 = 0;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue; // tmp files + dedupe index are bookkeeping
            }
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            let size = meta.len();
            let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
            files.push((mtime, size, entry.path(), safe_image_name(&name)));
            total += size;
        }
        if total <= self.quota_bytes {
            return;
        }
        files.sort_by_key(|(mtime, _, _, _)| *mtime);
        for (_, size, path, is_image) in files {
            if total <= self.quota_bytes {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(size);
                if is_image {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let mut state = self.dedupe.lock();
                    if let Some(index) = state.index.as_mut() {
                        index.retain(|_, alias| *alias != name);
                    }
                }
                tracing::info!(
                    "[imghost] quota evicted {} ({:.1} KB), store now {:.1} MB / {:.1} MB",
                    path.file_name().unwrap_or_default().to_string_lossy(),
                    size as f64 / 1024.0,
                    total as f64 / 1e6,
                    self.quota_bytes as f64 / 1e6
                );
            }
        }
    }

    pub fn stats(&self) -> StoreStats {
        let mut stats = StoreStats {
            dir: self.dir.display().to_string(),
            quota_bytes: self.quota_bytes,
            ..Default::default()
        };
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return stats;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            stats.files += 1;
            stats.bytes += meta.len();
            if safe_image_name(&name) {
                stats.images += 1;
            }
        }
        stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(dir: &Path) -> ImageStore {
        ImageStore::new(
            dir.to_path_buf(),
            "https://test.example".to_string(),
            2 * 1024 * 1024,
            12 * 1024 * 1024,
        )
    }

    #[test]
    fn safe_name_pattern() {
        assert!(safe_image_name("1789954124-49d1671d63.png"));
        assert!(safe_image_name("1789954124-49d1671d63.jpeg"));
        assert!(safe_image_name("1789954124-49d1671d63.jpg"));
        assert!(safe_image_name("1789954124-49d1671d63.webp"));
        assert!(safe_image_name("1789954124-49d1671d63.gif"));
        assert!(!safe_image_name(".upload-token"));
        assert!(!safe_image_name("notes.txt"));
        assert!(!safe_image_name("1789954124-49d1671d63.png.json"));
        assert!(!safe_image_name("1789954124-49d1671d63.exe"));
        assert!(!safe_image_name("../1789954124-49d1671d63.png"));
        assert!(!safe_image_name("178995412-49d1671d63.png"));
        assert!(!safe_image_name("1789954124-49D1671D63.png"));
        assert!(!safe_image_name(""));
    }

    #[test]
    fn persist_read_round_trip_and_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(dir.path());
        let bytes = b"\x89PNG\r\n\x1a\nfake";
        let stored = s
            .persist_bytes("/home/user/Pictures/cat.png", bytes)
            .unwrap();
        assert!(safe_image_name(&stored.name));
        assert_eq!(stored.path, format!("/img/{}", stored.name));
        assert_eq!(
            stored.url,
            format!("https://test.example/img/{}", stored.name)
        );
        assert_eq!(stored.mime, "image/png");
        assert!(!stored.deduped);
        let read = s.read(&stored.name).unwrap();
        assert_eq!(read.bytes, bytes);
        assert_eq!(read.mime, "image/png");
        let meta = s.sidecar(&stored.name).unwrap();
        assert_eq!(meta.orig, "cat.png");
        assert_eq!(meta.size, bytes.len() as u64);
        assert_eq!(meta.mime, "image/png");
    }

    #[test]
    fn duplicate_bytes_return_existing_alias_and_stats() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(dir.path());
        let bytes = b"\x89PNG\r\n\x1a\nsame-image-bytes";
        let first = s.persist_bytes("a.png", bytes).unwrap();
        let second = s.persist_bytes("copy-of-a.png", bytes).unwrap();
        assert!(second.deduped);
        assert_eq!(
            second.name, first.name,
            "same alias/URL for identical bytes"
        );
        assert_eq!(second.path, first.path);
        let files: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| safe_image_name(&e.file_name().to_string_lossy()))
            .collect();
        assert_eq!(files.len(), 1, "no duplicate image file written");
        let stats = s.dedupe_stats();
        assert_eq!(stats.hits, 1);
        assert_eq!(stats.saved_bytes, bytes.len() as u64);
        assert!(stats.indexed_blobs >= 1);
        // persistence: a fresh store over the same dir dedups too
        let s2 = store(dir.path());
        let third = s2.persist_bytes("third.png", bytes).unwrap();
        assert!(third.deduped);
        assert_eq!(third.name, first.name);
    }

    #[test]
    fn no_dedupe_variant_writes_distinct_files() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(dir.path());
        let bytes = b"\x89PNG\r\n\x1a\nsame";
        let first = s.persist_bytes_no_dedupe("a.png", bytes).unwrap();
        let second = s.persist_bytes_no_dedupe("b.png", bytes).unwrap();
        assert_ne!(first.name, second.name);
        assert!(!second.deduped);
    }

    #[test]
    fn index_covers_preexisting_python_files() {
        let dir = tempfile::tempdir().unwrap();
        let existing = "1789954124-49d1671d63.png";
        std::fs::write(dir.path().join(existing), b"python-era-bytes").unwrap();
        let s = store(dir.path());
        let stored = s.persist_bytes("again.png", b"python-era-bytes").unwrap();
        assert!(stored.deduped);
        assert_eq!(stored.name, existing);
    }

    #[test]
    fn persist_rejects_bad_names_and_oversize_and_empty() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(dir.path());
        // Unknown extension falls back to png (Python parity).
        let stored = s.persist_bytes("weird.exe", b"payload").unwrap();
        assert!(stored.name.ends_with(".png"));
        // Oversize
        let s = ImageStore::new(dir.path().to_path_buf(), String::new(), 0, 10);
        assert!(matches!(
            s.persist_bytes("x.png", &[0u8; 11]),
            Err(StoreError::TooLarge(10))
        ));
        // Empty upload is rejected in v3 (Python stored 0-byte files).
        assert!(s.persist_bytes("x.png", b"").is_err());
    }

    #[test]
    fn read_rejects_unsafe_names_and_missing_files() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(dir.path());
        std::fs::write(dir.path().join(".upload-token"), "secret").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "secret").unwrap();
        assert!(s.read(".upload-token").is_none());
        assert!(s.read("notes.txt").is_none());
        assert!(s.read("../../etc/passwd").is_none());
        assert!(s.read("1234567890-abcdef0123.png").is_none());
    }

    #[test]
    fn quota_evicts_oldest_first() {
        let dir = tempfile::tempdir().unwrap();
        let s = ImageStore::new(dir.path().to_path_buf(), String::new(), 700, 1024);
        for (name, age) in [
            ("0000000001-aaaaaaaaaa.png", 300u64),
            ("0000000002-bbbbbbbbbb.png", 100),
            ("0000000003-cccccccccc.png", 0),
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, vec![0u8; 300]).unwrap();
            let mtime = SystemTime::now() - std::time::Duration::from_secs(age);
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(mtime).unwrap();
        }
        s.enforce_quota();
        assert!(
            !dir.path().join("0000000001-aaaaaaaaaa.png").exists(),
            "oldest evicted"
        );
        assert!(
            dir.path().join("0000000003-cccccccccc.png").exists(),
            "newest survives"
        );
        let total: u64 = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("0000000"))
            .map(|e| e.metadata().unwrap().len())
            .sum();
        assert!(total <= 700);
    }

    #[test]
    fn stats_counts_files_and_images() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(dir.path());
        s.persist_bytes("a.png", b"aaa").unwrap();
        s.persist_bytes("b.jpg", b"bbbb").unwrap();
        std::fs::write(dir.path().join("orphan.txt"), b"x").unwrap();
        let stats = s.stats();
        assert_eq!(stats.images, 2);
        // images + sidecars + orphan file (dotfiles such as the dedupe index are excluded)
        assert_eq!(stats.files, 5);
        assert!(stats.bytes > 3 + 4);
    }
}
