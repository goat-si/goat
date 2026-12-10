//! Resolving uploads for a send and binding drafts to a thread until the input settles.

use super::*;

impl AttachmentUploads {
    /// `send_input`'s and `start_thread`'s attachments as the host recorded them. Each must be a
    /// finished upload of this thread, or a draft upload no other thread holds (finally or
    /// tentatively), named as its PUT answered it (the `blob` may be left out), with its bytes
    /// still there. Without a thread (a `start_thread` checked before its thread exists) only free
    /// drafts qualify, and nothing is marked. With `mark` (and the input's `key`, its
    /// clientRequestId), own uploads are recorded as sent and each draft is bound to this thread
    /// tentatively, for this input: the draft record first, then the bytes into the thread's
    /// blobs, its asset index and its record. The binding is final only once that input's line is
    /// in the thread's log ([Self::settle_binding]); a draft tentatively bound to this thread by
    /// an earlier input (a retry, or a resend after a refusal or a crash) is taken over by this
    /// one. Never reads the log, so it can run under the host's command lock.
    pub fn resolve_for_send(
        &self,
        thread_id: Option<&ThreadId>,
        sent: &[ChatAttachment],
        mark: bool,
        key: Option<&str>,
    ) -> Result<Resolved, ResolveError> {
        // Only a marking resolve writes (the thread's record, blobs and index).
        if let (true, Some(id)) = (
            mark && !sent.is_empty(),
            thread_id.filter(|id| !is_draft(id)),
        ) {
            return self
                .assets
                .gated(id, || self.resolve_unlocked(thread_id, sent, mark, key))
                .map_err(|refusal| match refusal {
                    GateRefusal::Missing => ResolveError::NotUploaded,
                    GateRefusal::Refused => ResolveError::Storage,
                })?;
        }
        self.resolve_unlocked(thread_id, sent, mark, key)
    }

