//! Compaction plans and runs, and the full log validation.

use super::*;

impl Store {
    /// Compact when this append wrote a checkpoint (one follows every run.finished, so no run is
    /// active and the checkpoint carries the whole fold) and the hot file either passed the
    /// threshold or is past [CHECKPOINT_HEAVY_MIN_BYTES] and mostly superseded checkpoint copies
    /// (P0-02.4: a fold with 256 native agents copies ~170 KB per run).
    pub(super) fn compaction_plan(&self, slot: &mut Slot) -> Option<CompactionPlan> {
        // The last checkpoint written (by this append, or by startup settlement) is the cut; it is
        // taken either way so an old one is never reused.
        let (cut_seq, cut) = slot.last_checkpoint.take()?;
        let log_id = slot.log_file_id?;
        if slot.compacting
            || !matches!(slot.health, Health::Ready)
            || slot.fold.active_run_id.is_some()
            || !compaction_due(
                slot.len.saturating_sub(slot.header_end),
                slot.hot_checkpoint_bytes,
                self.opts.compact_bytes,
            )
        {
            return None;
        }
        slot.compacting = true;
        Some(CompactionPlan {
            dir: slot.dir.clone(),
            header_end: slot.header_end,
            cut,
            cut_seq,
            checkpoint_bytes: slot.hot_checkpoint_bytes,
            log_id,
        })
    }

    /// Move the hot file's lines before the plan's checkpoint into a sealed segment, then rewrite
    /// goat.jsonl from that checkpoint. Compression runs without the thread lock (the hot file only
    /// grows past `cut`); the swap happens under it. A failure before the swap leaves everything
    /// as it was. An uncertain swap poisons the thread like a failed sync.
    pub(super) fn compact(&self, entry: &Arc<Mutex<Slot>>, plan: CompactionPlan) {
        let done = |slot: &mut Slot| slot.compacting = false;
        let id = lock(entry).id.clone();
        let mut renamed = false;
        let log_path = plan.dir.join(LOG_FILE);
        // One source handle for the whole compaction: checked against the plan's identity before
        // anything is read from it, then used for the segment and the swap (no other open of the
        // path drives either).
        let prepared = (|| -> Result<Option<(File, segment::Segment)>> {
            let src = self.open_log_read(&log_path)?;
            match self.handle_identity(&src, &log_path) {
                Some(now) if now == plan.log_id => {}
                Some(_) => {
                    return Err(StoreError::CorruptLog {
                        thread: id.to_string(),
                        detail: REPLACED_OUTSIDE.into(),
                    });
                }
                None => return Err(self.identity_refusal(&id, &plan.dir)),
            }
            let (hot_first, _, _) = self.hot_lines_in(&src, &id, None)?;
            if plan.cut_seq <= hot_first {
                return Ok(None);
            }
            // Only on a clean layout: an interrupted compaction is finished by recovery first.
            let existing = segment::list(&plan.dir, false)?;
            if !matches!(
                segment::check(existing, hot_first),
                Ok(segment::Layout::Tiled(_))
            ) {
                return Ok(None);
            }
            let pause = lock(&self.compact_pause).clone();
            if let Some((reached, release)) = pause {
                reached.wait();
                release.wait();
            }
            let last = plan.cut_seq - 1;
            let refused: std::cell::RefCell<Option<StoreError>> = std::cell::RefCell::new(None);
            let sealed = segment::write(
                &plan.dir,
                hot_first,
                last,
                &src,
                plan.header_end,
                plan.cut,
                self.opts.fsync,
                &mut |file, partial| match self.handle_identity(file, partial) {
                    Some(_) => Ok(()),
                    None => {
                        *refused.borrow_mut() = Some(self.identity_refusal(&id, &plan.dir));
                        Err(std::io::Error::other("write gate refused the segment"))
                    }
                },
            )
            .map_err(|e| {
                renamed = plan.dir.join(segment::file_name(hot_first, last)).exists();
                refused.into_inner().unwrap_or_else(|| e.into())
            })?;
            Ok(Some((src, sealed)))
        })();
        let mut slot = lock(entry);
        let (src, sealed) = match prepared {
            Ok(Some(prepared)) => prepared,
            Ok(None) => return done(&mut slot),
            // The hot log is not the file the plan checked: quarantined like a read that found it
            // replaced; nothing was written.
            Err(e @ StoreError::CorruptLog { .. }) if !renamed && !is_refusal(&e) => {
                let _ = quarantine(&mut slot, e);
                return done(&mut slot);
            }
            Err(e) => {
                // The segment was renamed but its directory sync failed: the layout is uncertain
                // until a reopen reconciles it (recovery finishes or redoes the swap).
                if renamed && matches!(slot.health, Health::Ready) {
                    slot.health = Health::Poisoned(format!("compaction failed after rename: {e}"));
                    self.drop_writer(&mut slot);
                }
                return done(&mut slot);
            }
        };
        if self.faults().stop_compaction_before_swap {
            return;
        }
        if !matches!(slot.health, Health::Ready) || slot.log_file_id != Some(plan.log_id) {
            // Failed meanwhile: the segment is reconciled when the thread is next opened.
            return done(&mut slot);
        }
        // The slot lock prevents reopening the cached append handle until the swap and
        // identity update finish. The next write checks whichever file survived.
        #[cfg(windows)]
        slot.wait_for_log_snapshots();
        self.drop_writer(&mut slot);
        match self.rewrite_hot_checked(&id, &plan.dir, src, plan.log_id, plan.header_end, plan.cut)
        {
            Ok((len, new_id)) => {
                slot.len = len;
                slot.synced_len = len;
                // Its identity was read on the new file's own handle before it was written; it
                // never goes back to None in this run.
                slot.log_file_id = Some(new_id);
                slot.hints.clear();
                slot.last_checkpoint = None;
                slot.hot_checkpoint_bytes = slot
                    .hot_checkpoint_bytes
                    .saturating_sub(plan.checkpoint_bytes);
            }
            // Refused before the swap (the new file's identity unreadable): nothing changed; the
            // segment is reconciled when the thread is next opened.
            Err(e) if is_refusal(&e) => {}
            Err(e @ StoreError::CorruptLog { .. }) => {
                // The destination was found replaced right before the rename: not swapped.
                let _ = quarantine(&mut slot, e);
            }
            // Another Windows reader can still deny replacement. Only roll back the
            // redundant segment if the original file, length and epoch are intact.
            // If unlink is blocked too, startup reconciles the overlapping segment.
            Err(StoreError::Io(e))
                if cfg!(windows)
                    && matches!(e.raw_os_error(), Some(5 | 32 | 33))
                    && self.check_recovery_head(&slot).is_ok() =>
            {
                let _ = fs::remove_file(sealed.path);
            }
            Err(e) => {
                slot.health = Health::Poisoned(format!("compaction swap failed: {e}"));
                slot.swap_uncertain = true;
            }
        }
        done(&mut slot);
    }

