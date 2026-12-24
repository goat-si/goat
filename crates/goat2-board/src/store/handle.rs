//! One open board: its lock, journal, derived state and the commit path. Every method runs under the
//! board's mutex (see [super::file::FileBoardStore]).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::sync::atomic::Ordering;

use goat2_contracts::{
    BoardDeliveryReceipt, BoardDeliveryState, BoardEpoch, BoardEvent, BoardEventKind,
    BoardMemberId, BoardPlan, BoardPrincipal, BoardSummary, BoardSystemChange, BoardTrustPartition,
    BoardWaiterId, ThreadId,
};

use crate::broadcast::BroadcastGuard;
use crate::error::{BoardError, BoardResult, ReadOnlyReason};
use crate::loop_guard::{HopCheck, LoopGuard};
use crate::plan::empty_plan;
use crate::state::{BoardState, RECENT_EVENTS_CAPACITY};
use crate::wake::{BoardEffectiveWakePolicy, BoardWake};

use super::StatsCounters;
use super::journal::{self, JournalHeader, Recovery};
use super::layout::BoardLayout;
use super::records::{
    FORMAT_VERSION, IdempotencyEntry, OFFSET_STRIDE, PlanFile, Record, RecordBody, SNAPSHOT_EVERY,
    SNAPSHOT_PERSON_RESOLVED_VERSION, Snapshot,
};
use super::snapshot;

/// An open board.
pub struct BoardHandle {
    pub(super) layout: BoardLayout,
    pub(super) board_id: goat2_contracts::BoardId,
    pub(super) owner: ThreadId,
    journal: Option<File>,
    _lock: File,
    pub(super) header: JournalHeader,
    next_pos: u64,
    end_offset: u64,
    pub(super) state: BoardState,
    pub(super) plan: BoardPlan,
    pub(super) owner_member: Option<BoardMemberId>,
    pub(super) thread_generations: HashMap<ThreadId, u64>,
    /// Pinned per-thread wake policies ([RecordBody::WakePolicy] with a thread).
    pub(super) thread_wake: HashMap<ThreadId, BoardEffectiveWakePolicy>,
    pub(super) idempotency: HashMap<(String, String), IdempotencyEntry>,
    pub(super) loop_guard: LoopGuard,
    pub(super) broadcast: BroadcastGuard,
    offsets: BTreeMap<u64, u64>,
    pub(super) read_only: Option<ReadOnlyReason>,
    pub(super) last_event_at: Option<String>,
    records_since_snapshot: u64,
    /// Newest event time seen (drives idempotency pruning at snapshot time).
    last_at_ms: u64,
    /// Periodic snapshot writes that failed after their record committed (retried on later commits).
    pub(super) snapshot_failures: u64,
    /// Process-local synchronous waiters: waiter id -> waiting thread.
    pub(super) sync_waiters: HashMap<BoardWaiterId, ThreadId>,
    /// Process-local: parked asynchronous waiters a post already woke. Their wake stays owed (listed
    /// for the first event that satisfied them) until it is confirmed; later posts add no second one.
    pub(super) woken_waiters: HashSet<BoardWaiterId>,
}

