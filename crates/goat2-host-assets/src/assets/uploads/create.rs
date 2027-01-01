//! Creating, listing, discarding and receiving attachment uploads, and publishing their bytes.

use super::*;

impl AttachmentUploads {
    /// `create_attachment_upload_url`: a new upload (or replay for the same key); without a thread, a draft upload.
    pub fn create(
        &self,
        thread_id: Option<&ThreadId>,
        client_request_id: &str,
        request: AttachmentUploadRequest,
    ) -> Result<AttachmentUploadUrl, CreateError> {
        self.create_inner(thread_id, None, None, client_request_id, request)
    }

    pub fn create_for_caller(
        &self,
        thread_id: &ThreadId,
        caller: &ThreadId,
        client_request_id: &str,
        request: AttachmentUploadRequest,
    ) -> Result<AttachmentUploadUrl, CreateError> {
        self.create_inner(
            Some(thread_id),
            Some(caller),
            None,
            client_request_id,
            request,
        )
    }

    pub(super) fn create_inner(
        &self,
        thread_id: Option<&ThreadId>,
        caller: Option<&ThreadId>,
        peer_owner: Option<&str>,
        client_request_id: &str,
        request: AttachmentUploadRequest,
    ) -> Result<AttachmentUploadUrl, CreateError> {
        if let Some(id) = thread_id.filter(|id| !is_draft(id)) {
            return self
                .assets
                .gated(id, || {
                    self.create_unlocked(thread_id, caller, peer_owner, client_request_id, request)
                })
                .map_err(|refusal| match refusal {
                    GateRefusal::Missing => CreateError::ThreadNotFound,
                    GateRefusal::Refused => CreateError::Storage,
                })?;
        }
        if self.assets.write_refusal().is_some() {
            return Err(CreateError::Storage);
        }
        self.create_unlocked(thread_id, caller, peer_owner, client_request_id, request)
    }

    fn create_unlocked(
        &self,
        thread_id: Option<&ThreadId>,
        caller: Option<&ThreadId>,
        peer_owner: Option<&str>,
        client_request_id: &str,
        request: AttachmentUploadRequest,
    ) -> Result<AttachmentUploadUrl, CreateError> {
        let draft = draft_id();
        let thread_id = match thread_id {
            Some(id) => id,
            None => {
                crate::assets::create_owner_only_dir(&self.drafts_dir)
                    .map_err(|_| CreateError::Storage)?;
                &draft
            }
        };
        let thread_dir = self.thread_dir(thread_id).ok_or(if is_draft(thread_id) {
            CreateError::Storage
        } else {
            CreateError::ThreadNotFound
        })?;
        let lock = self.thread_lock(thread_id);
        let _guard = lock.lock().map_err(|_| CreateError::Storage)?;
        let mut record = Self::read_record(&thread_dir).map_err(|_| CreateError::Storage)?;
        if let Some((id, upload)) = record
            .uploads
            .iter()
            .find(|(_, u)| u.client_request_id == client_request_id)
        {
            return if upload.request == request
                && upload.made_by.as_ref() == caller
                && upload.peer_owner.as_deref() == peer_owner
            {
                Ok(upload.answer(thread_id, id))
            } else {
                Err(CreateError::Conflict)
            };
        }
        let (kind, name, mime_type, size_bytes) = match &request {
            AttachmentUploadRequest::Image {
                name,
                mime_type,
                size_bytes,
            } => ("image", name.clone(), image_mime(*mime_type), *size_bytes),
            AttachmentUploadRequest::File {
                name,
                mime_type,
                size_bytes,
            } => {
                // v1 AttachmentUpload.ts:88-91: an SVG file keeps an .svg name.
                let name =
                    if is_svg(name, mime_type) && !name.to_ascii_lowercase().ends_with(".svg") {
                        format!("{name}.svg")
                    } else {
                        name.clone()
                    };
                ("file", name, mime_type.as_str(), *size_bytes)
            }
        };
        let now = self.now();
        let attachment_id = crate::util::new_id("att");
        let upload = Upload {
            client_request_id: client_request_id.to_string(),
            made_by: caller.cloned(),
            peer_owner: peer_owner.map(str::to_owned),
            discarded_at: None,
            request: request.clone(),
            kind: kind.to_string(),
            name,
            // v1 AttachmentClaims.ts:150: the MIME type is sent lower-case.
            mime_type: mime_type.to_ascii_lowercase(),
            size_bytes,
            token: crate::util::new_token(),
            created_at: now,
            expires_at: now + ATTACHMENT_UPLOAD_URL_TTL_MS,
            blob: None,
            sha256: None,
            uploaded_at: None,
            sent_at: None,
            sent_by_request: None,
            swept_at: None,
            bound_to: None,
            bound_at: None,
            binding: None,
            duration_ms: None,
            width: None,
            height: None,
        };
        let answer = upload.answer(thread_id, &attachment_id);
        record.v = 1;
        record.uploads.insert(attachment_id, upload);
        Self::write_record(&thread_dir, &record).map_err(|_| CreateError::Storage)?;
        Ok(answer)
    }

