//! Recovery appends: the recovery scan and boundary, and the checked recovery range and history.

use super::*;

impl Store {
    /// Append events to a thread. Assigns seq and time, validates, moves large item fields to
    /// blobs, folds, writes all lines with one write, adds a checkpoint after `run.finished`, and
    /// syncs every batch before anything is published or the call returns. `item.completed` must
    /// carry a finished item (terminal status, not streaming).
    pub fn append(&self, id: &ThreadId, mut events: Vec<LogEvent>) -> Result<Appended> {
        crate::off_async_workers(|| {
            let entry = self
                .slot(id)
                .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
            // Tool output is read through the redaction rules before the thread's lock is taken.
            blob::seal_tool_outputs(&mut events);
            let mut slot = lock(&entry);
            if let Err(e) = self.ensure_ready(&mut slot) {
                self.keep_cancels(&mut slot, write::only_cancels(&events), &e);
                return Err(e);
            }
            for event in &events {
                if matches!(event, LogEvent::ThreadCreated(_) | LogEvent::Checkpoint(_)) {
                    return Err(StoreError::InvalidEvent(format!(
                        "{} lines are written by the store",
                        event.type_tag()
                    )));
                }
            }
            let out = self.append_locked(&mut slot, events)?;
            let plan = self.compaction_plan(&mut slot);
            drop(slot);
            if let Some(plan) = plan {
                self.schedule_compaction(id, &entry, plan);
            }
            Ok(out)
        })
    }

    /// Async counterpart to [Self::append] that runs tool-output sealing, slot locking, disk/SQLite
    /// writes, and `fsync` on `tokio::task::spawn_blocking` so Tokio async workers are never
    /// blocked (including on `current_thread` runtimes).
    ///
    /// Concurrency contract: concurrent calls serialize per thread on the store's slot mutex
    /// (preserving seq monotonicity and atomicity), without an async FIFO queue ahead of
    /// `spawn_blocking`. Callers that require strict async FIFO publication ordering across
    /// concurrent tasks should use `Host::append_async`.
    pub async fn append_async(
        self: &Arc<Self>,
        id: ThreadId,
        events: Vec<LogEvent>,
    ) -> Result<Appended> {
        let store = Arc::clone(self);
        tokio::task::spawn_blocking(move || store.append(&id, events))
            .await
            .map_err(|err| {
                StoreError::Io(std::io::Error::other(format!(
                    "store append blocking task failed: {err}"
                )))
            })?
    }

    /// [Store::append] for history recorded elsewhere (the GOAT 1 importer, #5518): every line of
    /// the batch carries `at` (RFC 3339, written in UTC) instead of the current time, so the card
    /// keeps when the work happened there. `at` may not be before the thread's last line; the
    /// events are validated and folded exactly as [Store::append] does.
    pub fn append_at(
        &self,
        id: &ThreadId,
        mut events: Vec<LogEvent>,
        at: &str,
    ) -> Result<Appended> {
        crate::off_async_workers(|| {
            let (at, instant) = line_time(at)?;
            let entry = self
                .slot(id)
                .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
            blob::seal_tool_outputs(&mut events);
            let mut slot = lock(&entry);
            self.ensure_ready(&mut slot)?;
            for event in &events {
                if matches!(event, LogEvent::ThreadCreated(_) | LogEvent::Checkpoint(_)) {
                    return Err(StoreError::InvalidEvent(format!(
                        "{} lines are written by the store",
                        event.type_tag()
                    )));
                }
            }
            if let Ok((_, last)) = line_time(&slot.card.updated_at)
                && instant < last
            {
                return Err(StoreError::InvalidEvent(format!(
                    "line time {at} is before the thread's last line ({})",
                    slot.card.updated_at
                )));
            }
            let out = self.append_locked_at(&mut slot, events, Some(at))?;
            let plan = self.compaction_plan(&mut slot);
            drop(slot);
            if let Some(plan) = plan {
                self.schedule_compaction(id, &entry, plan);
            }
            Ok(out)
        })
    }

    /// Verify a bounded `(lower, upper]` history window as a single snapshot, spanning sealed
    /// `.jsonl.zst` segments and the active `goat.jsonl` up to the verification bounds. Refuses
    /// windows exceeding the bounds or logs currently compacting: callers must treat an error as
    /// an unknown outcome. It does not establish that a previous owner's tasks have stopped.
    pub fn recovery_scan(
        &self,
        id: &ThreadId,
        lower: &ThreadCursor,
    ) -> Result<(ThreadCursor, Vec<Vec<u8>>)> {
        let entry = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let mut slot = lock(&entry);
        self.ensure_ready(&mut slot)?;
        self.take_back_queued_compaction(&mut slot);
        self.writer(&mut slot)?;
        let upper = ThreadCursor {
            epoch: slot.card.epoch.clone(),
            seq: slot.card.applied_seq,
        };
        if lower.epoch != upper.epoch || lower.seq == 0 || lower.seq > upper.seq {
            return Err(StoreError::InvalidCursor(
                "unverified recovery boundary".into(),
            ));
        }
        let lines = self.recovery_range(&slot, lower.seq)?;
        Ok((upper, lines))
    }