    fn resolve_unlocked(
        &self,
        thread_id: Option<&ThreadId>,
        sent: &[ChatAttachment],
        mark: bool,
        key: Option<&str>,
    ) -> Result<Resolved, ResolveError> {
        if sent.is_empty() {
            return Ok(Resolved::default());
        }
        if sent.len() > ATTACHMENTS_PER_INPUT_MAX {
            return Err(ResolveError::TooMany);
        }
        let mut ids = std::collections::HashSet::new();
        if !sent.iter().all(|a| ids.insert(a.id.as_str())) {
            return Err(ResolveError::Duplicate);
        }
        // v1 counts an attachment of type image or of a supported image type.
        let image_bytes: u64 = sent
            .iter()
            .filter(|a| {
                a.kind == ChatAttachmentType::Image
                    || matches!(
                        a.mime_type.to_ascii_lowercase().as_str(),
                        "image/gif" | "image/jpeg" | "image/png" | "image/webp"
                    )
            })
            .map(|a| a.size_bytes)
            .fold(0u64, u64::saturating_add);
        if image_bytes > ATTACHMENT_IMAGE_BYTES_PER_INPUT_MAX {
            return Err(ResolveError::ImagesTooLarge);
        }
        let draft = draft_id();
        // Lock order: the draft area, then the thread (nothing takes two threads' locks).
        let draft_lock = self.thread_lock(&draft);
        let _draft_guard = draft_lock.lock().map_err(|_| ResolveError::Storage)?;
        let thread_lock = thread_id.map(|t| self.thread_lock(t));
        let _thread_guard = thread_lock
            .as_ref()
            .map(|l| l.lock().map_err(|_| ResolveError::Storage))
            .transpose()?;
        let thread_dir = match thread_id {
            Some(t) => Some(self.thread_dir(t).ok_or(ResolveError::NotUploaded)?),
            None => None,
        };
        let mut record = match &thread_dir {
            Some(dir) => Self::read_record(dir).map_err(|_| ResolveError::Storage)?,
            None => Record::default(),
        };
        let drafts_dir = self.thread_dir(&draft);
        let mut drafts: Option<Record> = None;
        let mine = |t: &ThreadId| Some(t) == thread_id;
        let mut out = Vec::with_capacity(sent.len());
        let mut to_bind: Vec<String> = Vec::new();
        for given in sent {
            let own = record.uploads.get(&given.id);
            // A thread's own upload, minted for it (a draft's entry carries no key or token).
            let minted_here =
                own.is_some_and(|u| !u.client_request_id.is_empty() || !u.token.is_empty());
            let (host, dir) = if let (true, Some(dir)) = (minted_here, &thread_dir) {
                let host = own
                    .and_then(|u| u.attachment(&given.id))
                    .ok_or(ResolveError::NotUploaded)?;
                (host, dir.clone())
            } else {
                let Some(drafts_dir) = &drafts_dir else {
                    return Err(ResolveError::NotUploaded);
                };
                if drafts.is_none() {
                    drafts =
                        Some(Self::read_record(drafts_dir).map_err(|_| ResolveError::Storage)?);
                }
                let upload = drafts
                    .as_ref()
                    .and_then(|r| r.uploads.get(&given.id))
                    .ok_or(ResolveError::NotUploaded)?;
                match (&upload.bound_to, &upload.binding) {
                    // Finally bound to another thread, or tentatively to another input's thread
                    // (refused until that binding is settled and frees it).
                    (Some(bound), _) if !mine(bound) => return Err(ResolveError::OtherThread),
                    (_, Some(binding)) if !mine(&binding.thread) => {
                        return Err(ResolveError::OtherThread);
                    }
                    // This thread's for good: its own entry.
                    (Some(_), None) => {
                        let (Some(host), Some(dir)) =
                            (own.and_then(|u| u.attachment(&given.id)), &thread_dir)
                        else {
                            return Err(ResolveError::NotUploaded);
                        };
                        (host, dir.clone())
                    }
                    // Free, or tentatively this thread's: bound (again) by this input.
                    _ => {
                        let host = upload
                            .attachment(&given.id)
                            .ok_or(ResolveError::NotUploaded)?;
                        to_bind.push(given.id.clone());
                        (host, drafts_dir.clone())
                    }
                }
            };
            // The bytes must still be there, a plain file of the recorded size (v1
            // AttachmentClaims.ts:141-157), or the input would name bytes no engine can read.
            let present = host.blob.as_ref().is_some_and(|b| {
                b.path
                    .strip_prefix("blobs/")
                    .filter(|n| valid_blob_file(n))
                    .and_then(|n| std::fs::symlink_metadata(dir.join(BLOB_DIR).join(n)).ok())
                    .is_some_and(|m| m.is_file() && m.len() == b.size_bytes)
            });
            if !present {
                return Err(ResolveError::NotUploaded);
            }
            let same = given.kind == host.kind
                && given.name == host.name
                && given.mime_type == host.mime_type
                && given.size_bytes == host.size_bytes
                && given
                    .blob
                    .as_ref()
                    .is_none_or(|b| Some(b) == host.blob.as_ref());
            if !same {
                return Err(ResolveError::Mismatch);
            }
            out.push(host);
        }
        let (true, Some(thread_id), Some(thread_dir), Some(key)) =
            (mark, thread_id, &thread_dir, key)
        else {
            return Ok(Resolved {
                attachments: out,
                ..Resolved::default()
            });
        };
        let now = self.now();
        let attempt = self
            .next_attempt
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if let (false, Some(drafts_dir), Some(drafts)) =
            (to_bind.is_empty(), &drafts_dir, drafts.as_mut())
        {
            {
                let mut in_flight = self.in_flight.lock().map_err(|_| ResolveError::Storage)?;
                for id in &to_bind {
                    in_flight.insert(id.clone(), attempt);
                }
            }
            match self.bind(
                thread_id,
                thread_dir,
                drafts_dir,
                drafts,
                &mut record,
                &to_bind,
                key,
                attempt,
                now,
            ) {
                Ok(()) => {}
                Err(BindFailed::Crashed) => return Err(ResolveError::Storage),
                Err(BindFailed::Undo) => {
                    // A storage error before the input: undone at once (the draft is free again).
                    self.undo_binding(thread_id, thread_dir, drafts_dir, &to_bind, key, attempt);
                    let mut in_flight = self.in_flight.lock().map_err(|_| ResolveError::Storage)?;
                    for id in &to_bind {
                        in_flight.remove(id);
                    }
                    return Err(ResolveError::Storage);
                }
            }
        }
        let mut changed = false;
        let mut marked = Vec::new();
        for given in sent {
            let Some(upload) = record.uploads.get_mut(&given.id) else {
                continue;
            };
            if upload.sent_at.is_none() {
                upload.sent_at = Some(now);
                upload.sent_by_request = Some(key.to_string());
                marked.push(given.id.clone());
                changed = true;
            } else if upload
                .sent_by_request
                .as_deref()
                .is_some_and(|by| by != key)
            {
                // A second input names it while the first's mark is still undoable: either may
                // be the one whose line is written, so the mark stays for good.
                upload.sent_by_request = None;
                changed = true;
            }
        }
        if changed {
            Self::write_record(thread_dir, &record).map_err(|_| ResolveError::Storage)?;
        }
        Ok(Resolved {
            attachments: out,
            bound: to_bind,
            attempt,
            marked,
            marked_at: now,
        })
    }