    /// List this caller's live, unsent claims.
    pub fn pending(&self, thread_id: &ThreadId, caller: &ThreadId) -> Vec<PendingUpload> {
        let lock = self.thread_lock(thread_id);
        let _guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(record) = self
            .thread_dir(thread_id)
            .and_then(|dir| Self::read_record(&dir).ok())
        else {
            return Vec::new();
        };
        record
            .uploads
            .into_iter()
            .filter_map(|(id, u)| {
                (u.made_by.as_ref() == Some(caller)
                    && u.sent_at.is_none()
                    && u.swept_at.is_none()
                    && u.discarded_at.is_none())
                .then_some(PendingUpload {
                    attachment_id: id,
                    metadata: u.request,
                    expires_at: u.expires_at,
                    uploaded: u.blob.is_some(),
                    duration_ms: u.duration_ms,
                    width: u.width,
                    height: u.height,
                })
            })
            .collect()
    }

    /// Remove a caller's unsent upload while retaining its idempotency key.
    pub fn discard(
        &self,
        thread_id: &ThreadId,
        caller: &ThreadId,
        attachment_id: &str,
    ) -> Result<(), DiscardError> {
        if is_draft(thread_id) {
            if self.assets.write_refusal().is_some() {
                return Err(DiscardError::Storage);
            }
            return self.discard_unlocked(thread_id, caller, attachment_id);
        }
        self.assets
            .gated(thread_id, || {
                self.discard_unlocked(thread_id, caller, attachment_id)
            })
            .map_err(|refusal| match refusal {
                GateRefusal::Missing => DiscardError::NotFound,
                GateRefusal::Refused => DiscardError::Storage,
            })?
    }

    fn discard_unlocked(
        &self,
        thread_id: &ThreadId,
        caller: &ThreadId,
        attachment_id: &str,
    ) -> Result<(), DiscardError> {
        let lock = self.thread_lock(thread_id);
        let _guard = lock.lock().map_err(|_| DiscardError::Storage)?;
        let dir = self.thread_dir(thread_id).ok_or(DiscardError::NotFound)?;
        let mut record = Self::read_record(&dir).map_err(|_| DiscardError::Storage)?;
        let u = record
            .uploads
            .get_mut(attachment_id)
            .ok_or(DiscardError::NotFound)?;
        if u.made_by.as_ref() != Some(caller) {
            return Err(DiscardError::NotOwner);
        }
        if u.sent_at.is_some() {
            return Err(DiscardError::Sent);
        }
        if u.swept_at.is_some() {
            return Err(DiscardError::Swept);
        }
        if u.discarded_at.is_some() {
            return Err(DiscardError::Discarded);
        }
        let name = Self::blob_name(attachment_id, u);
        if !valid_blob_file(&name) {
            return Err(DiscardError::Storage);
        }
        let blob = BlobRef {
            path: format!("{BLOB_DIR}/{name}"),
            size_bytes: u.size_bytes,
        };
        let blobs = dir.join(BLOB_DIR);
        match std::fs::symlink_metadata(&blobs) {
            Ok(meta) if meta.is_dir() => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(DiscardError::Storage),
        }
        match std::fs::remove_file(dir.join(&blob.path)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(DiscardError::Storage),
        }
        let path = self
            .assets
            .index_path(thread_id)
            .map_err(|_| DiscardError::Storage)?;
        let _index_guard = self
            .assets
            .index_lock
            .lock()
            .map_err(|_| DiscardError::Storage)?;
        let mut index = AssetService::read_index(&path).map_err(|_| DiscardError::Storage)?;
        if index
            .attachments
            .get(attachment_id)
            .is_some_and(|entry| entry.blob == blob)
        {
            index.attachments.remove(attachment_id);
            AssetService::write_index(&path, &index).map_err(|_| DiscardError::Storage)?;
        }
        u.discarded_at = Some(self.now());
        u.blob = None;
        u.sha256 = None;
        Self::write_record(&dir, &record).map_err(|_| DiscardError::Storage)
    }