    /// Capture a checked epoch/head. A successful check does not fence prior owners.
    pub fn recovery_boundary(&self, id: &ThreadId) -> Result<ThreadCursor> {
        let entry = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let mut slot = lock(&entry);
        self.ensure_ready(&mut slot)?;
        self.take_back_queued_compaction(&mut slot);
        self.writer(&mut slot)?;
        self.check_fresh_boundary(&slot)?;
        Ok(ThreadCursor {
            epoch: slot.card.epoch.clone(),
            seq: slot.card.applied_seq,
        })
    }

    /// Append on the same checked incarnation, permitting intervening appends after the boundary.
    /// An error from the write itself may mean the commit status is unknown.
    pub fn append_recovery_checked(
        &self,
        id: &ThreadId,
        boundary: &ThreadCursor,
        mut events: Vec<LogEvent>,
    ) -> Result<Appended> {
        crate::off_async_workers(|| {
            blob::seal_tool_outputs(&mut events);
            self.append_recovery_decided(id, boundary, |_| events)?
                .ok_or_else(|| StoreError::InvalidEvent("invalid checked append batch".into()))
        })
    }

    /// Decide from the current card and append under the same checked slot lock.
    /// Intervening appends are allowed; an empty decision writes nothing.
    /// Errors from the write itself may leave the commit status unknown.
    pub fn append_recovery_decided(
        &self,
        id: &ThreadId,
        boundary: &ThreadCursor,
        build: impl FnOnce(&ThreadCard) -> Vec<LogEvent>,
    ) -> Result<Option<Appended>> {
        crate::off_async_workers(|| {
            let entry = self
                .slot(id)
                .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
            let mut slot = lock(&entry);
            self.ensure_ready(&mut slot)?;
            self.take_back_queued_compaction(&mut slot);
            // Compaction swaps the hot file under this lock and clears its writer.
            self.writer(&mut slot)?;
            self.check_fresh_boundary(&slot)?;
            if boundary.epoch != slot.card.epoch
                || boundary.seq == 0
                || boundary.seq > slot.card.applied_seq
            {
                return Err(StoreError::InvalidCursor(
                    "unverified recovery boundary".into(),
                ));
            }
            let events = build(&slot.card);
            if events.is_empty() {
                return Ok(None);
            }
            if events
                .iter()
                .any(|e| matches!(e, LogEvent::ThreadCreated(_) | LogEvent::Checkpoint(_)))
            {
                return Err(StoreError::InvalidEvent(
                    "invalid checked append batch".into(),
                ));
            }
            let out = self.append_locked(&mut slot, events)?;
            let plan = self.compaction_plan(&mut slot);
            drop(slot);
            if let Some(plan) = plan {
                self.schedule_compaction(id, &entry, plan);
            }
            Ok(Some(out))
        })
    }

    // Preserve the stronger validation previously provided for small, uncompacted logs.
    pub(super) fn check_fresh_boundary(&self, slot: &Slot) -> Result<()> {
        if !slot.compacting
            && slot.card.applied_seq <= 512
            && slot.len <= 16 * 1024 * 1024
            && segment::list(&slot.dir, false)?.is_empty()
        {
            self.recovery_history(slot)?;
        } else {
            self.check_recovery_head(slot)?;
        }
        Ok(())
    }

    // Called with the slot lock held. Verifies contiguous history and returns the `(lower_seq,
    // applied_seq]` window within the 512-record / 16 MiB retained bounds, for both uncompacted
    // logs (including `applied_seq > 512`) and compacted logs with sealed `.jsonl.zst` segments.
    pub(super) fn recovery_range(&self, slot: &Slot, lower_seq: u64) -> Result<Vec<Vec<u8>>> {
        use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};

        const MAX_RECORDS: u64 = 512;
        const MAX_BYTES: usize = MAX_RECOVERY_LINE_BYTES;
        let corrupt = |detail: &str| StoreError::CorruptLog {
            thread: slot.id.to_string(),
            detail: detail.into(),
        };
        if slot.compacting {
            return Err(corrupt("recovery scan cannot verify compacting history"));
        }
        if lower_seq == 0 || lower_seq > slot.card.applied_seq {
            return Err(corrupt("recovery boundary out of range"));
        }