    /// Undo the sent marks [Self::resolve_for_send] made for the input `key` (`ids` and `at`
    /// from its [Resolved]), once that input was refused before its line was written: each upload
    /// whose mark is still exactly that input's (same time, same key, no other input named it
    /// since) is pending again, so it is listed, discardable and swept as before. Any other mark
    /// stays. The thread's upload lock only (lock order unchanged).
    pub fn undo_sent(&self, thread_id: &ThreadId, ids: &[String], key: &str, at: u64) {
        if ids.is_empty() {
            return;
        }
        if self
            .assets
            .gated(thread_id, || {
                self.undo_sent_unlocked(thread_id, ids, key, at)
            })
            .is_err()
        {
            tracing::warn!(
                target: "goat2_host_assets::assets::uploads",
                thread = %thread_id,
                "refused send kept its sent marks: write refused"
            );
        }
    }

    fn undo_sent_unlocked(&self, thread_id: &ThreadId, ids: &[String], key: &str, at: u64) {
        let lock = self.thread_lock(thread_id);
        let _guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(dir) = self.thread_dir(thread_id) else {
            return;
        };
        let Ok(mut record) = Self::read_record(&dir) else {
            tracing::warn!(
                target: "goat2_host_assets::assets::uploads",
                thread = %thread_id,
                "refused send kept its sent marks: record unreadable"
            );
            return;
        };
        let mut changed = false;
        for id in ids {
            if let Some(upload) = record.uploads.get_mut(id)
                && upload.sent_at == Some(at)
                && upload.sent_by_request.as_deref() == Some(key)
            {
                upload.sent_at = None;
                upload.sent_by_request = None;
                changed = true;
            }
        }
        if changed && Self::write_record(&dir, &record).is_err() {
            tracing::warn!(
                target: "goat2_host_assets::assets::uploads",
                thread = %thread_id,
                "refused send kept its sent marks: record not written"
            );
        }
    }

    /// Steps of a binding, for [Self::fail_binding_for_tests].
    fn failpoint(&self, step: BindStep) -> Result<(), BindFailed> {
        match *self
            .bind_failpoint
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
        {
            Some((at, crash)) if at == step => Err(if crash {
                BindFailed::Crashed
            } else {
                BindFailed::Undo
            }),
            _ => Ok(()),
        }
    }