    /// Sealed segments of a thread whose hot file starts at seq `hot_first`, oldest first. A segment
    /// left by an interrupted compaction (it overlaps the hot file) is not history yet.
    pub(super) fn segments_for_read(
        &self,
        slot: &Slot,
        hot_first: u64,
    ) -> Result<Vec<segment::Segment>> {
        let segments = segment::list(&slot.dir, false)?;
        match segment::check(segments, hot_first) {
            Ok(segment::Layout::Tiled(tiled)) => Ok(tiled),
            Ok(segment::Layout::Interrupted { tiled, .. }) => Ok(tiled),
            Err(detail) => Err(StoreError::CorruptLog {
                thread: slot.id.to_string(),
                detail,
            }),
        }
    }

    pub(super) fn validate(
        &self,
        slot: &Slot,
        card: &ThreadCard,
        fold: &Fold,
        event: &mut LogEvent,
    ) -> Result<blob::ItemBlobs> {
        let invalid = |msg: String| Err(StoreError::InvalidEvent(msg));
        if let Some(field) = crate::known::event(event) {
            return invalid(format!("invalid or unknown value in {field}"));
        }
        match event {
            // The steer send boundary: only a queued input, only into the active run.
            LogEvent::InputSteering(e) => {
                if fold.active_run_id.as_ref() != Some(&e.run_id) {
                    return invalid(format!(
                        "input.steering into {} which is not the active run",
                        e.run_id
                    ));
                }
                if !fold.queued_inputs.iter().any(|q| q.input_id == e.input_id) {
                    return invalid(format!(
                        "input.steering for {} which is not queued",
                        e.input_id
                    ));
                }
            }
            // Engine read confirmation for an accepted steer of the active run.
            LogEvent::InputSteerRead(e) => {
                if fold.active_run_id.as_ref() != Some(&e.run_id) {
                    return invalid(format!(
                        "input.steer_read into {} which is not the active run",
                        e.run_id
                    ));
                }
                if !fold.steered_inputs.iter().any(|q| q.input_id == e.input_id) {
                    return invalid(format!(
                        "input.steer_read for {} which is not an accepted steer",
                        e.input_id
                    ));
                }
            }
            LogEvent::ThreadChanged(e) => {
                if let Some(result) = &e.last_title_regeneration {
                    let matching = e
                        .title_regeneration
                        .as_ref()
                        .or(card.title_regeneration.as_ref())
                        .is_some_and(|pending| pending.request_id == result.request_id);
                    if !matching {
                        let mut other = (**e).clone();
                        other.last_title_regeneration = None;
                        if other != ThreadChanged::default() {
                            return invalid(
                                "stale title regeneration completion cannot change other fields"
                                    .into(),
                            );
                        }
                    }
                }
                if let Some(pending) = &e.title_regeneration {
                    if card.title_regeneration.is_some() {
                        return invalid("title regeneration is already pending".into());
                    }
                    if !goat2_contracts::serde_util::is_rfc3339(&pending.started_at) {
                        return invalid(
                            "title regeneration startedAt is not an RFC 3339 timestamp".into(),
                        );
                    }
                }
                if let Some(result) = &mut e.last_title_regeneration {
                    if !goat2_contracts::serde_util::is_rfc3339(&result.completed_at) {
                        return invalid(
                            "title regeneration completedAt is not an RFC 3339 timestamp".into(),
                        );
                    }
                    match result.outcome {
                        TitleRegenerationOutcome::Renamed => {
                            if e.title.is_none() || e.title_source != Some(Some(TitleSource::Auto))
                            {
                                return invalid("renamed title regeneration requires title and titleSource auto".into());
                            }
                            let pending = e
                                .title_regeneration
                                .as_ref()
                                .or(card.title_regeneration.as_ref());
                            if pending.is_none_or(|p| p.request_id != result.request_id) {
                                return invalid(
                                    "renamed title regeneration does not match pending request"
                                        .into(),
                                );
                            }
                        }
                        TitleRegenerationOutcome::Unchanged | TitleRegenerationOutcome::Failed => {
                            if e.title.is_some() {
                                return invalid(
                                    "unchanged or failed title regeneration cannot include title"
                                        .into(),
                                );
                            }
                        }
                        TitleRegenerationOutcome::Unknown(_) => {
                            return invalid("unknown title regeneration outcome".into());
                        }
                    }
                    if let Some(message) = &mut result.message {
                        *message = clamp_chars(message, NEEDS_YOU_SUMMARY_MAX_CHARS);
                    }
                }
                if e.provider_instance_id.is_some() {
                    if fold.counters.inputs != 0
                        || fold.counters.runs != 0
                        || card.engine_ref.is_some()
                    {
                        return invalid("providerInstanceId: the engine instance can change only before the thread's first input".into());
                    }
                    if e.model_selection.is_none() {
                        return invalid("providerInstanceId: requires modelSelection".into());
                    }
                    if e.model_selection.as_ref().is_some_and(|model| {
                        Some(&model.instance_id) != e.provider_instance_id.as_ref()
                    }) {
                        return invalid("providerInstanceId: providerInstanceId and modelSelection.instanceId must name the same instance".into());
                    }
                }
                if e.last_snooze_wake_at
                    .as_ref()
                    .and_then(|v| v.as_ref())
                    .is_some_and(|v| !goat2_contracts::serde_util::is_rfc3339(v))
                {
                    return invalid("lastSnoozeWakeAt is not an RFC 3339 timestamp".into());
                }
                if let Some(title) = &mut e.title {
                    *title = clamp_chars(title, CARD_TITLE_MAX_CHARS);
                }
            }
            LogEvent::InputAccepted(e) => {
                if e.text.len() > BLOB_THRESHOLD_BYTES {
                    return Err(StoreError::PayloadTooLarge(format!(
                        "input {} text is {} bytes; the host stores large input as an attachment",
                        e.input_id,
                        e.text.len()
                    )));
                }
                if fold.queued_inputs.iter().any(|q| q.input_id == e.input_id) {
                    return invalid(format!("input {} is already queued", e.input_id));
                }
                // The resend hold is in the log; the Stop hold, the run slot and the collect
                // window are host rules the store cannot see.
                if e.starts_run
                    && fold
                        .open_requests
                        .iter()
                        .any(|r| r.kind == RequestKind::Resend)
                {
                    return invalid(format!(
                        "startsRun: input {} cannot start while a resend request is open",
                        e.input_id
                    ));
                }
            }
            LogEvent::InputChanged(e) => {
                match e.starts_run {
                    Some(true) => {
                        return invalid(format!(
                            "startsRun: true on input.changed for {} is reserved",
                            e.input_id
                        ));
                    }
                    Some(false) if !fold.starting_input_ids.contains(&e.input_id) => {
                        return invalid(format!(
                            "startsRun: false for input {} which is not starting",
                            e.input_id
                        ));
                    }
                    _ => {}
                }
                let Some(pos) = fold
                    .queued_inputs
                    .iter()
                    .position(|q| q.input_id == e.input_id)
                else {
                    return invalid(format!("input {} is not queued", e.input_id));
                };
                let _ = pos;
                if let Some(p) = e.position
                    && p as usize >= fold.queued_inputs.len()
                {
                    return invalid(format!("position {p} is outside the queue"));
                }
                if let Some(text) = &e.text
                    && text.len() > BLOB_THRESHOLD_BYTES
                {
                    return Err(StoreError::PayloadTooLarge(format!(
                        "input {} text",
                        e.input_id
                    )));
                }
            }
            LogEvent::RunStarted(e) => {
                if let Some(active) = &fold.active_run_id {
                    return invalid(format!(
                        "run {active} is still active; cannot start {}",
                        e.run_id
                    ));
                }
            }
            // A pending steer belongs to the active run: an outcome naming another run (a stale or
            // stray answer) must not settle it, or a declined one could queue it for a second send.
            LogEvent::InputDelivered(e)
                if fold.pending_steers.iter().any(|q| q.input_id == e.input_id)
                    && fold.active_run_id.as_ref() != Some(&e.run_id) =>
            {
                return invalid(format!(
                    "input {} is a pending steer of the active run; an outcome for run {} cannot settle it",
                    e.input_id, e.run_id
                ));
            }
            LogEvent::InputDelivered(e)
                if e.delivered_as == DeliveredAs::Steer
                    && e.outcome == DeliveryOutcome::Declined
                    && !fold.queued_inputs.iter().any(|q| q.input_id == e.input_id)
                    && !fold.steered_inputs.iter().any(|q| q.input_id == e.input_id)
                    && !fold.pending_steers.iter().any(|q| q.input_id == e.input_id) =>
            {
                return invalid(format!(
                    "declined steer {} is neither queued, pending nor an accepted steer",
                    e.input_id
                ));
            }
            // A steer in its send window is settled by a steer outcome, never by a turn.
            LogEvent::InputDelivered(e)
                if e.delivered_as == DeliveredAs::Turn
                    && fold.pending_steers.iter().any(|q| q.input_id == e.input_id) =>
            {
                return invalid(format!(
                    "input {} is a pending steer; a turn delivery cannot settle it",
                    e.input_id
                ));
            }
            LogEvent::RunFinished(e)
                if e.stopped_by.is_some() && e.outcome != RunOutcome::Interrupted =>
            {
                return invalid("stoppedBy requires interrupted outcome".into());
            }
            LogEvent::RunFinished(e) if fold.active_run_id.as_ref() != Some(&e.run_id) => {
                return invalid(format!("run {} is not the active run", e.run_id));
            }
            LogEvent::RunAccepted(e) if fold.active_run_id.as_ref() != Some(&e.run_id) => {
                return invalid(format!("run {} is not the active run", e.run_id));
            }
            LogEvent::RequestOpened(e) => {
                e.opened_at = None;
                e.summary = clamp_chars(&e.summary, NEEDS_YOU_SUMMARY_MAX_CHARS);
                if let Some(at) = e.expires_at.as_deref()
                    && !goat2_contracts::serde_util::is_rfc3339(at)
                {
                    return invalid(format!("request {} has an invalid expiresAt", e.request_id));
                }
                // A secret request says what to ask for (and only it does): the person's answer
                // never comes back through the log.
                if (e.kind == RequestKind::Secret) != e.secret.is_some() {
                    return invalid(format!(
                        "request {} of kind {} must carry secret exactly when its kind is secret",
                        e.request_id,
                        e.kind.as_str()
                    ));
                }
                // A hand-off request says what it holds (and only it does).
                if (e.kind == RequestKind::Handoff) != e.handoff.is_some() {
                    return invalid(format!(
                        "request {} of kind {} must carry handoff exactly when its kind is handoff",
                        e.request_id,
                        e.kind.as_str()
                    ));
                }
                // A resend request holds a run's inputs: under its run's id, and opened while that run
                // is active (the store's own unknown-run request may also be repeated afterwards, as
                // the host does right after run.finished {unknown}: a no-op).
                if e.kind == RequestKind::Resend {
                    let Some(run) = e.run_id.as_ref() else {
                        return invalid(format!(
                            "resend request {} must name its run",
                            e.request_id
                        ));
                    };
                    if e.request_id != fold::resend_request_id(run) {
                        return invalid(format!(
                            "resend request for run {run} must use id resend:{run}"
                        ));
                    }
                    let already_open = fold
                        .open_requests
                        .iter()
                        .any(|r| r.request_id == e.request_id);
                    if fold.active_run_id.as_ref() != Some(run) && !already_open {
                        return invalid(format!(
                            "resend request for run {run}, which is not the active run"
                        ));
                    }
                    // A start failure's request must have the run's inputs to hold: a declined start
                    // writes the request and run.finished {failed}, not per-input declined lines
                    // (those take the inputs off the run, so the hold would be empty and "drop" would
                    // leave them queued).
                    if fold.active_run_id.as_ref() == Some(run)
                        && !already_open
                        && !fold.active_run_reached_engine
                        && fold.active_run_input_ids.is_empty()
                        && fold.steered_inputs.is_empty()
                        && fold.pending_steers.is_empty()
                    {
                        return invalid(format!(
                            "resend request for run {run}, which has no inputs left to hold"
                        ));
                    }
                }
            }
            // Once the host has opened the start-failure request, the run's inputs are held at
            // run.finished; a turn delivery outcome can no longer take them off the run.
            LogEvent::InputDelivered(e)
                if e.delivered_as == DeliveredAs::Turn
                    && e.outcome == DeliveryOutcome::Declined
                    && fold.active_run_id.as_ref() == Some(&e.run_id)
                    && !fold.active_run_reached_engine
                    && fold
                        .open_requests
                        .iter()
                        .any(|r| r.request_id == fold::resend_request_id(&e.run_id)) =>
            {
                return invalid(format!(
                    "run {} already has its start-failure request; a declined start writes no declined deliveries",
                    e.run_id
                ));
            }
            LogEvent::ChildStarted(e) => {
                if fold.running_child_ids.contains(&e.child_thread_id) {
                    return invalid(format!("child {} is already running", e.child_thread_id));
                }
                let shared = lock(&self.shared);
                let parent_ok = shared
                    .cards
                    .get(&e.child_thread_id)
                    .and_then(|c| c.parent.as_ref())
                    .is_some_and(|p| p.thread_id == card.id);
                if !parent_ok {
                    return invalid(format!(
                        "child {} does not exist or its parent is not {}",
                        e.child_thread_id, slot.id
                    ));
                }
            }
            LogEvent::ChildReported(e) => {
                e.summary = clamp_bytes(&e.summary, CHILD_SUMMARY_MAX_BYTES);
            }
            // G16: a started thread moves to another instance only with nothing in flight.
            LogEvent::ProviderSwitched(e) => {
                // Pre-compaction context fork (`CheckpointSummary` on a fresh forked thread)
                // legitimately seeds a same-provider checkpoint handoff before the fork's first run.
                let pre_compact_fork = e.strategy
                    == goat2_contracts::HandoffStrategy::CheckpointSummary
                    && card.forked_from.is_some();
                // "Started" is the same test thread.changed uses to refuse an instance change: an
                // input, a run or an engine ref (a native fork starts with one), so exactly one of
                // the two events can change a thread's instance.
                if !pre_compact_fork
                    && fold.counters.inputs == 0
                    && fold.counters.runs == 0
                    && card.engine_ref.is_none()
                {
                    return invalid("provider.switched: the thread has not started; change the instance with thread.changed".into());
                }
                if !pre_compact_fork && e.provider_instance_id == card.engine.provider_instance_id {
                    return invalid(
                        "provider.switched: the thread is already on that instance".into(),
                    );
                }
                if e.model_selection.instance_id != e.provider_instance_id {
                    return invalid(
                        "provider.switched: modelSelection must name the new instance".into(),
                    );
                }
                if e.from_provider_instance_id != card.engine.provider_instance_id
                    || e.from_model_selection != card.engine.model_selection
                {
                    return invalid("provider.switched: from does not match the thread's current instance and model".into());
                }
                let in_flight = if fold.active_run_id.is_some() {
                    Some("a run is active")
                } else if !fold.pending_steers.is_empty() {
                    Some("a steer is pending")
                } else if !fold.starting_input_ids.is_empty() {
                    Some("an input is starting a run")
                } else if !fold.held_inputs.is_empty()
                    || fold
                        .open_requests
                        .iter()
                        .any(|r| r.kind == RequestKind::Resend)
                {
                    Some("inputs are held for resend")
                } else if fold.open_requests.iter().any(|r| {
                    // An engine request raised outside a run lives as long as the old session; a
                    // move would leave it with nothing to answer it. Agent asks are the thread's,
                    // and the host withdraws a usage limit itself. An origin from a newer build
                    // counts as the engine's.
                    r.run_id.is_none()
                        && !matches!(r.kind, RequestKind::Resend | RequestKind::UsageLimit)
                        && !matches!(r.origin, Some(RequestOrigin::Agent))
                }) {
                    Some("an engine request is open (resolve it before the move)")
                } else {
                    None
                };
                if let Some(reason) = in_flight {
                    return invalid(format!("provider.switched: {reason}"));
                }
            }
            LogEvent::SessionCleared(_) => {
                let in_flight = if fold.active_run_id.is_some() {
                    Some("a run is active")
                } else if !fold.pending_steers.is_empty() {
                    Some("a steer is pending")
                } else if !fold.starting_input_ids.is_empty() {
                    Some("an input is starting a run")
                } else if !fold.held_inputs.is_empty()
                    || fold
                        .open_requests
                        .iter()
                        .any(|r| r.kind == RequestKind::Resend)
                {
                    Some("inputs are held for resend")
                } else {
                    None
                };
                if let Some(reason) = in_flight {
                    return invalid(format!("session.cleared: {reason}"));
                }
            }
            LogEvent::BranchSwitched(e) => {
                let in_flight = if fold.active_run_id.is_some() {
                    Some("a run is active")
                } else if !fold.pending_steers.is_empty() {
                    Some("a steer is pending")
                } else if !fold.starting_input_ids.is_empty() {
                    Some("an input is starting a run")
                } else if !fold.held_inputs.is_empty()
                    || fold
                        .open_requests
                        .iter()
                        .any(|r| r.kind == RequestKind::Resend)
                {
                    Some("inputs are held for resend")
                } else {
                    None
                };
                if let Some(reason) = in_flight {
                    return invalid(format!("branch.switched: {reason}"));
                }
                match e.execution_mode {
                    BranchExecutionMode::FreshRoot => {
                        if e.active_head_run_id.is_some() || e.engine_ref.is_some() {
                            return invalid(
                                "branch.switched: fresh_root requires null activeHeadRunId and no engineRef"
                                    .into(),
                            );
                        }
                    }
                    BranchExecutionMode::ContextCarryover => {
                        if e.active_head_run_id.is_none() || e.engine_ref.is_some() {
                            return invalid(
                                "branch.switched: context_carryover requires activeHeadRunId and no engineRef"
                                    .into(),
                            );
                        }
                    }
                    BranchExecutionMode::NativeFork | BranchExecutionMode::NativeResume => {
                        if e.active_head_run_id.is_none()
                            || e.engine_ref.as_ref().is_none_or(|r| r.id.trim().is_empty())
                        {
                            return invalid(
                                "branch.switched: native mode requires activeHeadRunId and non-empty engineRef"
                                    .into(),
                            );
                        }
                    }
                }
            }
            LogEvent::ItemCompleted(item) => {
                // A handoff item reaches the log settled: `pending` is live-only.
                if let TurnItemBody::Handoff {
                    handoff_status: HandoffStatus::Pending,
                    ..
                } = &item.item.body
                {
                    return invalid(
                        "item.completed for a handoff that is still pending (ready or failed only)"
                            .into(),
                    );
                }
                // Only finished items reach the log; streaming deltas go to subscribers from
                // memory (storage.md rule 2), so a fast stream never turns into per-token syncs.
                if !item_is_finished(&item.item) {
                    return Err(StoreError::InvalidEvent(format!(
                        "item.completed for item {} that is still streaming or not finished",
                        item.item.id
                    )));
                }
                return blob::prepare_item(item);
            }
            _ => {}
        }
        Ok(blob::ItemBlobs::default())
    }
}