        let window_records = slot.card.applied_seq - lower_seq;
        if window_records > MAX_RECORDS {
            return Err(corrupt("recovery scan exceeds verification bound"));
        }

        let segments = segment::list(&slot.dir, false)?;
        let file = self.check_recovery_head(slot)?;
        let metadata = file.metadata()?;
        let start = slot.header_end;
        let mut retained_bytes: usize = 0;

        // Stream the active hot file with a per-line read bound so we know `hot_first`, verify
        // every hot line is contiguous and valid, and retain only `(lower_seq, applied_seq]`.
        let mut hot_first: Option<u64> = None;
        let mut hot_count: u64 = 0;
        let mut hot_tail = Vec::new();
        {
            let mut handle = file.try_clone()?;
            handle.seek(SeekFrom::Start(start))?;
            let mut reader =
                BufReader::with_capacity(64 * 1024, handle.take(metadata.len() - start));
            let mut buf = Vec::new();
            let line_cap = (MAX_BYTES as u64).saturating_add(1);
            loop {
                buf.clear();
                let n = (&mut reader).take(line_cap).read_until(b'\n', &mut buf)?;
                if n == 0 {
                    break;
                }
                let raw = buf.strip_suffix(b"\n").unwrap_or(&buf);
                if raw.len() > MAX_BYTES || (buf.len() > MAX_BYTES && !buf.ends_with(b"\n")) {
                    return Err(corrupt("recovery scan exceeds verification bound"));
                }
                let parsed = line::decode(raw).map_err(|_| corrupt("malformed recovery line"))?;
                if !matches!(&parsed, Parsed::Event(event) if crate::known::event(&event.event).is_none())
                {
                    return Err(corrupt("unknown or noncontiguous recovery line"));
                }
                let seq = parsed.seq();
                let expected = match hot_first {
                    None => {
                        if seq == 0 {
                            return Err(corrupt("unknown or noncontiguous recovery line"));
                        }
                        hot_first = Some(seq);
                        seq
                    }
                    Some(first) => first
                        .checked_add(hot_count)
                        .ok_or_else(|| corrupt("unknown or noncontiguous recovery line"))?,
                };
                if seq != expected {
                    return Err(corrupt("unknown or noncontiguous recovery line"));
                }
                hot_count += 1;
                if seq > lower_seq {
                    retained_bytes = retained_bytes
                        .checked_add(raw.len() + 1)
                        .filter(|&b| b <= MAX_BYTES)
                        .ok_or_else(|| corrupt("recovery scan exceeds verification bound"))?;
                    hot_tail.push(raw.to_vec());
                }
            }
        }
        let Some(hot_first) = hot_first else {
            return Err(corrupt("recovery head mismatch"));
        };
        if hot_first.checked_add(hot_count - 1) != Some(slot.card.applied_seq) {
            return Err(corrupt("recovery head mismatch"));
        }

        // Sealed `.jsonl.zst` segments must tile `1..hot_first` cleanly in chronological order
        // (for uncompacted logs, `segments` is empty and `segment::check` verifies `hot_first == 1`).
        let tiled = match segment::check(segments, hot_first).map_err(|detail| corrupt(&detail))? {
            segment::Layout::Tiled(tiled) => tiled,
            segment::Layout::Interrupted { .. } => {
                return Err(corrupt(
                    "recovery scan cannot verify interrupted compaction layout",
                ));
            }
        };