    /// The tentative binding of [Self::resolve_for_send]: the draft record (binding), then each
    /// draft's bytes into the thread's blobs under the same name (same blob ref), its asset
    /// index, and the thread record (sent; the token and key stay with the draft).
    // discipline-allow: suppression-reason moved unchanged out of assets/uploads.rs (PART_HOT W3-2); bind takes the whole binding.
    #[allow(clippy::too_many_arguments)]
    fn bind(
        &self,
        thread_id: &ThreadId,
        thread_dir: &Path,
        drafts_dir: &Path,
        drafts: &mut Record,
        record: &mut Record,
        to_bind: &[String],
        key: &str,
        attempt: u64,
        now: u64,
    ) -> Result<(), BindFailed> {
        for id in to_bind {
            if let Some(upload) = drafts.uploads.get_mut(id) {
                upload.binding = Some(Binding {
                    thread: thread_id.clone(),
                    key: key.to_string(),
                    at: now,
                    attempt,
                });
            }
        }
        Self::write_record(drafts_dir, drafts).map_err(|_| BindFailed::Undo)?;
        self.failpoint(BindStep::AfterMark)?;
        for id in to_bind {
            let Some(upload) = drafts.uploads.get(id).cloned() else {
                return Err(BindFailed::Undo);
            };
            let (Some(blob), Some(digest)) = (upload.blob.clone(), upload.sha256.clone()) else {
                return Err(BindFailed::Undo);
            };
            let name = Self::blob_name(id, &upload);
            Self::link_blob(
                &drafts_dir.join(BLOB_DIR).join(&name),
                thread_dir,
                &name,
                &digest,
            )
            .map_err(|_| BindFailed::Undo)?;
            self.failpoint(BindStep::AfterLink)?;
            let index_mime = Self::index_mime(
                &upload.mime_type,
                &upload.name,
                &thread_dir.join(BLOB_DIR).join(&name),
            );
            self.assets
                .adopt_thread_blob(thread_id, id, index_mime, &blob, &digest)
                .map_err(|_| BindFailed::Undo)?;
            self.failpoint(BindStep::AfterIndex)?;
            let mut entry = upload;
            entry.client_request_id.clear();
            entry.token.clear();
            entry.bound_to = None;
            entry.bound_at = None;
            entry.binding = None;
            entry.sent_at = Some(now);
            record.uploads.insert(id.clone(), entry);
        }
        Self::write_record(thread_dir, record).map_err(|_| BindFailed::Undo)?;
        self.failpoint(BindStep::AfterRecord)
    }

    /// Undo a tentative binding of these drafts to this thread for this input: the thread's
    /// entries (only those a binding made), their asset index entries and linked blobs, then the
    /// drafts' binding (only while it is still this input's). Each step is a no-op once done, so a
    /// crash part way is finished by the next settle.
    fn undo_binding(
        &self,
        thread_id: &ThreadId,
        thread_dir: &Path,
        drafts_dir: &Path,
        ids: &[String],
        key: &str,
        attempt: u64,
    ) {
        let Ok(mut drafts) = Self::read_record(drafts_dir) else {
            return;
        };
        let ours: Vec<&String> = ids
            .iter()
            .filter(|id| {
                drafts.uploads.get(*id).is_some_and(|u| {
                    u.bound_to.is_none()
                        && u.binding.as_ref().is_some_and(|b| {
                            &b.thread == thread_id && b.key == key && b.attempt == attempt
                        })
                })
            })
            .collect();
        if ours.is_empty() {
            return;
        }
        let Ok(mut record) = Self::read_record(thread_dir) else {
            return;
        };
        let mut undone = Vec::new();
        for id in &ours {
            if let Some(entry) = record.uploads.get(*id)
                && entry.client_request_id.is_empty()
                && entry.token.is_empty()
                && let Some(entry) = record.uploads.remove(*id)
            {
                undone.push(((*id).clone(), entry));
            }
        }
        if !undone.is_empty() && Self::write_record(thread_dir, &record).is_err() {
            return;
        }
        for id in &ours {
            let Some(upload) = drafts.uploads.get(*id) else {
                continue;
            };
            let name = Self::blob_name(id, upload);
            if let Some(blob) = &upload.blob {
                self.assets.forget_thread_blob(thread_id, id, blob);
            }
            if valid_blob_file(&name) {
                let _ = std::fs::remove_file(thread_dir.join(BLOB_DIR).join(name));
            }
        }
        for id in ours {
            if let Some(upload) = drafts.uploads.get_mut(id) {
                upload.binding = None;
            }
        }
        let _ = Self::write_record(drafts_dir, &drafts);
    }

