//! Minting asset URLs and opening what a token names.

use super::*;

impl AssetService {
    /// A URL for this source, valid for [TOKEN_TTL]. The source must exist now; it is checked
    /// again when served.
    pub fn mint(&self, source: AssetSource) -> Result<AssetUrl, AssetError> {
        let (name, file, mime) = match &source {
            AssetSource::ThreadMediaFile { thread_id, path } => {
                let (file, mime, _) = self.open_thread_media_file(thread_id, path)?;
                let name = Path::new(path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or(AssetError::Outside)?
                    .to_owned();
                (name, file, mime)
            }
            AssetSource::ThreadBlob {
                thread_id,
                attachment_id,
            } => {
                let (file, mime) = self.open_thread_blob_file(thread_id, attachment_id)?;
                let name = format!("{attachment_id}.{}", extension_for(&mime));
                (name, file, mime)
            }
            AssetSource::WorkspaceFile { cwd, relative_path } => {
                let (file, path) = crate::files::file_io::open_asset_file(
                    cwd,
                    relative_path,
                    self.internal_dir.as_deref(),
                )
                .map_err(|_| AssetError::Outside)?;
                let mime = content_type_for_path(&path).to_string();
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("file")
                    .to_string();
                (name, file, mime)
            }
            AssetSource::HostMediaFile {
                canonical_path,
                #[cfg(unix)]
                dev,
                #[cfg(unix)]
                ino,
                mime,
                thread_id,
                allowed_network_root,
            } => {
                let (file, verified_mime, _) = self.open_host_media_file(
                    canonical_path,
                    #[cfg(unix)]
                    *dev,
                    #[cfg(unix)]
                    *ino,
                    mime,
                    thread_id.as_ref(),
                    allowed_network_root.as_deref(),
                )?;
                let name = canonical_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("file")
                    .to_string();
                (name, file, verified_mime)
            }
            AssetSource::ThreadReferencedFile {
                canonical_path,
                #[cfg(unix)]
                dev,
                #[cfg(unix)]
                ino,
                thread_id,
            } => {
                #[cfg(unix)]
                let pinned = Some((*dev, *ino));
                #[cfg(not(unix))]
                let pinned = None;
                let (file, mime) =
                    self.open_thread_referenced_file(canonical_path, pinned, thread_id)?;
                let name = canonical_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("file")
                    .to_string();
                (name, file, mime)
            }
            AssetSource::NativeAppIcon { cache_filename } => {
                if !app_icons::valid_icon_cache_filename(cache_filename) {
                    return Err(AssetError::InvalidId);
                }
                let file = open_blob_no_follow(self.app_icons.cache_dir(), cache_filename)?;
                (
                    "native-app-icon.png".to_string(),
                    file,
                    "image/png".to_string(),
                )
            }
            AssetSource::SurfaceIcon { cache_filename } => {
                if !app_icons::valid_icon_cache_filename(cache_filename) {
                    return Err(AssetError::InvalidId);
                }
                let file = open_blob_no_follow(self.surface_icons.cache_dir(), cache_filename)?;
                (
                    "surface-icon.png".to_string(),
                    file,
                    "image/png".to_string(),
                )
            }
        };
        self.mint_opened(source, file, name, mime)
    }

    pub(super) fn mint_opened(
        &self,
        source: AssetSource,
        mut file: std::fs::File,
        name: String,
        mime: String,
    ) -> Result<AssetUrl, AssetError> {
        let (image_dimensions, file_revision) =
            Self::inspect_opened_asset_metadata(&mut file, &mime);
        drop(file);
        let now = now_ms();
        let encoded_name = url::form_urlencoded::byte_serialize(name.as_bytes())
            .collect::<String>()
            .replace('+', "%20");
        // Reuse a still-fresh claim when the exact source AND strong `file_revision` match. A
        // content-addressed source (thread blobs, surface icons) always may: its bytes never change, so
        // the same URL is what lets a second mint (a reload, another window) hit the browser's immutable
        // copy (P14-2). Any other source (native app icons, mutable files and media) needs
        // `file_revision` to be Some, so any on-disk rewrite immediately mints a fresh URL.
        let can_reuse = source.is_content_addressed() || file_revision.is_some();
        if can_reuse {
            let min_reuse_expiry = now.saturating_add((TOKEN_TTL.as_millis() as u64) / 2);
            let claims = self
                .claims
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some((existing_token, existing_claim)) = claims.iter().find(|(_, c)| {
                c.source == source
                    && c.file_revision == file_revision
                    && c.expires_at_ms > min_reuse_expiry
            }) {
                return Ok(AssetUrl {
                    relative_url: format!("{ROUTE_PREFIX}/{existing_token}/{encoded_name}"),
                    expires_at: existing_claim.expires_at_ms,
                    image_dimensions,
                    file_revision,
                });
            }
        }
        let token: String = rand::random::<[u8; 32]>()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let expires_at_ms = now + TOKEN_TTL.as_millis() as u64;
        {
            let mut claims = self
                .claims
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            claims.retain(|_, c| c.expires_at_ms > now);
            if claims.len() >= MAX_CLAIMS
                && let Some(oldest) = claims
                    .iter()
                    .min_by_key(|(_, c)| c.expires_at_ms)
                    .map(|(k, _)| k.clone())
            {
                claims.remove(&oldest);
            }
            claims.insert(
                token.clone(),
                Claim {
                    source,
                    file_revision: file_revision.clone(),
                    expires_at_ms,
                },
            );
        }
        Ok(AssetUrl {
            relative_url: format!("{ROUTE_PREFIX}/{token}/{encoded_name}"),
            expires_at: expires_at_ms,
            image_dimensions,
            file_revision,
        })
    }

    /// Serve a minted URL: an unknown or expired token, or a source no longer valid, is not found.
    pub fn serve(&self, token: &str) -> Result<ServedAsset, AssetError> {
        self.serve_range(token, None)
    }

    /// Open the kept thread blob file symlink-safely without reading its payload into RAM.
    pub(super) fn open_thread_blob_file(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
    ) -> Result<(std::fs::File, String), AssetError> {
        if !valid_attachment_id(attachment_id) {
            return Err(AssetError::InvalidId);
        }
        let thread_dir =
            thread_folder(&self.threads_dir, thread_id).ok_or(AssetError::InvalidId)?;
        if !std::fs::symlink_metadata(&thread_dir).is_ok_and(|m| m.is_dir()) {
            return Err(AssetError::NotFound);
        }
        let index_path = thread_dir.join(INDEX_FILE);
        let entry = {
            let _guard = self.index_lock.lock().map_err(|_| AssetError::Storage)?;
            Self::read_index(&index_path)?
                .attachments
                .get(attachment_id)
                .cloned()
                .ok_or(AssetError::NotFound)?
        };
        let blob_name = entry
            .blob
            .path
            .strip_prefix("blobs/")
            .filter(|n| valid_blob_name(n))
            .ok_or(AssetError::NotFound)?;
        let blobs_dir = thread_dir.join("blobs");
        let file = open_blob_no_follow(&blobs_dir, blob_name)?;
        if self.write_refusal().is_none() {
            tighten_existing_dir(&blobs_dir);
            tighten_open_file(&file);
        }
        // Only a type this service keeps is served as such (an edited index serves bytes).
        let mime = normalize_thread_blob_mime(&entry.mime)
            .unwrap_or("application/octet-stream")
            .to_string();
        Ok((file, mime))
    }

    /// Resolve a minted token and open the underlying file (symlink-safely) with parsed range
    /// metadata, reading zero payload bytes.
    pub(super) fn open_for_http(
        &self,
        token: &str,
        range: Option<&str>,
        if_range: Option<&str>,
    ) -> Result<OpenedAsset, AssetError> {
        let source = {
            let claims = self
                .claims
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let claim = claims.get(token).ok_or(AssetError::NotFound)?;
            if claim.expires_at_ms <= now_ms() {
                return Err(AssetError::NotFound);
            }
            claim.source.clone()
        };
        let immutable = source.is_content_addressed();
        let within = match &source {
            AssetSource::ThreadMediaFile { thread_id, .. }
            | AssetSource::ThreadBlob { thread_id, .. } => {
                thread_folder(&self.threads_dir, thread_id)
            }
            AssetSource::HostMediaFile { canonical_path, .. }
            | AssetSource::ThreadReferencedFile { canonical_path, .. } => {
                Some(canonical_path.clone())
            }
            _ => None,
        };
        let (file, content_type, enforce_workspace_cap, verified_len) = match source {
            AssetSource::ThreadMediaFile { thread_id, path } => {
                let (file, mime, actual_len) = self.open_thread_media_file(&thread_id, &path)?;
                (file, mime, true, Some(actual_len))
            }
            AssetSource::ThreadBlob {
                thread_id,
                attachment_id,
            } => {
                let (file, mime) = self.open_thread_blob_file(&thread_id, &attachment_id)?;
                (file, mime, false, None)
            }
            AssetSource::WorkspaceFile { cwd, relative_path } => {
                // Resolved again with the asset rules and opened without following links (P3-F).
                let (mut file, path) = crate::files::file_io::open_asset_file(
                    &cwd,
                    &relative_path,
                    self.internal_dir.as_deref(),
                )
                .map_err(|_| AssetError::Outside)?;
                let meta = file.metadata().map_err(|_| AssetError::NotFound)?;
                let actual_len = if range.is_some() && meta.len() >= 512 {
                    meta.len()
                } else {
                    let cap = meta.len().max(MAX_WORKSPACE_FILE);
                    host_media::verify_actual_file_len_allow_empty(&mut file, meta.len(), cap)?
                };
                (
                    file,
                    content_type_for_path(&path).to_string(),
                    true,
                    Some(actual_len),
                )
            }
            AssetSource::HostMediaFile {
                canonical_path,
                #[cfg(unix)]
                dev,
                #[cfg(unix)]
                ino,
                mime,
                thread_id,
                allowed_network_root,
            } => {
                let (file, verified_mime, actual_len) = self.open_host_media_file(
                    &canonical_path,
                    #[cfg(unix)]
                    dev,
                    #[cfg(unix)]
                    ino,
                    &mime,
                    thread_id.as_ref(),
                    allowed_network_root.as_deref(),
                )?;
                (file, verified_mime, true, Some(actual_len))
            }
            AssetSource::ThreadReferencedFile {
                canonical_path,
                #[cfg(unix)]
                dev,
                #[cfg(unix)]
                ino,
                thread_id,
            } => {
                #[cfg(unix)]
                let pinned = Some((dev, ino));
                #[cfg(not(unix))]
                let pinned = None;
                let (mut file, mime) =
                    self.open_thread_referenced_file(&canonical_path, pinned, &thread_id)?;
                let meta = file.metadata().map_err(|_| AssetError::NotFound)?;
                let actual_len = if range.is_some() && meta.len() >= 512 {
                    meta.len()
                } else {
                    let cap = meta.len().max(MAX_WORKSPACE_FILE);
                    host_media::verify_actual_file_len_allow_empty(&mut file, meta.len(), cap)?
                };
                (file, mime, true, Some(actual_len))
            }
            AssetSource::NativeAppIcon { cache_filename } => {
                if !app_icons::valid_icon_cache_filename(&cache_filename) {
                    return Err(AssetError::NotFound);
                }
                let file = open_blob_no_follow(self.app_icons.cache_dir(), &cache_filename)?;
                (file, "image/png".to_string(), false, None)
            }
            AssetSource::SurfaceIcon { cache_filename } => {
                if !app_icons::valid_icon_cache_filename(&cache_filename) {
                    return Err(AssetError::NotFound);
                }
                let file = open_blob_no_follow(self.surface_icons.cache_dir(), &cache_filename)?;
                (file, "image/png".to_string(), false, None)
            }
        };
        let meta = file.metadata().map_err(|_| AssetError::NotFound)?;
        let total = verified_len.unwrap_or(meta.len());
        let etag = strong_etag_from_metadata(&meta);
        let effective_range = if if_range_matches(if_range, etag.as_deref()) {
            range
        } else {
            None
        };
        match parse_range(effective_range, total) {
            RangeAsk::Unsatisfiable => Err(AssetError::Unsatisfiable(total)),
            RangeAsk::Bytes(start, end) => Ok(OpenedAsset {
                file,
                within,
                content_type,
                etag,
                total,
                range: Some((start, end)),
                enforce_workspace_cap,
                immutable,
            }),
            RangeAsk::Whole => {
                if enforce_workspace_cap && total > MAX_WORKSPACE_FILE {
                    return Err(AssetError::TooLarge);
                }
                Ok(OpenedAsset {
                    file,
                    within,
                    content_type,
                    etag,
                    total,
                    range: None,
                    enforce_workspace_cap,
                    immutable,
                })
            }
        }
    }

    /// [Self::serve] for an HTTP `Range` header: both workspace files and thread blobs answer a
    /// valid byte range with 206 Partial Content (`RangeAsk::Bytes`), or 416 when unsatisfiable
    /// (enabling video/audio scrubbing on thread attachments as well as large workspace file
    /// paging); a request without a range gets the whole asset.
    pub fn serve_range(&self, token: &str, range: Option<&str>) -> Result<ServedAsset, AssetError> {
        use std::io::{Read, Seek, SeekFrom};
        let opened = self.open_for_http(token, range, None)?;
        let _slot = WorkspaceRead::take(&self.workspace_reads).ok_or(AssetError::Busy)?;
        let mut file = opened.file;
        let total = opened.total;
        match opened.range {
            Some((start, end)) => {
                file.seek(SeekFrom::Start(start))
                    .map_err(|_| AssetError::NotFound)?;
                let mut bytes = Vec::new();
                file.take(end - start + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|_| AssetError::NotFound)?;
                #[cfg(test)]
                self.test_body_bytes_read
                    .fetch_add(bytes.len() as u64, std::sync::atomic::Ordering::SeqCst);
                if bytes.is_empty() {
                    return Err(AssetError::Unsatisfiable(0));
                }
                let end = start + (bytes.len() as u64) - 1;
                Ok(ServedAsset {
                    bytes,
                    content_type: opened.content_type,
                    total,
                    range: Some((start, end)),
                })
            }
            None => {
                let mut bytes = Vec::new();
                if opened.enforce_workspace_cap {
                    file.take(MAX_WORKSPACE_FILE + 1)
                        .read_to_end(&mut bytes)
                        .map_err(|_| AssetError::NotFound)?;
                    if bytes.len() as u64 > MAX_WORKSPACE_FILE {
                        return Err(AssetError::TooLarge);
                    }
                } else {
                    file.read_to_end(&mut bytes)
                        .map_err(|_| AssetError::NotFound)?;
                }
                #[cfg(test)]
                self.test_body_bytes_read
                    .fetch_add(bytes.len() as u64, std::sync::atomic::Ordering::SeqCst);
                Ok(ServedAsset {
                    bytes,
                    content_type: opened.content_type,
                    total,
                    range: None,
                })
            }
        }
    }
}