        let mut out = Vec::with_capacity(window_records as usize);
        for seg in &tiled {
            if seg.first == 0 || seg.first > seg.last || seg.last > slot.card.applied_seq {
                return Err(corrupt("recovery segment range invalid"));
            }
            if seg.last <= lower_seq {
                continue;
            }
            let segment_corrupt = |detail: String| StoreError::CorruptLog {
                thread: slot.id.to_string(),
                detail: format!("segment {}-{}: {detail}", seg.first, seg.last),
            };
            // Segments starting after `lower_seq` retain every line in `out`, so their total
            // decompressed bytes cannot exceed the remaining retained byte budget. The single
            // boundary segment containing `lower_seq` may skip older prefix lines up to
            // `min(MAX_SEGMENT_DECOMPRESSED_BYTES, seg_declared_max)`.
            let max_total_bytes = if seg.first > lower_seq {
                MAX_BYTES.saturating_sub(retained_bytes)
            } else {
                segment_read_decompressed_cap(seg.first, seg.last)
                    .map_or(MAX_SEGMENT_DECOMPRESSED_BYTES, |cap| {
                        MAX_SEGMENT_DECOMPRESSED_BYTES.min(cap)
                    })
            };
            let mut expected = seg.first;
            segment::for_each_line_bounded(
                seg,
                Some(MAX_BYTES),
                Some(max_total_bytes),
                segment_corrupt,
                |raw| -> Result<bool> {
                    if expected > seg.last {
                        return Err(corrupt("unknown or noncontiguous recovery line"));
                    }
                    let parsed =
                        line::decode(raw).map_err(|_| corrupt("malformed recovery line"))?;
                    if !matches!(&parsed, Parsed::Event(event) if crate::known::event(&event.event).is_none())
                        || parsed.seq() != expected
                    {
                        return Err(corrupt("unknown or noncontiguous recovery line"));
                    }
                    if expected > lower_seq {
                        retained_bytes = retained_bytes
                            .checked_add(raw.len() + 1)
                            .filter(|&b| b <= MAX_BYTES)
                            .ok_or_else(|| corrupt("recovery scan exceeds verification bound"))?;
                        out.push(raw.to_vec());
                    }
                    expected += 1;
                    Ok(true)
                },
            )?;
            if expected != seg.last + 1 {
                return Err(corrupt("recovery segment length mismatch"));
            }
        }
        out.extend(hot_tail);
        if out.len() as u64 != window_records {
            return Err(corrupt("recovery head mismatch"));
        }
        Ok(out)
    }

    // Called with the slot lock held for small, uncompacted logs.
    pub(super) fn recovery_history(&self, slot: &Slot) -> Result<Vec<Vec<u8>>> {
        const MAX_RECORDS: u64 = 512;
        const MAX_BYTES: usize = 16 * 1024 * 1024;
        let corrupt = |detail: &str| StoreError::CorruptLog {
            thread: slot.id.to_string(),
            detail: detail.into(),
        };
        if slot.compacting || !segment::list(&slot.dir, false)?.is_empty() {
            return Err(corrupt(
                "recovery scan cannot verify compacted or compacting history",
            ));
        }
        if slot.card.applied_seq > MAX_RECORDS || slot.len > MAX_BYTES as u64 {
            return Err(corrupt("recovery scan exceeds verification bound"));
        }
        let file = self.check_recovery_head(slot)?;
        let metadata = file.metadata()?;
        let start = slot.header_end;
        let mut lines = Vec::new();
        log::scan_forward(&file, start, metadata.len(), |_, raw| -> Result<bool> {
            let parsed = line::decode(raw).map_err(|_| corrupt("malformed recovery line"))?;
            if !matches!(&parsed, Parsed::Event(event) if crate::known::event(&event.event).is_none())
                || parsed.seq() != lines.len() as u64 + 1
            {
                return Err(corrupt("unknown or noncontiguous recovery line"));
            }
            lines.push(raw.to_vec());
            Ok(true)
        })?;
        if lines.len() as u64 != slot.card.applied_seq {
            return Err(corrupt("recovery head mismatch"));
        }
        Ok(lines)
    }

    // The slot lock fences store writes and compaction swaps; this checks that the current
    // writer still names the expected hot file without requiring its entire history.
    #[cfg(any(unix, windows))]
    pub(super) fn check_recovery_head(&self, slot: &Slot) -> Result<File> {
        let corrupt = |detail: &str| StoreError::CorruptLog {
            thread: slot.id.to_string(),
            detail: detail.into(),
        };
        let file = self.open_log_read(&slot.log_path())?;
        let metadata = file.metadata()?;
        if metadata.len() != slot.len {
            return Err(corrupt("recovery log length changed"));
        }
        match (
            slot.log_file_id,
            self.file_identity(&file, &metadata, &slot.log_path()),
        ) {
            (Some(before), Some(now)) if before == now => {}
            (Some(_), Some(_)) => return Err(corrupt("recovery log identity changed")),
            // Never recorded, or not readable now: fail closed.
            _ => {
                return Err(corrupt(&format!(
                    "recovery log identity unavailable: {}",
                    self.identity_hint(&slot.dir)
                )));
            }
        }
        let (header, start) = log::read_header(&file, metadata.len())
            .map_err(|_| corrupt("invalid recovery header"))?;
        if header.epoch != slot.card.epoch || start != slot.header_end {
            return Err(corrupt("recovery epoch changed"));
        }
        if metadata.len() > start {
            let mut last = [0];
            log::read_at(&file, &mut last, metadata.len() - 1)?;
            if last[0] != b'\n' {
                return Err(corrupt("unterminated recovery log"));
            }
        }
        Ok(file)
    }

    #[cfg(not(any(unix, windows)))]
    pub(super) fn check_recovery_head(&self, slot: &Slot) -> Result<File> {
        Err(StoreError::CorruptLog {
            thread: slot.id.to_string(),
            detail: "recovery log identity cannot be verified on this platform".into(),
        })
    }
}