    /// Settle the drafts the input `key` bound to this thread (`bound` from
    /// [Self::resolve_for_send]), given whether that input's line is in the thread's log (the
    /// caller reads it, never under the host's command lock): written, the binding is final and
    /// the draft area's copy goes; not written, the binding is undone, so the draft is free (v1
    /// releaseClaimedAttachments, AttachmentClaims.ts:52-75). A draft another input has taken
    /// over since is left alone.
    pub fn settle_binding(
        &self,
        thread_id: &ThreadId,
        bound: &[String],
        key: &str,
        attempt: u64,
        written: bool,
    ) {
        if bound.is_empty() {
            return;
        }
        let draft = draft_id();
        let hold = self
            .settle_hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)[usize::from(written)]
        .clone();
        if let Some(hold) = &hold {
            hold.wait();
        }
        let settle = || {
            let draft_lock = self.thread_lock(&draft);
            let _draft_guard = draft_lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(drafts_dir) = self.thread_dir(&draft) else {
                return;
            };
            if written {
                if self.failpoint(BindStep::BeforeFinalize).is_err() {
                    return;
                }
                let Ok(mut drafts) = Self::read_record(&drafts_dir) else {
                    return;
                };
                let now = self.now();
                let mut finished = Vec::new();
                for id in bound {
                    if let Some(upload) = drafts.uploads.get_mut(id)
                        && upload.binding.as_ref().is_some_and(|b| {
                            &b.thread == thread_id && b.key == key && b.attempt == attempt
                        })
                    {
                        upload.binding = None;
                        upload.bound_to = Some(thread_id.clone());
                        upload.bound_at = Some(now);
                        finished.push((id.clone(), Self::blob_name(id, upload)));
                    }
                }
                if finished.is_empty() || Self::write_record(&drafts_dir, &drafts).is_err() {
                    return;
                }
                for (_, name) in finished {
                    if valid_blob_file(&name) {
                        let _ = std::fs::remove_file(drafts_dir.join(BLOB_DIR).join(name));
                    }
                }
                return;
            }
            let thread_lock = self.thread_lock(thread_id);
            let _thread_guard = thread_lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(thread_dir) = self.thread_dir(thread_id) {
                self.undo_binding(thread_id, &thread_dir, &drafts_dir, bound, key, attempt);
            }
        };
        if self.assets.write_refusal().is_some() {
            // The data folder takes no write (the draft area included); a later settle retries.
            tracing::warn!(
                target: "goat2_host_assets::assets::uploads",
                thread = %thread_id,
                "binding not settled: the thread store refuses writes"
            );
        } else if written {
            // Only the draft area is written.
            settle();
        } else {
            // Undoing writes the thread's record, blobs and index: under its write gate. A thread
            // that is gone has nothing to undo there (the draft area is still freed).
            match self.assets.gated(thread_id, settle) {
                Ok(()) => {}
                Err(GateRefusal::Missing) => settle(),
                Err(GateRefusal::Refused) => {
                    tracing::warn!(
                        target: "goat2_host_assets::assets::uploads",
                        thread = %thread_id,
                        "binding not undone: write refused; a later settle retries"
                    );
                }
            }
        }
        {
            let mut in_flight = self
                .in_flight
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for id in bound {
                if in_flight.get(id).is_some_and(|a| *a == attempt) {
                    in_flight.remove(id);
                }
            }
        }
        if let Some(hold) = hold {
            hold.finished();
        }
    }

    /// Tentative bindings no input in this process is binding now (left by a crash, or by a
    /// refused input whose settle has not run), at least `older_than_ms` old: (thread, input key,
    /// draft ids), for the caller to settle from the thread's log.
    pub fn tentative_bindings(
        &self,
        older_than_ms: Option<u64>,
    ) -> Vec<(ThreadId, String, u64, Vec<String>)> {
        let draft = draft_id();
        let draft_lock = self.thread_lock(&draft);
        let _draft_guard = draft_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(record) = self
            .thread_dir(&draft)
            .and_then(|d| Self::read_record(&d).ok())
        else {
            return Vec::new();
        };
        let now = self.now();
        let in_flight = self
            .in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let mut out: Vec<(ThreadId, String, u64, Vec<String>)> = Vec::new();
        for (id, upload) in &record.uploads {
            let Some(binding) = &upload.binding else {
                continue;
            };
            if in_flight.contains_key(id)
                || older_than_ms.is_some_and(|age| now.saturating_sub(binding.at) < age)
            {
                continue;
            }
            match out.iter_mut().find(|(t, k, a, _)| {
                t == &binding.thread && k == &binding.key && *a == binding.attempt
            }) {
                Some((_, _, _, ids)) => ids.push(id.clone()),
                None => out.push((
                    binding.thread.clone(),
                    binding.key.clone(),
                    binding.attempt,
                    vec![id.clone()],
                )),
            }
        }
        out
    }

    // The test hooks below (failpoints, settle holds, a forced refusal) are compiled into the host
    // as doc(hidden) methods; each costs one uncontended check when unset. A test-hooks feature can
    // take them out of release builds later (lane E check P3).

    /// Tests only: settles of refused (`written` false) or accepted (true) inputs wait until the
    /// returned hold is released.
    #[doc(hidden)]
    pub fn hold_settles_for_tests(&self, written: bool) -> SettleHold {
        let hold = SettleHold::default();
        self.settle_hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)[usize::from(written)] =
            Some(hold.clone());
        hold
    }

    /// Tests only: the next input that binds drafts is refused (passing, so the same key runs
    /// again) right after the binding, as an engine or actor refusal would.
    #[doc(hidden)]
    pub fn refuse_next_bound_input_for_tests(&self) {
        self.refuse_next
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn take_refusal_for_tests(&self) -> bool {
        self.refuse_next
            .swap(false, std::sync::atomic::Ordering::SeqCst)
    }

    /// Tests only: run `f` once, after the next send marked this thread's uploads sent and
    /// before its input reaches the thread's actor (to end the calling run in between, or to make
    /// the input's write fail).
    #[doc(hidden)]
    pub fn after_next_mark_for_tests(&self, f: impl FnOnce() + Send + 'static) {
        *self
            .after_mark
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(f));
    }

    pub fn run_after_mark_for_tests(&self) {
        let f = self
            .after_mark
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(f) = f {
            f();
        }
    }

    /// Tests only: make the next bindings stop at `step`, as a crash would there (`crash`: nothing
    /// undone, as if the process died) or as a storage error would (undone at once).
    #[doc(hidden)]
    pub fn fail_binding_for_tests(&self, step: Option<(BindStep, bool)>) {
        *self
            .bind_failpoint
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = step;
    }

    /// A draft's bytes into a thread's blobs under the same name, without replacing anything: a
    /// hard link, else an exclusive copy; a file already there (a binding a crash cut short) must
    /// hold these very bytes.
    fn link_blob(
        from: &Path,
        thread_dir: &Path,
        name: &str,
        digest: &str,
    ) -> Result<(), ResolveError> {
        let blobs = thread_dir.join(BLOB_DIR);
        if crate::assets::create_owner_only_dir(&blobs).map_err(|_| ResolveError::Storage)? {
            sync_dir(thread_dir).map_err(|_| ResolveError::Storage)?;
        }
        if !valid_blob_file(name) {
            return Err(ResolveError::Storage);
        }
        let to = blobs.join(name);
        let created = match std::fs::hard_link(from, &to) {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
            Err(_) => {
                copy_exclusive(from, &blobs, &to, &|| {}).map_err(|_| ResolveError::Storage)?
            }
        };
        if !created {
            let same = std::fs::symlink_metadata(&to).is_ok_and(|m| m.is_file())
                && file_sha256(&to).is_ok_and(|(_, d)| d == digest);
            if !same {
                return Err(ResolveError::Storage);
            }
        }
        crate::assets::tighten_existing_file(&to);
        sync_dir(&blobs).map_err(|_| ResolveError::Storage)
    }
}