fn lock_board(layout: &BoardLayout) -> BoardResult<File> {
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&layout.lock)?;
    match lock.try_lock() {
        Ok(()) => Ok(lock),
        Err(fs::TryLockError::WouldBlock) => Err(BoardError::Busy),
        Err(fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

fn decode(value: serde_json::Value, pos: u64) -> Result<Record, ReadOnlyReason> {
    serde_json::from_value(value).map_err(|_| ReadOnlyReason::CorruptJournal { pos })
}

fn next_journal_path(layout: &BoardLayout) -> std::path::PathBuf {
    layout.dir.join("board.jsonl.next")
}

impl BoardHandle {
    /// Create a new board folder with its header. Fails if a journal already exists.
    pub(super) fn create(
        layout: BoardLayout,
        owner: &ThreadId,
        partition: BoardTrustPartition,
        wake: BoardEffectiveWakePolicy,
    ) -> BoardResult<Self> {
        fs::create_dir_all(&layout.dir)?;
        let lock = lock_board(&layout)?;
        let header = JournalHeader {
            v: FORMAT_VERSION,
            kind: "header".into(),
            journal_id: uuid::Uuid::new_v4().to_string(),
            epoch: BoardEpoch::new(uuid::Uuid::new_v4().to_string()),
            base_pos: 1,
            retained_from_seq: 1,
            partition: Some(partition),
            wake: Some(wake),
        };
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&layout.journal)?;
        let end_offset = journal::append(&mut file, &header)?;
        journal::sync_dir(&layout.dir)?;
        let board_id = goat2_contracts::BoardId::for_owner(owner);
        Ok(Self {
            plan: empty_plan(&board_id),
            board_id,
            owner: owner.clone(),
            layout,
            journal: Some(file),
            _lock: lock,
            header,
            next_pos: 1,
            end_offset,
            state: BoardState::default(),
            owner_member: None,
            thread_generations: HashMap::new(),
            thread_wake: HashMap::new(),
            idempotency: HashMap::new(),
            loop_guard: LoopGuard::default(),
            broadcast: BroadcastGuard::default(),
            offsets: BTreeMap::new(),
            read_only: None,
            last_event_at: None,
            records_since_snapshot: 0,
            last_at_ms: 0,
            snapshot_failures: 0,
            sync_waiters: HashMap::new(),
            woken_waiters: HashSet::new(),
        })
    }

    /// Open an existing board: finish or undo an interrupted compaction, load the snapshot, replay the
    /// journal tail. A newer format or damaged history opens read-only; nothing is wiped.
    pub(super) fn open(
        layout: BoardLayout,
        owner: &ThreadId,
        stats: &StatsCounters,
    ) -> BoardResult<Self> {
        let lock = lock_board(&layout)?;
        let snapshot = if layout.snapshot.exists() {
            Some(snapshot::read::<Snapshot>(&layout.snapshot))
        } else {
            None
        };
        // Which journal is current after an interrupted compaction: only a readable snapshot can tell.
        // When it cannot, both files stay and the board opens read-only without any repair.
        let next = next_journal_path(&layout);
        let mut undecided = None;
        if next.exists() {
            match &snapshot {
                Some(Ok(snap)) if header_id(&next).as_deref() == Some(snap.journal_id.as_str()) => {
                    fs::rename(&next, &layout.journal)?;
                    journal::sync_dir(&layout.dir)?;
                }
                Some(Ok(snap))
                    if header_id(&layout.journal).as_deref() == Some(snap.journal_id.as_str()) =>
                {
                    fs::remove_file(&next)?;
                    journal::sync_dir(&layout.dir)?;
                }
                Some(Err(BoardError::ReadOnly(reason))) => undecided = Some(reason.clone()),
                _ => undecided = Some(ReadOnlyReason::SnapshotCorrupt),
            }
        }
        let board_id = goat2_contracts::BoardId::for_owner(owner);
        let read_only_open = |layout: BoardLayout, lock: File, reason: ReadOnlyReason| {
            let recovery = journal::recover_without_repair(&layout.journal)?;
            let handle = Self::empty(layout, owner, lock, &recovery);
            Ok::<_, BoardError>((handle, recovery, Some(reason)))
        };
        let (mut handle, recovery, snapshot_failure) = match (undecided, snapshot) {
            (Some(reason), _) => read_only_open(layout, lock, reason)?,
            (None, Some(Ok(snap))) => {
                match journal::recover_tail(
                    &layout.journal,
                    &snap.journal_id,
                    snap.applied_offset,
                    snap.applied_pos + 1,
                ) {
                    Ok(recovery) => {
                        let handle = Self::from_snapshot(layout, owner, lock, snap, &recovery);
                        (handle, recovery, None)
                    }
                    Err(BoardError::ReadOnly(reason)) => read_only_open(layout, lock, reason)?,
                    Err(error) => return Err(error),
                }
            }
            (None, Some(Err(BoardError::ReadOnly(reason)))) => {
                read_only_open(layout, lock, reason)?
            }
            (None, Some(Err(error))) => return Err(error),
            (None, None) => {
                let recovery = journal::recover(&layout.journal)?;
                let handle = Self::empty(layout, owner, lock, &recovery);
                (handle, recovery, None)
            }
        };
        debug_assert_eq!(handle.board_id, board_id);
        if snapshot_failure.is_none() {
            handle.fill_recent(stats)?;
        }
        handle.read_only = snapshot_failure;
        for record in recovery.records {
            stats
                .journal_records_decoded
                .fetch_add(1, Ordering::Relaxed);
            let pos = record
                .value
                .get("pos")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            match decode(record.value, pos) {
                Ok(decoded) => {
                    handle.apply(&decoded, record.offset);
                    handle.next_pos = decoded.pos + 1;
                    handle.end_offset = record.end_offset;
                }
                Err(reason) => {
                    handle.read_only.get_or_insert(reason);
                    break;
                }
            }
        }
        if let Some(reason) = recovery.read_only {
            handle.read_only.get_or_insert(reason);
        }
        if handle.read_only.is_none() {
            handle.journal = Some(
                OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&handle.layout.journal)?,
            );
            handle.end_offset = handle.layout.journal.metadata()?.len();
            handle.sync_plan_file()?;
        }
        Ok(handle)
    }

    fn empty(layout: BoardLayout, owner: &ThreadId, lock: File, recovery: &Recovery) -> Self {
        let board_id = goat2_contracts::BoardId::for_owner(owner);
        let header = recovery.header.clone();
        Self {
            plan: empty_plan(&board_id),
            board_id,
            owner: owner.clone(),
            layout,
            journal: None,
            _lock: lock,
            next_pos: header.base_pos,
            end_offset: 0,
            header,
            state: BoardState::default(),
            owner_member: None,
            thread_generations: HashMap::new(),
            thread_wake: HashMap::new(),
            idempotency: HashMap::new(),
            loop_guard: LoopGuard::default(),
            broadcast: BroadcastGuard::default(),
            offsets: BTreeMap::new(),
            read_only: None,
            last_event_at: None,
            records_since_snapshot: 0,
            last_at_ms: 0,
            snapshot_failures: 0,
            sync_waiters: HashMap::new(),
            woken_waiters: HashSet::new(),
        }
    }

    fn from_snapshot(
        layout: BoardLayout,
        owner: &ThreadId,
        lock: File,
        snap: Snapshot,
        recovery: &Recovery,
    ) -> Self {
        let mut handle = Self::empty(layout, owner, lock, recovery);
        handle.next_pos = snap.applied_pos + 1;
        handle.end_offset = snap.applied_offset;
        handle.state = snap.state;
        handle.plan = snap.plan;
        handle.owner_member = snap.owner_member;
        handle.thread_generations = snap.thread_generations;
        handle.thread_wake = snap.thread_wake;
        handle.header.wake = Some(snap.wake);
        handle.idempotency = snap
            .idempotency
            .into_iter()
            .map(|(principal, request, entry)| ((principal, request), entry))
            .collect();
        handle.loop_guard = snap.loop_guard;
        handle.broadcast = snap.broadcast;
        handle.offsets = snap.offsets.into_iter().collect();
        handle.last_event_at = snap.last_event_at;
        handle
    }

    /// Refill the in-memory window of recent events from the journal (after a snapshot load),
    /// and backfill `last_post_seq_by_member` for snapshots persisted before that index existed.
    fn fill_recent(&mut self, stats: &StatsCounters) -> BoardResult<()> {
        let high_water = self.state.high_water;
        if high_water == 0 {
            return Ok(());
        }
        let from = high_water
            .saturating_sub(RECENT_EVENTS_CAPACITY as u64 - 1)
            .max(self.header.retained_from_seq)
            .max(1);
        let events = self.scan_journal(from, high_water, usize::MAX, stats, |_| true)?;
        self.state.recent_events = events.into();
        if self.state.backfill_last_post_seq_from_recent() {
            self.records_since_snapshot = self.records_since_snapshot.max(1);
        }
        Ok(())
    }

    pub(super) fn partition(&self) -> BoardTrustPartition {
        self.header
            .partition
            .unwrap_or(BoardTrustPartition::Personal)
    }

    pub(super) fn wake_policy(&self) -> BoardEffectiveWakePolicy {
        self.header.wake.unwrap_or(BoardEffectiveWakePolicy::Always)
    }

    pub(super) fn ensure_writable(&self) -> BoardResult<()> {
        if let Some(reason) = &self.read_only {
            return Err(BoardError::ReadOnly(reason.clone()));
        }
        if self.state.tombstoned {
            return Err(BoardError::Tombstoned);
        }
        Ok(())
    }

    /// Append one record, fsync it, then apply it. On a failed append the file is cut back to the last
    /// committed byte so a partial line never precedes a later record.
    pub(super) fn commit(&mut self, body: RecordBody) -> BoardResult<Record> {
        self.commit_at(body, None)
    }

    pub(super) fn commit_at(
        &mut self,
        body: RecordBody,
        alias_at_ms: Option<u64>,
    ) -> BoardResult<Record> {
        if let Some(reason) = &self.read_only {
            return Err(BoardError::ReadOnly(reason.clone()));
        }
        let record = Record {
            alias_at_ms,
            v: FORMAT_VERSION,
            pos: self.next_pos,
            body,
        };
        let file = self
            .journal
            .as_mut()
            .ok_or(BoardError::ReadOnly(ReadOnlyReason::SnapshotCorrupt))?;
        let offset = self.end_offset;
        match journal::append(file, &record) {
            Ok(end) => self.end_offset = end,
            Err(error) => {
                if file.set_len(offset).and_then(|()| file.sync_all()).is_err() {
                    self.read_only = Some(ReadOnlyReason::CorruptJournal { pos: record.pos });
                }
                return Err(error);
            }
        }
        self.next_pos += 1;
        self.apply(&record, offset);
        self.records_since_snapshot += 1;
        if self.records_since_snapshot >= SNAPSHOT_EVERY {
            // The record is committed; the snapshot is derived. A failed write is retried on the next
            // commit and never reported as a failed mutation.
            if self.write_snapshot().is_err() {
                self.snapshot_failures += 1;
            }
        }
        Ok(record)
    }

    /// Apply a committed record to every index. Used for live commits and for replay alike.
    fn apply(&mut self, record: &Record, offset: u64) {
        match &record.body {
            RecordBody::Event { .. } => self.apply_event(&record.body, offset),
            RecordBody::Receipt { receipt } => self.state.apply_receipt(receipt.clone()),
            RecordBody::PersonResolved { receipt } => {
                self.state.apply_person_resolution(receipt.clone())
            }
            RecordBody::WaiterParked { waiter } => {
                self.state.park_waiter(waiter.clone());
                // A new wait replaces the member's older one.
                let parked = &self.state.waiters;
                self.woken_waiters.retain(|id| parked.contains_key(id));
            }
            RecordBody::WaiterClosed { waiter_id, .. } => {
                self.state.close_waiter(waiter_id);
                self.sync_waiters.remove(waiter_id);
                self.woken_waiters.remove(waiter_id);
            }
            RecordBody::Channel { delta } => self
                .state
                .apply_channel(delta, record.alias_at_ms.unwrap_or(self.last_at_ms)),
            RecordBody::Plan { plan } => self.plan = plan.clone(),
            RecordBody::WakePolicy { policy, thread_key } => match thread_key {
                Some(thread) => _ = self.thread_wake.insert(thread.clone(), *policy),
                None => self.header.wake = Some(*policy),
            },
        }
    }

    fn apply_event(&mut self, body: &RecordBody, offset: u64) {
        let RecordBody::Event {
            seq,
            at_ms,
            principal_key,
            client_request_id,
            payload_hash,
            auto_mute,
            event,
        } = body
        else {
            return;
        };
        let (seq, at_ms) = (*seq, *at_ms);
        self.last_at_ms = self.last_at_ms.max(at_ms);
        if seq == self.header.retained_from_seq || seq % OFFSET_STRIDE == 1 {
            self.offsets.insert(seq, offset);
        }
        let author_member = match &event.author {
            BoardPrincipal::Member { member_id } => Some(member_id.clone()),
            _ => None,
        };
        if let Some(BoardSystemChange::MemberJoined { membership }) = &event.system {
            if membership.origin == goat2_contracts::BoardMembershipOrigin::Owner {
                self.owner_member = Some(membership.member_id.clone());
            }
            self.thread_generations.insert(
                membership.thread_key.clone(),
                membership.membership_generation,
            );
        }
        if let Some(id) = &author_member {
            if *auto_mute
                && event.kind == BoardEventKind::Done
                && Some(id) != self.owner_member.as_ref()
            {
                self.state.done_members.insert(id.clone());
                self.state.muted_members.insert(id.clone());
                // A crash between the event and its close records must not revive the wait.
                if let Some(ids) = self.state.waiters_by_member.get(id).cloned() {
                    for id in ids {
                        self.state.close_waiter(&id);
                        self.sync_waiters.remove(&id);
                        self.woken_waiters.remove(&id);
                    }
                }
            } else if event.kind != BoardEventKind::System && event.kind != BoardEventKind::Done {
                self.state.revive(id);
            }
        }
        if event.author == BoardPrincipal::Person
            || event.kind == BoardEventKind::Emergency
            || (author_member.is_some() && author_member == self.owner_member)
        {
            for id in &event.to {
                self.state.revive(id);
            }
            if event.kind == BoardEventKind::Emergency
                && let Some(owner) = &self.owner_member
            {
                self.state.revive(owner);
            }
        }
        let eligible = |id: &&BoardMemberId| {
            Some(*id) != author_member.as_ref() && !self.state.muted_members.contains(*id)
        };
        let mut recipients: Vec<_> = if let Some(name) = &event.channel
            && (event.broadcast || event.to.is_empty())
        {
            self.state
                .channels
                .get(name)
                .into_iter()
                .flat_map(|ch| &ch.subscribers)
                .filter(eligible)
                .filter(|id| {
                    self.state.active_members.contains(*id)
                        && (event.broadcast
                            || Some(*id) != self.owner_member.as_ref()
                            || crate::wake::fast_path(event))
                })
                .cloned()
                .collect()
        } else if event.broadcast {
            self.state
                .active_members
                .iter()
                .filter(eligible)
                .cloned()
                .collect()
        } else {
            event.to.clone()
        };
        let owner_wakes = self
            .owner_member
            .as_ref()
            .is_some_and(|owner| self.wakes_owner(event, owner));
        if owner_wakes
            && let Some(owner) = &self.owner_member
            && !recipients.contains(owner)
        {
            recipients.push(owner.clone());
        }
        let tombstone = matches!(event.system, Some(BoardSystemChange::Tombstoned));
        // A routine post to the owner of a board_only board is written to the board, not queued: the
        // owner reads it there and is not woken. Doorbell and settled-work wakes are queued.
        let quiet_owner = self
            .owner_member
            .clone()
            .filter(|_| self.wake_policy() == BoardEffectiveWakePolicy::BoardOnly && !owner_wakes);
        self.state.apply_event(event.as_ref().clone());
        for member_id in recipients {
            let state = match quiet_owner.as_ref() == Some(&member_id)
                || self.state.muted_members.contains(&member_id)
            {
                true => BoardDeliveryState::Posted,
                false => BoardDeliveryState::Queued,
            };
            self.state.apply_receipt(BoardDeliveryReceipt {
                event_id: event.event_id.clone(),
                member_id,
                state,
                updated_at: event.created_at.clone(),
            });
        }
        if tombstone {
            // Queued deliveries are cancelled. Parked waiters stay listed (as owed cancellations) until
            // the host tells their threads and closes them.
            self.state.pending_by_member.clear();
            self.sync_waiters.clear();
        }
        if let (Some(request), Some(hash)) = (client_request_id, payload_hash) {
            self.idempotency.insert(
                (principal_key.clone(), request.clone()),
                IdempotencyEntry {
                    payload_hash: hash.clone(),
                    unwoken: event
                        .to
                        .iter()
                        .filter(|id| self.state.muted_members.contains(*id))
                        .cloned()
                        .collect(),
                    event_id: event.event_id.clone(),
                    seq,
                    at_ms,
                },
            );
        }
        if event.system.is_none() {
            let author_is_owner =
                author_member.is_some() && author_member.as_ref() == self.owner_member.as_ref();
            let check = HopCheck {
                author: &event.author,
                author_is_owner,
                to: &event.to,
                root_event_id: &event.root_event_id,
                reply_to: None,
                now_ms: at_ms,
            };
            self.loop_guard.record(&check, event.hop);
            if event.broadcast {
                self.broadcast.record(at_ms);
            }
        }
        self.last_event_at = Some(event.created_at.clone());
    }

    pub(super) fn wakes_owner(&self, event: &BoardEvent, owner: &BoardMemberId) -> bool {
        let settled = self.wake_policy() == BoardEffectiveWakePolicy::BoardOnly
            && self.settled_owner_wake(event, owner);
        let policy_or_quiescence = self.wake_policy().wakes_owner(event, owner) || settled;
        event.system.is_none()
            && !matches!(&event.author, BoardPrincipal::Member { member_id } if member_id == owner)
            && (!self.state.muted_members.contains(owner) || crate::wake::fast_path(event))
            && (settled
                || event.channel.is_none()
                || event.to.contains(owner)
                || crate::wake::fast_path(event)
                || event.kind == BoardEventKind::Blocked
                || event.urgent
                || (event.broadcast
                    && self.state.members.get(owner).is_some_and(|m| {
                        event
                            .channel
                            .as_ref()
                            .is_some_and(|ch| m.channels.contains(ch))
                    })))
            && policy_or_quiescence
    }

    pub(super) fn mark_read(&mut self, member: &BoardMemberId, seq: u64) {
        let cursor = self.state.read_cursors.entry(member.clone()).or_default();
        if seq > *cursor {
            *cursor = seq;
            // Flush on close even if this was a read-only session.
            self.records_since_snapshot = self.records_since_snapshot.max(1);
        }
    }

    /// Write state.json (and drop idempotency entries older than the window).
    pub(super) fn write_snapshot(&mut self) -> BoardResult<()> {
        if self.read_only.is_some() {
            return Ok(());
        }
        self.prune_idempotency(self.last_at_ms);
        self.state.released_aliases.retain(|_, at| {
            self.last_at_ms.saturating_sub(*at) < crate::limits::IDEMPOTENCY_WINDOW_MS
        });
        // A board with a person resolution writes a snapshot older stores refuse (see the constant).
        let v = if (self.state.events.values()).any(|event| event.person_resolved.is_some()) {
            SNAPSHOT_PERSON_RESOLVED_VERSION
        } else {
            FORMAT_VERSION
        };
        let snapshot = Snapshot {
            v,
            journal_id: self.header.journal_id.clone(),
            epoch: self.header.epoch.clone(),
            applied_pos: self.next_pos - 1,
            applied_offset: self.end_offset,
            retained_from_seq: self.header.retained_from_seq,
            partition: self.partition(),
            wake: self.wake_policy(),
            owner_member: self.owner_member.clone(),
            state: std::mem::take(&mut self.state),
            plan: self.plan.clone(),
            thread_generations: self.thread_generations.clone(),
            idempotency: self
                .idempotency
                .iter()
                .map(|((principal, request), entry)| {
                    (principal.clone(), request.clone(), entry.clone())
                })
                .collect(),
            loop_guard: self.loop_guard.clone(),
            broadcast: self.broadcast.clone(),
            offsets: self.offsets.iter().map(|(s, o)| (*s, *o)).collect(),
            last_event_at: self.last_event_at.clone(),
            thread_wake: self.thread_wake.clone(),
        };
        let result = snapshot::write(&self.layout.snapshot, &snapshot);
        self.state = snapshot.state;
        result?;
        self.records_since_snapshot = 0;
        Ok(())
    }

    /// Writes the snapshot when something is not in it yet; false when that failed.
    pub(super) fn settle_snapshot(&mut self) -> bool {
        self.records_since_snapshot == 0 || self.write_snapshot().is_ok()
    }

    /// The wakes that tell every other thread parked on this board that the board is gone.
    pub(super) fn parked_elsewhere(&self) -> Vec<BoardWake> {
        let mut waiters: Vec<_> = self.state.waiters.values().collect();
        waiters.sort_by(|a, b| a.waiter_id.cmp(&b.waiter_id));
        (waiters.into_iter())
            .filter_map(|waiter| {
                let member = self.state.members.get(&waiter.member_id)?;
                (member.active && member.thread_key != self.owner)
                    .then(|| BoardWake::board_deleted(&self.board_id, waiter, &member.thread_key))
            })
            .collect()
    }

    /// Drop idempotency entries older than the window (their events may stay).
    fn prune_idempotency(&mut self, now_ms: u64) {
        self.idempotency.retain(|_, entry| {
            now_ms.saturating_sub(entry.at_ms) < crate::limits::IDEMPOTENCY_WINDOW_MS
        });
    }

    /// Make plan.json match the journal's plan (it is derived; a newer format refuses).
    fn sync_plan_file(&mut self) -> BoardResult<()> {
        if self.layout.plan.exists() {
            match snapshot::read::<PlanFile>(&self.layout.plan) {
                // The shared reader also accepts snapshot v2; plan.json itself is still only v1.
                Ok(file) if file.v > FORMAT_VERSION => {
                    self.read_only = Some(ReadOnlyReason::FutureFormat);
                    return Ok(());
                }
                Ok(file) if file.plan == self.plan => return Ok(()),
                Err(BoardError::ReadOnly(ReadOnlyReason::FutureFormat)) => {
                    self.read_only = Some(ReadOnlyReason::FutureFormat);
                    return Ok(());
                }
                _ => {}
            }
        }
        self.write_plan_file()
    }

    pub(super) fn write_plan_file(&self) -> BoardResult<()> {
        snapshot::write(
            &self.layout.plan,
            &PlanFile {
                v: FORMAT_VERSION,
                plan: self.plan.clone(),
            },
        )
    }

    /// Events with seq in [from, to] for which keep(event) holds, at most limit, in order. Served from the
    /// recent window when it covers from, else by seeking the sparse offset index.
    pub(super) fn events_between(
        &self,
        from: u64,
        to: u64,
        limit: usize,
        stats: &StatsCounters,
        keep: impl Fn(&BoardEvent) -> bool,
    ) -> BoardResult<Vec<BoardEvent>> {
        if from > to || limit == 0 {
            return Ok(Vec::new());
        }
        if let Some(front) = self.state.recent_events.front()
            && front.seq <= from
        {
            let start = (from - front.seq) as usize;
            let mut out = Vec::new();
            for event in self.state.recent_events.iter().skip(start) {
                if event.seq > to || out.len() >= limit {
                    break;
                }
                stats
                    .events_scanned_for_reads
                    .fetch_add(1, Ordering::Relaxed);
                if keep(event) {
                    out.push(event.clone());
                }
            }
            return Ok(out);
        }
        self.scan_journal(from, to, limit, stats, keep)
    }

    fn scan_journal(
        &self,
        from: u64,
        to: u64,
        limit: usize,
        stats: &StatsCounters,
        keep: impl Fn(&BoardEvent) -> bool,
    ) -> BoardResult<Vec<BoardEvent>> {
        let Some((_, offset)) = self.offsets.range(..=from).next_back() else {
            return Ok(Vec::new());
        };
        let mut reader = BufReader::new(File::open(&self.layout.journal)?);
        reader.seek(SeekFrom::Start(*offset))?;
        let mut out = Vec::new();
        let mut line = Vec::new();
        loop {
            line.clear();
            if reader.read_until(b'\n', &mut line)? == 0 || !line.ends_with(b"\n") {
                break;
            }
            stats
                .journal_records_decoded
                .fetch_add(1, Ordering::Relaxed);
            let Ok(record) = serde_json::from_slice::<Record>(&line) else {
                break;
            };
            let RecordBody::Event { seq, event, .. } = record.body else {
                continue;
            };
            if seq < from {
                continue;
            }
            if seq > to || out.len() >= limit {
                break;
            }
            stats
                .events_scanned_for_reads
                .fetch_add(1, Ordering::Relaxed);
            if keep(&event) {
                out.push(*event);
            }
        }
        Ok(out)
    }

    /// One event by seq.
    pub(super) fn event_at(
        &self,
        seq: u64,
        stats: &StatsCounters,
    ) -> BoardResult<Option<BoardEvent>> {
        Ok(self
            .events_between(seq, seq, 1, stats, |_| true)?
            .into_iter()
            .next())
    }

    pub(super) fn summary(&self) -> BoardSummary {
        BoardSummary {
            board_id: self.board_id.clone(),
            owner_thread_id: self.owner.clone(),
            epoch: self.header.epoch.clone(),
            high_water: self.state.high_water,
            retained_from_seq: self.header.retained_from_seq,
            active_member_count: u32::try_from(self.state.active_members.len()).unwrap_or(u32::MAX),
            plan_revision: self.plan.revision,
            channels_revision: self.state.channels_revision,
            last_event_at: self.last_event_at.clone(),
            tombstoned: self.state.tombstoned,
            read_only: self.read_only.is_some(),
        }
    }

    /// Rewrite the journal keeping events from retained_from_seq on (positions renumbered from 1), then
    /// commit the snapshot that names the new journal, then swap the files. Open() finishes or undoes an
    /// interrupted swap.
    pub(super) fn compact(
        &mut self,
        retained_from_seq: u64,
        stats: &StatsCounters,
    ) -> BoardResult<()> {
        let kept = self.scan_journal(
            retained_from_seq,
            self.state.high_water,
            usize::MAX,
            stats,
            |_| true,
        )?;
        let mut kept_bodies = Vec::with_capacity(kept.len());
        {
            // Keep each event's idempotency data so a replay after compaction still answers.
            let by_event: HashMap<_, _> = self
                .idempotency
                .iter()
                .map(|((principal, request), entry)| {
                    (entry.event_id.clone(), (principal, request, entry))
                })
                .collect();
            for event in kept {
                let (principal_key, client_request_id, payload_hash, at_ms) =
                    match by_event.get(&event.event_id) {
                        Some((principal, request, entry)) => (
                            (*principal).clone(),
                            Some((*request).clone()),
                            Some(entry.payload_hash.clone()),
                            entry.at_ms,
                        ),
                        None => ("system".to_owned(), None, None, 0),
                    };
                let auto_mute = event.kind == BoardEventKind::Done
                    && matches!(
                        &event.author,
                        BoardPrincipal::Member { member_id }
                            if Some(member_id) != self.owner_member.as_ref()
                                && self.state.done_members.contains(member_id)
                    );
                kept_bodies.push(RecordBody::Event {
                    seq: event.seq,
                    at_ms,
                    principal_key,
                    client_request_id,
                    payload_hash,
                    auto_mute,
                    event: Box::new(event),
                });
            }
        }
        let header = JournalHeader {
            journal_id: uuid::Uuid::new_v4().to_string(),
            base_pos: 1,
            retained_from_seq,
            ..self.header.clone()
        };
        let next_path = next_journal_path(&self.layout);
        let written = (|| -> BoardResult<(u64, u64, BTreeMap<u64, u64>)> {
            let mut next = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(true)
                .open(&next_path)?;
            let mut end = journal::append(&mut next, &header)?;
            let mut offsets = BTreeMap::new();
            let mut next_pos = 1;
            for body in kept_bodies {
                if let RecordBody::Event { seq, .. } = &body
                    && (*seq == retained_from_seq || seq % OFFSET_STRIDE == 1)
                {
                    offsets.insert(*seq, end);
                }
                let record = Record {
                    v: FORMAT_VERSION,
                    pos: next_pos,
                    alias_at_ms: None,
                    body,
                };
                end = journal::append(&mut next, &record)?;
                next_pos += 1;
            }
            Ok((end, next_pos, offsets))
        })();
        let (end, next_pos, offsets) = match written {
            Ok(written) => written,
            Err(error) => {
                let _ = fs::remove_file(&next_path);
                return Err(error);
            }
        };
        // Commit point: the snapshot that names the new journal. Until it is written nothing in memory
        // changes; after it, the old descriptor must never be written again.
        let previous = (
            std::mem::replace(&mut self.header, header),
            std::mem::replace(&mut self.offsets, offsets),
            std::mem::replace(&mut self.end_offset, end),
            std::mem::replace(&mut self.next_pos, next_pos),
        );
        if let Err(error) = self.write_snapshot() {
            // The snapshot may have become visible before the error (a failed directory sync after its
            // rename). Decide from what is on disk, as open() would.
            let visible =
                snapshot::read::<Snapshot>(&self.layout.snapshot).map(|snap| snap.journal_id);
            match visible {
                Ok(id) if id == self.header.journal_id => {}
                Ok(id) if id == previous.0.journal_id => {
                    (self.header, self.offsets, self.end_offset, self.next_pos) = previous;
                    let _ = fs::remove_file(&next_path);
                    return Err(error);
                }
                _ => {
                    self.journal = None;
                    self.read_only = Some(ReadOnlyReason::InterruptedSwap);
                    return Err(error);
                }
            }
        }
        self.journal = None;
        if let Err(error) = fs::rename(&next_path, &self.layout.journal) {
            self.read_only = Some(ReadOnlyReason::InterruptedSwap);
            return Err(error.into());
        }
        match OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.layout.journal)
        {
            Ok(file) => self.journal = Some(file),
            Err(error) => {
                self.read_only = Some(ReadOnlyReason::InterruptedSwap);
                return Err(error.into());
            }
        }
        let synced = journal::sync_dir(&self.layout.dir);
        while self
            .state
            .recent_events
            .front()
            .is_some_and(|event| event.seq < retained_from_seq)
        {
            self.state.recent_events.pop_front();
        }
        synced
    }
}

impl Drop for BoardHandle {
    fn drop(&mut self) {
        if self.records_since_snapshot > 0 {
            let _ = self.write_snapshot();
        }
    }
}

fn header_id(path: &std::path::Path) -> Option<String> {
    let mut line = Vec::new();
    BufReader::new(File::open(path).ok()?)
        .read_until(b'\n', &mut line)
        .ok()?;
    let header: JournalHeader = serde_json::from_slice(&line).ok()?;
    Some(header.journal_id)
}