    /// Removes one unowned, unsent, unbound draft upload from the `_drafts` area (`delete_attachment_upload`, #6592),
    /// preserving its idempotency record. Never touches agent-owned (`made_by`), peer-staged (`peer_owner`),
    /// already-sent, or thread-bound uploads.
    pub fn discard_draft_upload(&self, attachment_id: &str) -> Result<(), DiscardError> {
        if self.assets.write_refusal().is_some() {
            return Err(DiscardError::Storage);
        }
        let thread_id = draft_id();
        let lock = self.thread_lock(&thread_id);
        let _guard = lock.lock().map_err(|_| DiscardError::Storage)?;
        let dir = self.thread_dir(&thread_id).ok_or(DiscardError::NotFound)?;
        let mut record = Self::read_record(&dir).map_err(|_| DiscardError::Storage)?;
        let u = record
            .uploads
            .get_mut(attachment_id)
            .ok_or(DiscardError::NotFound)?;
        if u.made_by.is_some() || u.peer_owner.is_some() {
            return Err(DiscardError::NotOwner);
        }
        if u.sent_at.is_some() || u.bound_to.is_some() || u.binding.is_some() {
            return Err(DiscardError::Sent);
        }
        if u.swept_at.is_some() {
            return Err(DiscardError::Swept);
        }
        if u.discarded_at.is_some() {
            return Err(DiscardError::Discarded);
        }
        let name = Self::blob_name(attachment_id, u);
        if !valid_blob_file(&name) {
            return Err(DiscardError::Storage);
        }
        let blob_path = format!("{BLOB_DIR}/{name}");
        let blobs = dir.join(BLOB_DIR);
        match std::fs::symlink_metadata(&blobs) {
            Ok(meta) if meta.is_dir() => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(DiscardError::Storage),
        }
        match std::fs::remove_file(dir.join(&blob_path)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(DiscardError::Storage),
        }
        u.discarded_at = Some(self.now());
        u.blob = None;
        u.sha256 = None;
        Self::write_record(&dir, &record).map_err(|_| DiscardError::Storage)
    }

    /// The upload a token names, when the token is this upload's and has not expired.
    fn claim(&self, token: &str) -> Result<(ThreadId, String, Upload), UploadError> {
        let (thread_id, attachment_id, secret) = parse_token(token).ok_or(UploadError::NotFound)?;
        let thread_dir = self.thread_dir(&thread_id).ok_or(UploadError::NotFound)?;
        let lock = self.thread_lock(&thread_id);
        let _guard = lock.lock().map_err(|_| UploadError::Storage)?;
        let record = Self::read_record(&thread_dir).map_err(|_| UploadError::Storage)?;
        let upload = record
            .uploads
            .get(&attachment_id)
            .filter(|u| {
                same_secret(&u.token, &secret)
                    && u.swept_at.is_none()
                    && u.discarded_at.is_none()
                    && u.bound_to.is_none()
                    && u.binding.is_none()
            })
            .ok_or(UploadError::NotFound)?;
        if upload.expires_at <= self.now() {
            return Err(UploadError::NotFound);
        }
        Ok((thread_id, attachment_id, upload.clone()))
    }

    /// Internal senders use the same streaming PUT and publication checks as the HTTP route.
    pub async fn put_stream(
        self: Arc<Self>,
        token: String,
        size: u64,
        stream: impl futures_util::Stream<Item = std::io::Result<Vec<u8>>> + Send + 'static,
    ) -> Result<ChatAttachment, UploadError> {
        self.put(token, Some(size), axum::body::Body::from_stream(stream))
            .await
    }

