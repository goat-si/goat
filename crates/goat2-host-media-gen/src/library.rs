//! Persistent media library. All mutations for a data directory share one lock.
use crate::{error::MediaGenError, inputs::sniff_image_mime};
use goat2_contracts::{
    MEDIA_GENERATED_IMAGE_MAX_BYTES, MediaInputUploadResult, MediaKind, MediaLibraryItem,
    MediaLibraryOrigin, MediaLibraryPage,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    io::{Cursor, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
const MAX_ITEMS: usize = 5000;
const MAX_INPUTS: usize = 200;

fn storage(e: impl std::fmt::Display) -> MediaGenError {
    MediaGenError::Storage(format!("Media library storage: {e}"))
}
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}
fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), MediaGenError> {
    let parent = path.parent().ok_or_else(|| storage("missing parent"))?;
    fs::create_dir_all(parent).map_err(storage)?;
    if fs::canonicalize(parent).map_err(storage)? != parent {
        return Err(MediaGenError::PathDenied(
            "Library directory is not confined to the data directory.".into(),
        ));
    }
    let tmp = parent.join(format!(".{}.tmp", uuid::Uuid::new_v4().simple()));
    let result = (|| {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp, path)?;
        Ok::<_, std::io::Error>(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(storage)
}

#[derive(Serialize, Deserialize)]
struct Index {
    version: u32,
    items: Vec<MediaLibraryItem>,
}
impl Default for Index {
    fn default() -> Self {
        Self {
            version: 1,
            items: vec![],
        }
    }
}

#[derive(Clone)]
pub struct MediaLibrary {
    data_dir: PathBuf,
    root: PathBuf,
    lock: Arc<Mutex<()>>,
}
impl MediaLibrary {
    pub fn new(data_dir: &Path) -> Result<Self, MediaGenError> {
        let root = data_dir.join("media-gen/library");
        fs::create_dir_all(&root).map_err(storage)?;
        let root = fs::canonicalize(root).map_err(storage)?;
        let data_dir = fs::canonicalize(data_dir).map_err(storage)?;
        if root != data_dir.join("media-gen/library") {
            return Err(MediaGenError::PathDenied(
                "Library directory is not confined to the data directory.".into(),
            ));
        }
        let mut locks = LOCKS
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let lock = locks
            .entry(root.clone())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone();
        Ok(Self {
            data_dir,
            root,
            lock,
        })
    }
    fn read_index(&self) -> Result<Index, MediaGenError> {
        let path = self.root.join("index.json");
        match fs::symlink_metadata(&path) {
            Ok(meta) if !meta.file_type().is_file() => {
                return Err(MediaGenError::PathDenied(
                    "Library index is not a regular file.".into(),
                ));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Index::default()),
            Err(e) => return Err(storage(e)),
        }
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Index::default()),
            Err(e) => return Err(storage(e)),
        };
        match serde_json::from_slice::<Index>(&bytes) {
            Ok(index) if index.version == 1 => Ok(index),
            _ => {
                let quarantine = self.root.join(format!("index.json.corrupt-{}", now_ms()));
                fs::rename(&path, quarantine).map_err(storage)?;
                tracing::warn!("Corrupt media library index quarantined");
                Ok(Index::default())
            }
        }
    }
    fn write_index(&self, index: &Index) -> Result<(), MediaGenError> {
        atomic_write(
            &self.root.join("index.json"),
            &serde_json::to_vec(index).map_err(storage)?,
        )
    }
    pub fn blob_path(&self, id: &str, ext: &str) -> PathBuf {
        self.root.join("blobs").join(format!("{id}.{ext}"))
    }
    pub fn write_blob(&self, id: &str, ext: &str, bytes: &[u8]) -> Result<PathBuf, MediaGenError> {
        if !valid_id(id) || !matches!(ext, "png" | "jpg" | "webp" | "gif" | "mp4" | "webm" | "mov")
        {
            return Err(MediaGenError::InvalidRequest(
                "Invalid library blob name.".into(),
            ));
        }
        let path = self.blob_path(id, ext);
        atomic_write(&path, bytes)?;
        Ok(path)
    }
    fn remove_files(&self, item: &MediaLibraryItem) -> Result<(), MediaGenError> {
        if !valid_id(&item.id) {
            return Err(MediaGenError::PathDenied("Invalid library item id.".into()));
        }
        fn remove(path: &Path) -> Result<(), MediaGenError> {
            let parent = path.parent().ok_or_else(|| storage("missing parent"))?;
            match fs::canonicalize(parent) {
                Ok(canonical) if canonical == parent => {}
                Ok(_) => {
                    return Err(MediaGenError::PathDenied(
                        "Library directory is not confined to the data directory.".into(),
                    ));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(storage(e)),
            }
            match fs::remove_file(path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(storage(e)),
            }
        }
        if item.origin == MediaLibraryOrigin::Studio {
            let path = Path::new(&item.input_path);
            let expected = extension(&item.mime_type).map(|ext| self.blob_path(&item.id, ext));
            if expected.as_deref() != Some(path) {
                return Err(MediaGenError::PathDenied(
                    "Invalid library blob path.".into(),
                ));
            }
            remove(path)?;
        }
        for ext in ["png", "jpg"] {
            remove(
                &self
                    .root
                    .join("thumbs")
                    .join(format!("{}.{}", item.id, ext)),
            )?;
        }
        Ok(())
    }
    pub fn record(
        &self,
        mut item: MediaLibraryItem,
        source_path: Option<&str>,
    ) -> Result<MediaLibraryItem, MediaGenError> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut index = self.read_index()?;
        item.url = None;
        item.thumb_url = None;
        item.urls_expire_at_ms = None;
        item.source_item_id = source_path.and_then(|p| {
            index
                .items
                .iter()
                .find(|i| i.input_path == p)
                .map(|i| i.id.clone())
        });
        index.items.push(item.clone());
        let mut removed = Vec::new();
        while index.items.len() > MAX_ITEMS {
            let Some((pos, _)) = index
                .items
                .iter()
                .enumerate()
                .filter(|(_, i)| !i.saved)
                .min_by_key(|(_, i)| (i.created_at_ms, &i.id))
            else {
                break;
            };
            removed.push(index.items.remove(pos));
        }
        self.write_index(&index)?;
        // From here on the index is written, so an Err means exactly "the new item is not in the
        // index" (the caller may then delete its file): an evicted file that cannot be removed now
        // is logged instead of failing a record that already succeeded.
        let mut evicted_new = false;
        for old in &removed {
            if old.id == item.id {
                evicted_new = true;
            } else if let Err(err) = self.remove_files(old) {
                tracing::warn!(error = %err, "Failed to remove an evicted media library file");
            }
        }
        if evicted_new {
            return Err(storage("The library is full of saved items."));
        }
        Ok(item)
    }
    pub fn list(
        &self,
        kind: Option<MediaKind>,
        saved: Option<bool>,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<MediaLibraryPage, MediaGenError> {
        self.list_matching(kind, saved, cursor, limit, None, None)
    }
    pub fn list_matching(
        &self,
        kind: Option<MediaKind>,
        saved: Option<bool>,
        cursor: Option<&str>,
        limit: usize,
        attachment: Option<&str>,
        thread: Option<&str>,
    ) -> Result<MediaLibraryPage, MediaGenError> {
        if !(1..=100).contains(&limit) {
            return Err(MediaGenError::InvalidRequest("Invalid limit.".into()));
        }
        let cursor = cursor
            .map(|c| {
                let (t, id) = c
                    .split_once('.')
                    .ok_or_else(|| MediaGenError::InvalidRequest("Invalid cursor.".into()))?;
                let t = t
                    .parse::<u64>()
                    .map_err(|_| MediaGenError::InvalidRequest("Invalid cursor.".into()))?;
                if !valid_id(id) {
                    return Err(MediaGenError::InvalidRequest("Invalid cursor.".into()));
                }
                Ok((t, id.to_owned()))
            })
            .transpose()?;
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut index = self.read_index()?;
        let before = index.items.len();
        index.items.retain(|i| {
            i.origin != MediaLibraryOrigin::Thread || Path::new(&i.input_path).is_file()
        });
        if before != index.items.len() {
            self.write_index(&index)?;
        }
        let mut items: Vec<_> = index
            .items
            .into_iter()
            .filter(|i| {
                kind.as_ref().is_none_or(|k| &i.kind == k)
                    && saved.is_none_or(|s| i.saved == s)
                    && attachment.is_none_or(|a| {
                        i.origin == MediaLibraryOrigin::Thread
                            && i.attachment_id.as_deref() == Some(a)
                    })
                    && thread.is_none_or(|t| {
                        i.origin == MediaLibraryOrigin::Thread && i.thread_id.as_deref() == Some(t)
                    })
            })
            .collect();
        items.sort_by(|a, b| (b.created_at_ms, &b.id).cmp(&(a.created_at_ms, &a.id)));
        let total = items.len().try_into().unwrap_or(u32::MAX);
        if let Some((t, id)) = cursor {
            items.retain(|i| (i.created_at_ms, &i.id) < (t, &id));
        }
        let more = items.len() > limit;
        items.truncate(limit);
        let next_cursor = if more {
            items
                .last()
                .map(|i| format!("{}.{}", i.created_at_ms, i.id))
        } else {
            None
        };
        Ok(MediaLibraryPage {
            items,
            next_cursor,
            total,
        })
    }
    pub fn get(&self, id: &str) -> Result<Option<MediaLibraryItem>, MediaGenError> {
        if !valid_id(id) {
            return Ok(None);
        }
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        Ok(self.read_index()?.items.into_iter().find(|i| i.id == id))
    }
    pub fn set_saved(
        &self,
        id: &str,
        saved: bool,
    ) -> Result<Option<MediaLibraryItem>, MediaGenError> {
        if !valid_id(id) {
            return Ok(None);
        }
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut index = self.read_index()?;
        let Some(item) = index.items.iter_mut().find(|i| i.id == id) else {
            return Ok(None);
        };
        item.saved = saved;
        let item = item.clone();
        self.write_index(&index)?;
        Ok(Some(item))
    }
    pub fn delete(&self, id: &str) -> Result<bool, MediaGenError> {
        if !valid_id(id) {
            return Ok(false);
        }
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut index = self.read_index()?;
        let Some(pos) = index.items.iter().position(|i| i.id == id) else {
            return Ok(false);
        };
        let item = index.items.remove(pos);
        self.write_index(&index)?;
        self.remove_files(&item)?;
        Ok(true)
    }
    /// The roots an item's file is read under: a studio blob in studio scope, a thread blob in its
    /// own thread's scope. Refuses an item whose recorded path is not directly in that folder.
    fn item_roots(
        &self,
        item: &MediaLibraryItem,
    ) -> Result<crate::inputs::InputRoots, MediaGenError> {
        let expected_root = if item.origin == MediaLibraryOrigin::Studio {
            self.root.join("blobs")
        } else {
            let id = item
                .thread_id
                .as_deref()
                .ok_or_else(|| storage("missing thread"))?;
            let thread = goat2_contracts::ThreadId::new(id.to_owned());
            crate::service::validate_thread_id(&thread)?;
            self.data_dir.join("threads").join(id).join("blobs")
        };
        let path = Path::new(&item.input_path);
        if path.parent() != Some(expected_root.as_path()) {
            return Err(MediaGenError::PathDenied(
                "Invalid library blob path.".into(),
            ));
        }
        // The host itself serves the file: a studio blob reads in studio scope, a thread blob in its
        // own thread's scope (the parent check above already pins the folder).
        Ok(crate::inputs::InputRoots {
            workspace_root: None,
            thread_blobs_dir: (item.origin != MediaLibraryOrigin::Studio).then_some(expected_root),
            data_dir: Some(self.data_dir.clone()),
        })
    }
    pub fn read_item(&self, item: &MediaLibraryItem) -> Result<Vec<u8>, MediaGenError> {
        let roots = self.item_roots(item)?;
        if item.kind == MediaKind::Image {
            Ok(crate::inputs::read_image_input(
                &item.input_path,
                &roots,
                goat2_contracts::MEDIA_GENERATED_IMAGE_MAX_BYTES,
            )?
            .bytes)
        } else if item.kind == MediaKind::Video {
            Ok(crate::inputs::read_video_input(
                &item.input_path,
                &roots,
                goat2_contracts::MEDIA_GENERATED_VIDEO_MAX_BYTES,
            )?
            .bytes)
        } else {
            Err(MediaGenError::InvalidRequest("Unknown media kind.".into()))
        }
    }
    /// Opens an item's file for streaming (HTTP ranges) with the same confinement, size bound and
    /// type check as `read_item`, without reading it into memory. Returns the file at offset 0 and
    /// its length.
    pub fn open_item(&self, item: &MediaLibraryItem) -> Result<(fs::File, u64), MediaGenError> {
        use std::io::{Read, Seek, SeekFrom};
        let roots = self.item_roots(item)?;
        type Sniff = fn(&[u8]) -> Option<&'static str>;
        let (max, sniff): (usize, Sniff) = match item.kind {
            MediaKind::Image => (MEDIA_GENERATED_IMAGE_MAX_BYTES, sniff_image_mime),
            MediaKind::Video => (
                goat2_contracts::MEDIA_GENERATED_VIDEO_MAX_BYTES,
                crate::inputs::sniff_video_mime,
            ),
            _ => return Err(MediaGenError::InvalidRequest("Unknown media kind.".into())),
        };
        let (_, mut file, len) = crate::inputs::open_bounded_file(&item.input_path, &roots, max)?;
        let mut head = Vec::with_capacity(16);
        Read::by_ref(&mut file)
            .take(16)
            .read_to_end(&mut head)
            .map_err(storage)?;
        if sniff(&head).is_none() {
            return Err(MediaGenError::InvalidRequest(
                "Library file does not match its media kind.".into(),
            ));
        }
        file.seek(SeekFrom::Start(0)).map_err(storage)?;
        Ok((file, len))
    }
    pub fn thumbnail(
        &self,
        item: &MediaLibraryItem,
    ) -> Result<(Vec<u8>, &'static str), MediaGenError> {
        if item.kind != MediaKind::Image || !valid_id(&item.id) {
            return Err(MediaGenError::InvalidRequest("Not an image.".into()));
        }
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        for (ext, mime) in [("jpg", "image/jpeg"), ("png", "image/png")] {
            let path = self
                .root
                .join("thumbs")
                .join(format!("{}.{}", item.id, ext));
            match fs::symlink_metadata(&path) {
                Ok(_) => {
                    let roots = crate::inputs::InputRoots {
                        workspace_root: None,
                        thread_blobs_dir: None,
                        data_dir: Some(self.data_dir.clone()),
                    };
                    let input = crate::inputs::read_image_input(
                        &path.to_string_lossy(),
                        &roots,
                        MEDIA_GENERATED_IMAGE_MAX_BYTES,
                    )?;
                    if input.mime_type != mime {
                        return Err(storage("Invalid cached thumbnail type"));
                    }
                    return Ok((input.bytes, mime));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(storage(e)),
            }
        }
        let bytes = self.read_item(item)?;
        let img = image::load_from_memory(&bytes).map_err(storage)?;
        let alpha = img.color().has_alpha() && img.to_rgba8().pixels().any(|p| p.0[3] != 255);
        let img = if img.width() > 640 || img.height() > 640 {
            img.thumbnail(640, 640)
        } else {
            img
        };
        let mut output = Cursor::new(Vec::new());
        let (ext, mime) = if alpha {
            img.write_to(&mut output, image::ImageFormat::Png)
                .map_err(storage)?;
            ("png", "image/png")
        } else {
            let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut output, 80);
            enc.encode_image(&img).map_err(storage)?;
            ("jpg", "image/jpeg")
        };
        let bytes = output.into_inner();
        atomic_write(
            &self
                .root
                .join("thumbs")
                .join(format!("{}.{}", item.id, ext)),
            &bytes,
        )?;
        Ok((bytes, mime))
    }
    pub fn save_input(&self, bytes: &[u8]) -> Result<MediaInputUploadResult, MediaGenError> {
        if bytes.is_empty() || bytes.len() > MEDIA_GENERATED_IMAGE_MAX_BYTES {
            return Err(MediaGenError::InvalidRequest("Invalid image size.".into()));
        }
        let mime = sniff_image_mime(bytes)
            .ok_or_else(|| MediaGenError::InvalidRequest("Unsupported image.".into()))?;
        let ext = extension(mime)
            .ok_or_else(|| MediaGenError::InvalidRequest("Unsupported image.".into()))?;
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let dir = self.data_dir.join("media-gen/inputs");
        fs::create_dir_all(&dir).map_err(storage)?;
        let path = dir.join(format!("{}.{}", uuid::Uuid::new_v4().simple(), ext));
        atomic_write(&path, bytes)?;
        let mut entries: Vec<_> = fs::read_dir(&dir)
            .map_err(storage)?
            .filter_map(Result::ok)
            .filter_map(|e| {
                e.metadata()
                    .ok()
                    .filter(|m| m.is_file())
                    .map(|m| (m.modified().ok(), e.path()))
            })
            .collect();
        entries.sort();
        let excess = entries.len().saturating_sub(MAX_INPUTS);
        for (_, p) in entries.into_iter().filter(|(_, p)| p != &path).take(excess) {
            fs::remove_file(p).map_err(storage)?;
        }
        let dimensions = crate::imaging::image_dimensions(bytes);
        Ok(MediaInputUploadResult {
            path: path.to_string_lossy().into_owned(),
            mime_type: mime.into(),
            size_bytes: bytes.len() as u64,
            width: dimensions.map(|d| d.0),
            height: dimensions.map(|d| d.1),
        })
    }
}
pub fn valid_id(id: &str) -> bool {
    id.strip_prefix("ml_").is_some_and(|s| {
        s.len() == 32
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}
pub fn extension(mime: &str) -> Option<&'static str> {
    match mime {
        "image/png" => Some("png"),
        "image/jpeg" => Some("jpg"),
        "image/webp" => Some("webp"),
        "image/gif" => Some("gif"),
        "video/mp4" => Some("mp4"),
        "video/webm" => Some("webm"),
        "video/quicktime" => Some("mov"),
        _ => None,
    }
}

#[cfg(test)]
#[path = "library_tests.rs"]
mod tests;
