//! AssetService construction, icons, the asset index and thread blobs.

use super::*;

impl AssetService {
    pub fn new(
        threads_dir: PathBuf,
        store: Arc<dyn ThreadStore>,
        internal_dir: Option<PathBuf>,
    ) -> Self {
        let cache_base = internal_dir
            .clone()
            .or_else(|| threads_dir.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| threads_dir.clone());
        let app_icons = app_icons::NativeAppIconResolver::new(&cache_base);
        let surface_icons = surface_icons::SurfaceIconStore::new(&cache_base);
        Self {
            threads_dir,
            store,
            internal_dir,
            app_icons,
            surface_icons,
            claims: Mutex::new(HashMap::new()),
            remote_claims: Mutex::new(HashMap::new()),
            remote_reader: std::sync::OnceLock::new(),
            index_lock: Mutex::new(()),
            workspace_reads: std::sync::atomic::AtomicUsize::new(0),
            remote_reads: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            test_body_bytes_read: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn with_app_icons(mut self, resolver: app_icons::NativeAppIconResolver) -> Self {
        self.app_icons = resolver;
        self
    }

    /// Resolves and caches a native `.app` bundle icon as a bounded 64x64 PNG, then mints a
    /// signed `/api/assets/{token}/native-app-icon.png` capability URL.
    pub fn mint_native_app_icon_for_bundle(
        &self,
        bundle_path: &str,
        allow_subprocess: bool,
    ) -> Result<AssetUrl, AssetError> {
        let cache_filename = self
            .app_icons
            .resolve_bundle_path(bundle_path, allow_subprocess)
            .map_err(|e| match e {
                app_icons::AppIconError::InvalidPath => AssetError::Outside,
                app_icons::AppIconError::NotFound => AssetError::NotFound,
                app_icons::AppIconError::Failed => AssetError::Storage,
            })?;
        self.mint(AssetSource::NativeAppIcon { cache_filename })
    }

    /// Pure lexical check (zero filesystem syscalls) returning `true` iff `bundle_path` is a
    /// clean `.app` path under one of this resolver's zero-TCC allowed application roots.
    pub fn is_app_bundle_path_allowed(&self, bundle_path: &str) -> bool {
        self.app_icons.is_path_within_allowed_roots(bundle_path)
    }

    /// Mints a capability URL for a native `.app` bundle icon ONLY if its PNG is already in the
    /// O(1) hot in-memory cache (zero `Info.plist`/`Resources` reads, zero subprocesses).
    pub fn mint_hot_cached_native_app_icon_for_bundle(
        &self,
        bundle_path: &str,
    ) -> Option<AssetUrl> {
        let cache_filename = self.app_icons.lookup_hot_cached_bundle_path(bundle_path)?;
        self.mint(AssetSource::NativeAppIcon { cache_filename })
            .ok()
    }

    /// Mints a capability URL for a native `.app` bundle icon ONLY if its PNG is already cached on
    /// disk (zero extraction, zero subprocesses).
    pub fn mint_cached_native_app_icon_for_bundle(&self, bundle_path: &str) -> Option<AssetUrl> {
        let cache_filename = self.app_icons.lookup_cached_bundle_path(bundle_path)?;
        self.mint(AssetSource::NativeAppIcon { cache_filename })
            .ok()
    }

    /// Validates and stores a bounded `data:image/png;base64,...` surface icon by SHA-256 hash.
    pub fn store_surface_icon_data_url(&self, data_url: &str) -> Option<String> {
        self.surface_icons.store_data_url(data_url)
    }

    /// Validates and stores raw PNG bytes for a surface tool icon by SHA-256 hash.
    pub fn store_surface_icon_png(&self, png_bytes: &[u8]) -> Option<String> {
        self.surface_icons.store_png(png_bytes)
    }

    /// Resolves a desktop `.app` bundle icon (reusing the native app icon disk cache) and stores
    /// it in the bounded surface-icon cache, returning its 64-hex SHA-256 hash.
    pub fn surface_icon_hash_for_bundle(
        &self,
        bundle_path: &str,
        allow_subprocess: bool,
    ) -> Option<String> {
        if let Some(cached) = self.surface_icons.lookup_bundle_hash(bundle_path) {
            return Some(cached);
        }
        let cache_filename = self
            .app_icons
            .resolve_bundle_path(bundle_path, allow_subprocess)
            .ok()?;
        let mut file = open_blob_no_follow(self.app_icons.cache_dir(), &cache_filename).ok()?;
        let mut bytes = Vec::new();
        use std::io::Read as _;
        file.by_ref()
            .take((surface_icons::MAX_SURFACE_ICON_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .ok()?;
        let hash = self.surface_icons.store_png(&bytes)?;
        self.surface_icons
            .remember_bundle_hash(bundle_path.to_owned(), hash.clone());
        Some(hash)
    }

    /// Mints a private capability URL (`/api/assets/{token}/surface-icon.png`) for a cached
    /// surface icon identified by its 64-hex SHA-256 digest.
    pub fn mint_surface_icon(&self, icon_hash: &str) -> Result<AssetUrl, AssetError> {
        if !goat2_contracts::tool_output_meta::is_valid_surface_icon_hash(icon_hash) {
            return Err(AssetError::InvalidId);
        }
        let cache_filename = format!("{icon_hash}.png");
        self.mint(AssetSource::SurfaceIcon { cache_filename })
    }

    #[cfg(test)]
    pub(crate) fn test_body_bytes_read(&self) -> u64 {
        self.test_body_bytes_read
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn reset_test_body_bytes_read(&self) {
        self.test_body_bytes_read
            .store(0, std::sync::atomic::Ordering::SeqCst);
    }

    pub(super) fn index_path(&self, thread_id: &ThreadId) -> Result<PathBuf, AssetError> {
        let dir = thread_folder(&self.threads_dir, thread_id).ok_or(AssetError::InvalidId)?;
        if !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
            return Err(AssetError::NotFound);
        }
        Ok(dir.join(INDEX_FILE))
    }

    pub(super) fn read_index(path: &Path) -> Result<Index, AssetError> {
        match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Index {
                    v: 1,
                    ..Index::default()
                });
            }
            Err(_) => return Err(AssetError::Storage),
            Ok(m) if !m.is_file() => return Err(AssetError::Storage),
            Ok(_) => {}
        }
        let bytes = std::fs::read(path).map_err(|_| AssetError::Storage)?;
        serde_json::from_slice(&bytes).map_err(|_| AssetError::Storage)
    }

    pub(super) fn write_index(path: &Path, index: &Index) -> Result<(), AssetError> {
        goat2_host_kit::durable_fs::write_json_atomic_private(path, index, false)
            .map_err(|_| AssetError::Storage)
    }

    /// Why no thread write can succeed in this data folder now (the thread store's
    /// [crate::store::ThreadStore::write_refusal]): checked before anything is staged.
    pub(crate) fn write_refusal(&self) -> Option<String> {
        self.store.write_refusal()
    }

    /// Run a write into `thread_id`'s folder under the store's write gate
    /// ([crate::store::ThreadStore::with_thread_write_gate]): the thread's lock is held and the
    /// hot log passed the append's identity check for the whole of `write`. Writes nested in an
    /// outer gated write of the same thread (same OS thread) run inside it. The gate is always the
    /// first lock taken (before the index lock and the uploads' locks), so lock order is fixed.
    ///
    /// Lock rule: `write` must not call the store for this thread (the store's lock is held).
    pub(crate) fn gated<R>(
        &self,
        thread_id: &ThreadId,
        write: impl FnOnce() -> R,
    ) -> Result<R, GateRefusal> {
        if GATED.with(|g| g.borrow().contains(thread_id)) {
            return Ok(write());
        }
        struct Held;
        impl Drop for Held {
            fn drop(&mut self) {
                GATED.with(|g| {
                    g.borrow_mut().pop();
                });
            }
        }
        let mut write = Some(write);
        let mut out = None;
        let result = self.store.with_thread_write_gate(thread_id, &mut |_dir| {
            GATED.with(|g| g.borrow_mut().push(thread_id.clone()));
            let _held = Held;
            if let Some(write) = write.take() {
                out = Some(write());
            }
        });
        match result {
            Ok(()) => out.ok_or(GateRefusal::Refused),
            Err(crate::store::StoreError::ThreadMissing(_)) => Err(GateRefusal::Missing),
            Err(e) => {
                tracing::warn!(
                    target: "goat2_host_assets::assets",
                    thread = %thread_id,
                    error = %e,
                    "write into the thread folder refused by the store's write gate"
                );
                Err(GateRefusal::Refused)
            }
        }
    }

    /// Keep a file with the thread under its attachment id. The same bytes again answer the same
    /// ref; other bytes under that id are a conflict.
    pub fn put_thread_blob(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        mime: &str,
        bytes: &[u8],
    ) -> Result<BlobRef, AssetError> {
        if !valid_new_attachment_id(attachment_id) {
            return Err(AssetError::InvalidId);
        }
        let mime = normalize_thread_blob_mime(mime)
            .ok_or(AssetError::UnsupportedType)?
            .to_string();
        let cap = if mime == "text/html" {
            MAX_THREAD_HTML
        } else {
            MAX_THREAD_BLOB
        };
        if bytes.len() > cap {
            return Err(AssetError::TooLarge);
        }
        self.gated(thread_id, || {
            self.put_thread_blob_gated(thread_id, attachment_id, &mime, bytes)
        })?
    }

    /// [Self::put_thread_blob] under the write gate: the blob file is written here (never through
    /// the store, whose lock the gate holds).
    fn put_thread_blob_gated(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        mime: &str,
        bytes: &[u8],
    ) -> Result<BlobRef, AssetError> {
        let path = self.index_path(thread_id)?;
        let _guard = self.index_lock.lock().map_err(|_| AssetError::Storage)?;
        let mut index = Self::read_index(&path)?;
        let digest = sha256_hex(bytes);
        if let Some(entry) = index.attachments.get(attachment_id) {
            return if entry.sha256 == digest && entry.mime == mime {
                Ok(entry.blob.clone())
            } else {
                Err(AssetError::Conflict)
            };
        }
        let thread_dir = path.parent().ok_or(AssetError::Storage)?;
        let ext = if mime == "text/html" {
            "html"
        } else {
            sniff_media_mime(bytes)
                .map(extension_for)
                .unwrap_or_else(|| extension_for(mime))
        };
        let name = format!("asset-{:08x}.{ext}", rand::random::<u32>());
        let blob = image_dedupe::keep_blob(thread_dir, &index, &name, mime, (bytes, &digest))?;
        index.v = 1;
        index.attachments.insert(
            attachment_id.to_string(),
            IndexEntry {
                blob: blob.clone(),
                mime: mime.to_string(),
                sha256: digest,
            },
        );
        if let Err(err) = Self::write_index(&path, &index) {
            let _ = std::fs::remove_file(thread_dir.join(&blob.path));
            return Err(err);
        }
        Ok(blob)
    }

    /// Keep a raster image from a completed tool output as a real image file under
    /// `<thread_dir>/blobs/<attachment_id>.<ext>` and record it in `assets.json` so
    /// `create_asset_url` and `/api/assets/{token}/{name}` serve it across reconnects, restarts,
    /// and Pen phone clients.
    ///
    /// Enforces [MAX_TOOL_OUTPUT_IMAGE_BYTES] and magic-byte sniffing restricted to the four safe
    /// raster formats (`image/png`, `image/jpeg`, `image/gif`, `image/webp`).
    pub fn put_tool_output_image_blob(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        bytes: &[u8],
    ) -> Result<(&'static str, BlobRef), AssetError> {
        if !valid_new_attachment_id(attachment_id) {
            return Err(AssetError::InvalidId);
        }
        if bytes.is_empty() {
            return Err(AssetError::UnsupportedType);
        }
        if bytes.len() > MAX_TOOL_OUTPUT_IMAGE_BYTES {
            return Err(AssetError::TooLarge);
        }
        let mime = match sniff_media_mime(bytes) {
            Some(m @ ("image/png" | "image/jpeg" | "image/gif" | "image/webp")) => m,
            _ => return Err(AssetError::UnsupportedType),
        };
        let ext = extension_for(mime);
        let blob_name = format!("{attachment_id}.{ext}");
        if !valid_blob_name(&blob_name) {
            return Err(AssetError::InvalidId);
        }
        self.gated(thread_id, || {
            self.put_tool_output_image_blob_gated(thread_id, attachment_id, mime, &blob_name, bytes)
        })?
    }

    /// Persist a generated image (up to [MAX_GENERATED_IMAGE_BYTES]) or video (up to
    /// [MAX_GENERATED_VIDEO_BYTES]) under `<thread_dir>/blobs/<attachment_id>.<ext>` and record it
    /// in `assets.json` as an `AssetSource::ThreadBlob` so `create_asset_url` and HTTP `206` Range
    /// streaming serve it cross-platform across reconnects, restarts, and paired mobile clients.
    pub fn put_generated_media_blob(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        bytes: &[u8],
    ) -> Result<(&'static str, BlobRef), AssetError> {
        if !valid_new_attachment_id(attachment_id) {
            return Err(AssetError::InvalidId);
        }
        if bytes.is_empty() {
            return Err(AssetError::UnsupportedType);
        }
        let mime = match sniff_media_mime(bytes) {
            Some(m @ ("image/png" | "image/jpeg" | "image/gif" | "image/webp")) => {
                if bytes.len() > MAX_GENERATED_IMAGE_BYTES {
                    return Err(AssetError::TooLarge);
                }
                m
            }
            Some(m @ ("video/mp4" | "video/webm" | "video/quicktime")) => {
                if bytes.len() > MAX_GENERATED_VIDEO_BYTES {
                    return Err(AssetError::TooLarge);
                }
                m
            }
            _ => return Err(AssetError::UnsupportedType),
        };
        let ext = extension_for(mime);
        let blob_name = format!("{attachment_id}.{ext}");
        if !valid_blob_name(&blob_name) {
            return Err(AssetError::InvalidId);
        }
        self.gated(thread_id, || {
            self.put_tool_output_image_blob_gated(thread_id, attachment_id, mime, &blob_name, bytes)
        })?
    }

    /// Read raw bytes of an indexed thread blob (bounded by [MAX_GENERATED_VIDEO_BYTES])
    /// for host-internal export operations such as saving a generated media blob to a validated path.
    pub fn read_generated_media_blob(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
    ) -> Result<Vec<u8>, AssetError> {
        use std::io::Read;
        self.gated(thread_id, || {
            let (file, _mime) = self.open_thread_blob_file(thread_id, attachment_id)?;
            let mut bytes = Vec::new();
            file.take(MAX_GENERATED_VIDEO_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| AssetError::Storage)?;
            if bytes.len() > MAX_GENERATED_VIDEO_BYTES {
                return Err(AssetError::TooLarge);
            }
            Ok(bytes)
        })?
    }

    fn put_tool_output_image_blob_gated(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        mime: &'static str,
        blob_name: &str,
        bytes: &[u8],
    ) -> Result<(&'static str, BlobRef), AssetError> {
        let thread_dir =
            thread_folder(&self.threads_dir, thread_id).ok_or(AssetError::InvalidId)?;
        if !std::fs::symlink_metadata(&thread_dir).is_ok_and(|m| m.is_dir()) {
            return Err(AssetError::NotFound);
        }
        let index_path = thread_dir.join(INDEX_FILE);
        let _guard = self.index_lock.lock().map_err(|_| AssetError::Storage)?;
        let mut index = Self::read_index(&index_path)?;
        let digest = sha256_hex(bytes);
        if let Some(entry) = index.attachments.get(attachment_id) {
            return if entry.sha256 == digest && entry.mime == mime {
                Ok((mime, entry.blob.clone()))
            } else {
                Err(AssetError::Conflict)
            };
        }
        let blob = image_dedupe::keep_blob(&thread_dir, &index, blob_name, mime, (bytes, &digest))?;
        let dest_path = thread_dir.join(&blob.path);
        index.v = 1;
        index.attachments.insert(
            attachment_id.to_string(),
            IndexEntry {
                blob: blob.clone(),
                mime: mime.to_string(),
                sha256: digest,
            },
        );
        if let Err(err) = Self::write_index(&index_path, &index) {
            let _ = std::fs::remove_file(&dest_path);
            return Err(err);
        }
        Ok((mime, blob))
    }

    pub(super) fn inspect_opened_asset_metadata(
        file: &mut std::fs::File,
        mime: &str,
    ) -> (Option<ImageDimensions>, Option<String>) {
        let file_revision = file
            .metadata()
            .ok()
            .and_then(|meta| strong_etag_from_metadata(&meta))
            .map(|etag| etag.trim_matches('"').to_owned())
            .filter(|rev| !rev.is_empty());
        let image_dimensions = if matches!(
            mime,
            "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/apng"
        ) {
            dimensions::sniff_image_dimensions_from_file(file)
        } else {
            None
        };
        (image_dimensions, file_revision)
    }

    /// An attachment upload's blob, already published into the thread's blobs (uploads.rs), kept
    /// under its attachment id with [Self::put_thread_blob]'s rule: the same blob and bytes again
    /// change nothing, anything else under that id is a conflict. Any type is kept; one outside
    /// [normalize_thread_blob_mime] is served as a download-safe octet stream ([Self::read_thread_blob]).
    pub(crate) fn adopt_thread_blob(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        mime: &str,
        blob: &BlobRef,
        sha256: &str,
    ) -> Result<(), AssetError> {
        if !valid_new_attachment_id(attachment_id) {
            return Err(AssetError::InvalidId);
        }
        self.gated(thread_id, || {
            self.adopt_thread_blob_gated(thread_id, attachment_id, mime, blob, sha256)
        })?
    }

    fn adopt_thread_blob_gated(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        mime: &str,
        blob: &BlobRef,
        sha256: &str,
    ) -> Result<(), AssetError> {
        let mime = mime
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let path = self.index_path(thread_id)?;
        let _guard = self.index_lock.lock().map_err(|_| AssetError::Storage)?;
        let mut index = Self::read_index(&path)?;
        if let Some(entry) = index.attachments.get(attachment_id) {
            return if entry.blob == *blob && entry.sha256 == sha256 && entry.mime == mime {
                Ok(())
            } else {
                Err(AssetError::Conflict)
            };
        }
        if mime.starts_with("image/")
            && let Some(thread_dir) = path.parent()
        {
            image_dedupe::share_uploaded(thread_dir, &index, blob, sha256);
        }
        index.v = 1;
        index.attachments.insert(
            attachment_id.to_string(),
            IndexEntry {
                blob: blob.clone(),
                mime,
                sha256: sha256.to_string(),
            },
        );
        Self::write_index(&path, &index)
    }

    /// Drop an attachment id's entry when it still names this blob (the upload sweep, before the
    /// blob itself goes). Best effort: a missing thread or index has nothing to drop.
    pub(crate) fn forget_thread_blob(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        blob: &BlobRef,
    ) {
        let _ = self.try_forget_thread_blob(thread_id, attachment_id, blob);
    }

    /// [`Self::forget_thread_blob`], reporting which step failed (a fixed kind, never a path)
    /// so a caller that must not leave a served blob behind can log it.
    pub(crate) fn try_forget_thread_blob(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        blob: &BlobRef,
    ) -> Result<(), &'static str> {
        self.gated(thread_id, || {
            self.try_forget_thread_blob_gated(thread_id, attachment_id, blob)
        })
        .map_err(|_| "write_gate")?
    }