    /// `PUT /api/attachments/upload/{token}`: stream the body to a part file (no record or host
    /// lock held), stop as soon as it passes `sizeBytes`, then publish it into the thread's blobs
    /// without replacing anything (v1 AttachmentUpload.ts:141-248).
    pub async fn put(
        self: Arc<Self>,
        token: String,
        content_length: Option<u64>,
        body: axum::body::Body,
    ) -> Result<ChatAttachment, UploadError> {
        use futures_util::StreamExt;
        use sha2::Digest;
        use tokio::io::AsyncWriteExt;
        let this = self.clone();
        let (thread_id, attachment_id, upload) =
            tokio::task::spawn_blocking(move || this.claim(&token))
                .await
                .map_err(|_| UploadError::Storage)??;
        let size = upload.size_bytes;
        // v1 http.ts:671-680 checks a declared length first (v1 answers 400 for both sides).
        match content_length {
            Some(n) if n > size => return Err(UploadError::TooLarge),
            Some(n) if n < size => return Err(UploadError::WrongSize),
            _ => {}
        }
        let _slot = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| UploadError::Busy)?;
        if self.thread_dir(&thread_id).is_none() {
            return Err(UploadError::NotFound);
        }
        // Nothing is staged unless the write it is for would be accepted now (review R2 P1-2):
        // a thread upload passes that thread's own write gate (volume and hot-log identity, the
        // check publishing repeats under the gate); a draft, the data folder's refusal.
        {
            let this = self.clone();
            let thread_id = thread_id.clone();
            tokio::task::spawn_blocking(move || -> Result<(), UploadError> {
                if is_draft(&thread_id) {
                    return match this.assets.write_refusal() {
                        Some(_) => Err(UploadError::Storage),
                        None => Ok(()),
                    };
                }
                this.assets
                    .gated(&thread_id, || ())
                    .map_err(|refusal| match refusal {
                        GateRefusal::Missing => UploadError::NotFound,
                        GateRefusal::Refused => UploadError::Storage,
                    })
            })
            .await
            .map_err(|_| UploadError::Storage)??;
        }
        // The body streams into a part file outside every thread folder, with no lock held;
        // publishing moves it into the thread under the thread store's write gate.
        let (path, file) = {
            let parts_dir = self.parts_dir.clone();
            let attachment_id = attachment_id.clone();
            tokio::task::spawn_blocking(move || -> std::io::Result<(PathBuf, std::fs::File)> {
                crate::assets::create_owner_only_dir(&parts_dir)?;
                let path = parts_dir.join(format!(
                    "{attachment_id}.{:016x}{PART_SUFFIX}",
                    rand::random::<u64>()
                ));
                let file = crate::assets::create_owner_only_file(&path)?;
                Ok((path, file))
            })
            .await
            .map_err(|_| UploadError::Storage)?
            .map_err(|_| UploadError::Storage)?
        };
        self.active_parts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(path.clone());
        let part = PartFile(path, self.active_parts.clone());
        let mut file = tokio::fs::File::from_std(file);
        let mut hasher = sha2::Sha256::new();
        // A person may send what they like.
        let mut turn_ids = upload.made_by.is_some().then(GoatTurnScan::default);
        let mut received = 0u64;
        let mut stream = body.into_data_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| UploadError::WrongSize)?;
            received += chunk.len() as u64;
            if received > size {
                return Err(UploadError::TooLarge);
            }
            hasher.update(&chunk);
            if let Some(scan) = &mut turn_ids {
                scan.read(&chunk);
            }
            file.write_all(&chunk)
                .await
                .map_err(|_| UploadError::Storage)?;
        }
        if received != size {
            return Err(UploadError::WrongSize);
        }
        if turn_ids.is_some_and(|scan| scan.found()) {
            return Err(UploadError::TurnId);
        }
        file.sync_all().await.map_err(|_| UploadError::Storage)?;
        drop(file);
        let digest = hex(&hasher.finalize());
        tokio::task::spawn_blocking(move || {
            self.publish(&thread_id, &attachment_id, &upload, &part, &digest)
        })
        .await
        .map_err(|_| UploadError::Storage)?
    }

    /// The blob file an upload is published as: `<attachmentId><ext>` (v1's extension rules), the
    /// same name every time, so the sweep finds it even when a crash kept the record from naming it.
    pub(super) fn blob_name(attachment_id: &str, upload: &Upload) -> String {
        let ext = if upload.kind == "image" {
            image_extension(&upload.mime_type).to_string()
        } else {
            file_extension(&upload.name)
        };
        format!("{attachment_id}{ext}")
    }

    /// The asset index type: safe media types (raster images, video, audio) are preserved for
    /// inline preview and playback (falling back to filename extension and magic-byte sniffing
    /// when the declared type is empty or generic `application/octet-stream`). Active documents
    /// (`text/html`, `image/svg+xml`) and other non-media uploads stay `application/octet-stream`
    /// so they download instead of opening as pages (P3-R review on a452dc8c367).
    pub(super) fn index_mime(mime: &str, name: &str, path: &Path) -> &'static str {
        let detected = crate::assets::detect_safe_media_mime(mime, Some(name), None);
        if detected != "application/octet-stream" {
            return detected;
        }
        let base = mime
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if !matches!(
            base.as_str(),
            "" | "application/octet-stream" | "binary/octet-stream" | "application/unknown"
        ) {
            return "application/octet-stream";
        }
        let mut header = [0u8; 64];
        let read = std::fs::File::open(path)
            .and_then(|mut f| f.read(&mut header))
            .unwrap_or(0);
        crate::assets::detect_safe_media_mime(mime, Some(name), Some(&header[..read]))
    }

    /// Publish the part file into the thread's blobs, then the asset index, then the record, so a
    /// record that names a blob always has its bytes and its index entry (a crash between steps
    /// leaves a blob the 24 h sweep finds by name, [Self::blob_name]).
    fn publish(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        upload: &Upload,
        part: &PartFile,
        digest: &str,
    ) -> Result<ChatAttachment, UploadError> {
        let key = thread_id.as_str().to_string();
        let publishing = self
            .publish_locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(key.clone())
            .or_default()
            .clone();
        let published = {
            let _publishing = publishing.lock().map_err(|_| UploadError::Storage)?;
            if is_draft(thread_id) {
                // Rechecked at publication: the draft area takes no write when the store refuses.
                if self.assets.write_refusal().is_some() {
                    Err(UploadError::Storage)
                } else {
                    self.publish_one(thread_id, attachment_id, upload, part, digest)
                }
            } else {
                self.assets
                    .gated(thread_id, || {
                        self.publish_one(thread_id, attachment_id, upload, part, digest)
                    })
                    .map_err(|refusal| match refusal {
                        GateRefusal::Missing => UploadError::NotFound,
                        GateRefusal::Refused => UploadError::Storage,
                    })
                    .and_then(|published| published)
            }
        };
        // The map keeps no entry for a thread nothing publishes to (review r2 check P3).
        let mut locks = self
            .publish_locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if Arc::strong_count(&publishing) == 2 {
            locks.remove(&key);
        }
        published
    }

    fn publish_one(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        upload: &Upload,
        part: &PartFile,
        digest: &str,
    ) -> Result<ChatAttachment, UploadError> {
        let thread_dir = self.thread_dir(thread_id).ok_or(UploadError::NotFound)?;
        let name = Self::blob_name(attachment_id, upload);
        let blobs = thread_dir.join(BLOB_DIR);
        if crate::assets::create_owner_only_dir(&blobs).map_err(|_| UploadError::Storage)? {
            sync_dir(&thread_dir).map_err(|_| UploadError::Storage)?;
        }
        let final_path = blobs.join(&name);
        // Publishing without replacement keeps an upload immutable (v1 :196-233): a hard link,
        // else an exclusive copy; a file already there must hold these very bytes.
        let linked = if self.force_copy.load(std::sync::atomic::Ordering::SeqCst) {
            Err(std::io::Error::other("publishing by copy"))
        } else {
            std::fs::hard_link(&part.0, &final_path)
        };
        let created = match linked {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
            Err(_) => copy_exclusive(&part.0, &blobs, &final_path, &|| self.copy_rendezvous())?,
        };
        if !created {
            let same = std::fs::symlink_metadata(&final_path).is_ok_and(|m| m.is_file())
                && file_sha256(&final_path)
                    .is_ok_and(|(n, d)| n == upload.size_bytes && d == digest);
            if !same {
                return Err(UploadError::Conflict);
            }
            crate::assets::tighten_existing_file(&final_path);
        }
        sync_dir(&blobs).map_err(|_| UploadError::Storage)?;
        let blob = BlobRef {
            path: format!("{BLOB_DIR}/{name}"),
            size_bytes: upload.size_bytes,
        };
        let undo = |e: UploadError| {
            if created {
                let _ = std::fs::remove_file(&final_path);
            }
            e
        };
        // A draft has no asset index until a thread binds it.
        let indexed = !is_draft(thread_id);
        if indexed {
            let index_mime = Self::index_mime(&upload.mime_type, &upload.name, &final_path);
            self.assets
                .adopt_thread_blob(thread_id, attachment_id, index_mime, &blob, digest)
                .map_err(|e| {
                    undo(match e {
                        crate::assets::AssetError::Conflict => UploadError::Conflict,
                        crate::assets::AssetError::NotFound => UploadError::NotFound,
                        _ => UploadError::Storage,
                    })
                })?;
        }
        // Sniff bounded video header metadata (MP4/MOV/WebM/MKV) outside the record lock using
        // symlink-safe open_blob_no_follow (seeks past media payloads, never fails the upload).
        let sniffed_video = if upload.kind != "image"
            && (crate::assets::video_metadata::is_video_attachment_candidate(
                &upload.mime_type,
                &upload.name,
            ) || crate::assets::video_metadata::is_generic_mime(&upload.mime_type))
        {
            crate::assets::storage::open_blob_no_follow(&blobs, &name)
                .ok()
                .and_then(|mut f| {
                    crate::assets::video_metadata::sniff_video_metadata_from_file(&mut f)
                })
        } else {
            None
        };
        #[cfg(test)]
        if let Some(hold) = self
            .publish_hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
        {
            hold.wait();
        }
        let lock = self.thread_lock(thread_id);
        let _guard = lock.lock().map_err(|_| UploadError::Storage)?;
        let forget = |e: UploadError| {
            if created && indexed {
                self.assets
                    .forget_thread_blob(thread_id, attachment_id, &blob);
            }
            undo(e)
        };
        let mut record =
            Self::read_record(&thread_dir).map_err(|_| forget(UploadError::Storage))?;
        // Swept, discarded, bound or binding while the bytes streamed: nothing to publish into.
        // Remove only what this PUT itself created (`created`): a file an earlier PUT of this
        // claim published belongs to that claim, which may be binding right now and whose only
        // copy it can be (lane E P1 on 29494311995). A tombstone needs nothing more: discard
        // already removed the earlier file and entry under the thread lock. The index entry goes
        // first (a file with no entry is never served), then the file. Both are best effort; a
        // failure is logged (attachment id and error kind only) and the sweep's tombstone repair
        // (its `swept_at || discarded_at` branch) retries both within one sweep interval.
        let Some(kept) = record.uploads.get_mut(attachment_id).filter(|u| {
            u.token == upload.token
                && u.swept_at.is_none()
                && u.discarded_at.is_none()
                && u.bound_to.is_none()
                && u.binding.is_none()
        }) else {
            if created {
                if indexed
                    && let Err(kind) =
                        self.assets
                            .try_forget_thread_blob(thread_id, attachment_id, &blob)
                {
                    tracing::warn!(
                        target: "goat2_host_assets::assets::uploads",
                        attachment_id,
                        error = kind,
                        "late upload cleanup could not drop the index entry; the sweep retries"
                    );
                }
                match std::fs::remove_file(&final_path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => tracing::warn!(
                        target: "goat2_host_assets::assets::uploads",
                        attachment_id,
                        error = ?e.kind(),
                        "late upload cleanup could not remove the file; the sweep retries"
                    ),
                }
            }
            return Err(UploadError::NotFound);
        };
        match &kept.sha256 {
            Some(kept_digest) if kept_digest != digest => Err(UploadError::Conflict),
            Some(_) => kept.attachment(attachment_id).ok_or(UploadError::Storage),
            None => {
                kept.blob = Some(blob.clone());
                kept.sha256 = Some(digest.to_string());
                kept.uploaded_at = Some(self.now());
                if let Some(meta) = sniffed_video {
                    kept.duration_ms = meta.duration_ms;
                    kept.width = meta.width;
                    kept.height = meta.height;
                }
                let attachment = kept.attachment(attachment_id);
                Self::write_record(&thread_dir, &record)
                    .map_err(|_| forget(UploadError::Storage))?;
                attachment.ok_or(UploadError::Storage)
            }
        }
    }
}