    fn try_forget_thread_blob_gated(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        blob: &BlobRef,
    ) -> Result<(), &'static str> {
        let path = self.index_path(thread_id).map_err(|_| "index_path")?;
        let _guard = self.index_lock.lock().map_err(|_| "index_lock")?;
        let mut index = Self::read_index(&path).map_err(|_| "read_index")?;
        if index
            .attachments
            .get(attachment_id)
            .is_some_and(|entry| entry.blob == *blob)
        {
            index.attachments.remove(attachment_id);
            Self::write_index(&path, &index).map_err(|_| "write_index")?;
        }
        Ok(())
    }

    /// The kept file and its type.
    pub fn read_thread_blob(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
    ) -> Result<(Vec<u8>, String), AssetError> {
        if !valid_attachment_id(attachment_id) {
            return Err(AssetError::InvalidId);
        }
        let path = self.index_path(thread_id)?;
        let entry = {
            let _guard = self.index_lock.lock().map_err(|_| AssetError::Storage)?;
            Self::read_index(&path)?
                .attachments
                .get(attachment_id)
                .cloned()
                .ok_or(AssetError::NotFound)?
        };
        let bytes = self
            .store
            .read_blob(thread_id, &entry.blob)
            .map_err(|_| AssetError::NotFound)?;
        // Only a type this service keeps is served as such (an edited index serves bytes).
        let mime = normalize_thread_blob_mime(&entry.mime)
            .unwrap_or("application/octet-stream")
            .to_string();
        Ok((bytes, mime))
    }

    /// Sniffs duration and resolution from an existing thread blob without following symlinks or
    /// reading media payloads (`mdat` / `Cluster`). Returns `None` on missing, non-video,
    /// malformed, or unreadable blobs.
    pub fn sniff_thread_blob_video_metadata(
        &self,
        thread_id: &ThreadId,
        blob: &BlobRef,
    ) -> Option<video_metadata::VideoMetadata> {
        let thread_dir = thread_folder(&self.threads_dir, thread_id)?;
        if !std::fs::symlink_metadata(&thread_dir).is_ok_and(|m| m.is_dir()) {
            return None;
        }
        let blob_name = blob
            .path
            .strip_prefix("blobs/")
            .filter(|n| valid_blob_name(n))?;
        let blobs_dir = thread_dir.join("blobs");
        let mut file = open_blob_no_follow(&blobs_dir, blob_name).ok()?;
        video_metadata::sniff_video_metadata_from_file(&mut file)
    }

    /// Validate a public/unlisted YouTube URL for native multimodal pass-through without fetching
    /// or downloading media bytes on the host. Rejects file-only byte/line slice options.
    pub fn resolve_multimodal_url(
        &self,
        requested: &str,
        slice_options: Option<&youtube::FileSliceOptions>,
    ) -> Result<youtube::YouTubeMultimodalPassThrough, youtube::YouTubeMultimodalError> {
        let default_options = youtube::FileSliceOptions::default();
        youtube::resolve_youtube_multimodal_passthrough(
            requested,
            slice_options.unwrap_or(&default_options),
            youtube::MultimodalRouteKind::AssetReference,
        )
    }
}
