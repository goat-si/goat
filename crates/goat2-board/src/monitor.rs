//! Deterministic host-native 0-token board stall monitor (clean-room port of swarm_monitor).
//!
//! Pure logic: inspects a board's committed state plus live member run status, detects global
//! quiescence stalls across the 5 stall classes without invoking an LLM, caps alerts at 3 per
//! unchanged stall signature, auto-sleeps (dormant) on inactivity or cap exhaustion, and
//! auto-resumes on any new board post.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use goat2_contracts::{
    BoardEvent, BoardEventId, BoardEventKind, BoardId, BoardMemberId, BoardPrincipal,
    BoardStallClass, BoardStallStatus, ThreadId,
};
use serde::{Deserialize, Serialize};

use crate::wake::BoardWake;

/// Default grace period before emitting the first stall alert for an unchanged stall (30 s).
pub const DEFAULT_STALL_GRACE_MS: u64 = 30_000;
/// Default interval between repeated alerts for the same stall signature (120 s).
pub const DEFAULT_STALL_ALERT_INTERVAL_MS: u64 = 120_000;
/// Maximum alerts emitted per unchanged stall signature before entering dormancy.
pub const DEFAULT_STALL_MAX_ALERTS: u32 = 3;
/// Default inactivity window after which the monitor becomes dormant until a new post (30 min).
pub const DEFAULT_STALL_DORMANT_AFTER_MS: u64 = 30 * 60 * 1000;
/// Sleep wakeup jump threshold (`> 60 s`) that resets awake stall timers while preserving true
/// last-activity wall time.
pub const STALL_SLEEP_WAKEUP_JUMP_MS: u64 = 60_000;

/// Tunable parameters for [BoardStallTracker].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StallMonitorConfig {
    pub grace_ms: u64,
    pub alert_interval_ms: u64,
    pub max_alerts_per_signature: u32,
    pub dormant_after_ms: u64,
}

impl Default for StallMonitorConfig {
    fn default() -> Self {
        Self {
            grace_ms: DEFAULT_STALL_GRACE_MS,
            alert_interval_ms: DEFAULT_STALL_ALERT_INTERVAL_MS,
            max_alerts_per_signature: DEFAULT_STALL_MAX_ALERTS,
            dormant_after_ms: DEFAULT_STALL_DORMANT_AFTER_MS,
        }
    }
}

/// Live + persisted status of one board member for stall evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StallMemberInfo {
    pub member_id: BoardMemberId,
    pub thread_key: ThreadId,
    pub alias: Option<String>,
    pub is_owner: bool,
    pub active: bool,
    /// True when the member's thread currently has an active running turn on the host.
    pub working: bool,
    /// True when input (such as an earlier alert's wake) waits in the thread's queue for a turn.
    pub queued: bool,
    pub done: bool,
    pub muted: bool,
    /// True when the member's queue is held by Stop, UsageLimit, or a blocking human request.
    pub held: bool,
    /// True when the member thread lives on a remote peer (this host lacks its live run state
    /// and cannot deliver a local `Msg::BoardWake`).
    pub remote: bool,
    pub joined_at_seq: u64,
    pub last_read_seq: u64,
    pub last_post_seq: Option<u64>,
    pub has_parked_waiter: bool,
}

/// Self-contained snapshot of one board evaluated by [diagnose_stall].
#[derive(Debug, Clone)]
pub struct StallSnapshot {
    pub board_id: BoardId,
    pub high_water: u64,
    pub tombstoned: bool,
    pub owner_member_id: Option<BoardMemberId>,
    pub members: Vec<StallMemberInfo>,
    pub recent_events: Vec<BoardEvent>,
    pub plan_outcome_ids: Vec<String>,
    /// Resolved receipts indexed by event ID (including person resolutions mapped to the owner).
    pub resolved_by_event: HashMap<BoardEventId, HashSet<BoardMemberId>>,
}

/// Deterministic diagnosis produced by [diagnose_stall].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StallDiagnosis {
    pub stalled: bool,
    pub class: Option<BoardStallClass>,
    pub target_member_id: Option<BoardMemberId>,
    pub target_thread_key: Option<ThreadId>,
    pub target_alias: Option<String>,
    pub event_seq: Option<u64>,
    pub event_id: Option<BoardEventId>,
    pub reason: Option<String>,
    pub signature: Option<String>,
}

impl StallDiagnosis {
    pub fn healthy() -> Self {
        Self {
            stalled: false,
            class: None,
            target_member_id: None,
            target_thread_key: None,
            target_alias: None,
            event_seq: None,
            event_id: None,
            reason: None,
            signature: None,
        }
    }

    pub fn to_wire(&self, alerts_sent: u32, dormant: bool) -> BoardStallStatus {
        BoardStallStatus {
            stalled: self.stalled,
            class: self.class,
            target_member_id: self.target_member_id.clone(),
            target_alias: self.target_alias.clone(),
            event_seq: self.event_seq,
            event_id: self.event_id.clone(),
            reason: self.reason.clone(),
            alerts_sent,
            dormant,
        }
    }
}

fn kind_label(kind: &BoardEventKind) -> &'static str {
    match kind {
        BoardEventKind::Instruction => "instruction",
        BoardEventKind::Ask => "ask",
        BoardEventKind::Answer => "answer",
        BoardEventKind::Progress => "progress",
        BoardEventKind::Done => "done",
        BoardEventKind::Blocked => "blocked",
        BoardEventKind::Emergency => "emergency",
        BoardEventKind::DecisionRef => "decision_ref",
        BoardEventKind::System => "system",
        BoardEventKind::Unknown(_) => "event",
    }
}

fn member_label(member: &StallMemberInfo) -> String {
    member
        .alias
        .as_deref()
        .map(|a| format!("@{a}"))
        .unwrap_or_else(|| member.member_id.as_str().to_owned())
}

fn make_stalled(
    class: BoardStallClass,
    target: &StallMemberInfo,
    event_seq: u64,
    event_id: Option<BoardEventId>,
    reason: String,
    high_water: u64,
) -> StallDiagnosis {
    let class_tag = match class {
        BoardStallClass::UnaddressedResult => "unaddressed_result",
        BoardStallClass::OwnerUnreadActionable => "owner_unread_actionable",
        BoardStallClass::UnansweredAddressed => "unanswered_addressed",
        BoardStallClass::MutualWaitDeadlock => "mutual_wait_deadlock",
    };
    let signature = format!(
        "{class_tag}:{}:#{event_seq}@hw{high_water}",
        target.member_id.as_str()
    );
    StallDiagnosis {
        stalled: true,
        class: Some(class),
        target_member_id: Some(target.member_id.clone()),
        target_thread_key: Some(target.thread_key.clone()),
        target_alias: target.alias.clone(),
        event_seq: Some(event_seq),
        event_id,
        reason: Some(reason),
        signature: Some(signature),
    }
}

fn is_author(event: &BoardEvent, member_id: &BoardMemberId) -> bool {
    matches!(&event.author, BoardPrincipal::Member { member_id: id } if id == member_id)
}

fn is_resolved(
    snapshot: &StallSnapshot,
    event_id: &BoardEventId,
    member_id: &BoardMemberId,
) -> bool {
    snapshot
        .resolved_by_event
        .get(event_id)
        .is_some_and(|members| members.contains(member_id))
}

/// Deterministically diagnoses whether a quiescent board is stalled and identifies the single
/// member who can unstick it, citing the responsible `#seq` without ever including event text.
pub fn diagnose_stall(snapshot: &StallSnapshot) -> StallDiagnosis {
    if snapshot.tombstoned || snapshot.high_water == 0 || snapshot.members.is_empty() {
        return StallDiagnosis::healthy();
    }
    // Never flag a stall while any active member (owner or worker) is actively running a turn.
    if snapshot.members.iter().any(|m| m.active && m.working) {
        return StallDiagnosis::healthy();
    }

    let active_members: Vec<&StallMemberInfo> =
        snapshot.members.iter().filter(|m| m.active).collect();
    if active_members.is_empty() {
        return StallDiagnosis::healthy();
    }

    let owner = snapshot
        .owner_member_id
        .as_ref()
        .and_then(|id| active_members.iter().copied().find(|m| &m.member_id == id))
        .or_else(|| active_members.iter().copied().find(|m| m.is_owner));

    // Class (b): Owner went idle with unread actionable posts (emergency, blocked, urgent,
    // or explicitly owner-addressed ask/done/instruction).
    if let Some(owner) = owner
        && !owner.held
    {
        for event in snapshot.recent_events.iter().rev() {
            if event.seq <= owner.last_read_seq {
                break;
            }
            if event.system.is_some()
                || is_author(event, &owner.member_id)
                || is_resolved(snapshot, &event.event_id, &owner.member_id)
            {
                continue;
            }
            let direct = event.to.contains(&owner.member_id);
            let emergency = event.kind == BoardEventKind::Emergency;
            if owner.muted && !emergency {
                continue;
            }
            let actionable = emergency
                || event.kind == BoardEventKind::Blocked
                || event.urgent
                || (direct
                    && matches!(
                        event.kind,
                        BoardEventKind::Ask | BoardEventKind::Done | BoardEventKind::Instruction
                    ));
            if actionable {
                let reason = format!(
                    "owner idle with unread actionable {} #{} (read_seq {})",
                    kind_label(&event.kind),
                    event.seq,
                    owner.last_read_seq
                );
                return make_stalled(
                    BoardStallClass::OwnerUnreadActionable,
                    owner,
                    event.seq,
                    Some(event.event_id.clone()),
                    reason,
                    snapshot.high_water,
                );
            }
        }

        // Class (a): Unaddressed result (`done`/`blocked`/`ask`) posted after owner `last_read_seq`.
        if !owner.muted {
            for event in snapshot.recent_events.iter().rev() {
                if event.seq <= owner.last_read_seq {
                    break;
                }
                if event.system.is_some()
                    || is_author(event, &owner.member_id)
                    || is_resolved(snapshot, &event.event_id, &owner.member_id)
                {
                    continue;
                }
                if event.to.is_empty()
                    && !event.broadcast
                    && matches!(
                        event.kind,
                        BoardEventKind::Done | BoardEventKind::Blocked | BoardEventKind::Ask
                    )
                {
                    let reason = format!(
                        "unaddressed {} #{} posted after owner read_seq {}",
                        kind_label(&event.kind),
                        event.seq,
                        owner.last_read_seq
                    );
                    return make_stalled(
                        BoardStallClass::UnaddressedResult,
                        owner,
                        event.seq,
                        Some(event.event_id.clone()),
                        reason,
                        snapshot.high_water,
                    );
                }
            }
        }
    }

    // Index explicit `answer` replies by `(parent_event_id, answering_member_id) -> max reply seq`.
    let mut answered_max_seq: HashMap<(&BoardEventId, &BoardMemberId), u64> = HashMap::new();
    for reply in &snapshot.recent_events {
        if reply.system.is_some() || reply.kind != BoardEventKind::Answer {
            continue;
        }
        let Some(parent_id) = reply.reply_to.as_ref() else {
            continue;
        };
        let responder = match &reply.author {
            BoardPrincipal::Member { member_id } => Some(member_id),
            BoardPrincipal::Person => owner.map(|o| &o.member_id),
            BoardPrincipal::System => None,
        };
        if let Some(member_id) = responder {
            let entry = answered_max_seq.entry((parent_id, member_id)).or_insert(0);
            *entry = (*entry).max(reply.seq);
        }
    }

    // Class (c): Unanswered addressed `@member` instruction/ask where target has neither posted at
    // or after `event.seq`, nor answered with `replyTo == event.event_id`, nor resolved the event.
    for event in snapshot.recent_events.iter().rev() {
        if event.system.is_some()
            || !matches!(
                event.kind,
                BoardEventKind::Instruction | BoardEventKind::Ask
            )
        {
            continue;
        }
        let mut candidate_ids: Vec<&BoardMemberId> = if !event.to.is_empty() {
            event.to.iter().collect()
        } else if event.broadcast {
            active_members.iter().map(|m| &m.member_id).collect()
        } else {
            continue;
        };
        candidate_ids.sort();
        candidate_ids.dedup();
        for target_id in candidate_ids {
            if is_author(event, target_id) {
                continue;
            }
            let Some(member) = active_members
                .iter()
                .copied()
                .find(|m| &m.member_id == target_id)
            else {
                continue;
            };
            if member.done || member.muted || member.held || member.remote {
                continue;
            }
            if event.seq < member.joined_at_seq {
                continue;
            }
            let last_post = member.last_post_seq.unwrap_or(0);
            if last_post >= event.seq
                || answered_max_seq
                    .get(&(&event.event_id, target_id))
                    .is_some_and(|&reply_seq| reply_seq > event.seq)
                || is_resolved(snapshot, &event.event_id, target_id)
            {
                continue;
            }
            let reason = format!(
                "{} idle with unanswered {} #{} (last_post_seq {})",
                member_label(member),
                kind_label(&event.kind),
                event.seq,
                last_post
            );
            return make_stalled(
                BoardStallClass::UnansweredAddressed,
                member,
                event.seq,
                Some(event.event_id.clone()),
                reason,
                snapshot.high_water,
            );
        }
    }

    // Class (d): Mutual-wait / idle deadlock with parked waiters or pending outcomes.
    // Suppress when any active non-done member is explicitly held (Stop / UsageLimit / approval)
    // or running remotely without local run-state visibility.
    let any_paused_or_remote = active_members
        .iter()
        .any(|m| !m.done && (m.held || m.remote));
    if any_paused_or_remote {
        return StallDiagnosis::healthy();
    }

    let latest_non_system = snapshot
        .recent_events
        .iter()
        .rev()
        .find(|e| e.system.is_none());
    let Some(latest_event) = latest_non_system else {
        return StallDiagnosis::healthy();
    };

    let parked_waiters = active_members
        .iter()
        .filter(|m| !m.held && m.has_parked_waiter)
        .count();
    let non_owner_waiting = active_members
        .iter()
        .any(|m| !m.is_owner && !m.done && !m.muted && !m.held);

    let unstick_target = owner
        .filter(|o| !o.held && !o.muted && !o.remote)
        .or_else(|| {
            active_members
                .iter()
                .copied()
                .filter(|m| !m.held && !m.muted && !m.done && !m.remote)
                .min_by(|a, b| {
                    a.last_post_seq
                        .unwrap_or(0)
                        .cmp(&b.last_post_seq.unwrap_or(0))
                        .then_with(|| a.member_id.cmp(&b.member_id))
                })
        });

    if (parked_waiters >= 2 || (parked_waiters >= 1 && non_owner_waiting))
        && let Some(target) = unstick_target
    {
        let reason = format!(
            "mutual wait deadlock with {} parked waiter(s) at #{}",
            parked_waiters, latest_event.seq
        );
        return make_stalled(
            BoardStallClass::MutualWaitDeadlock,
            target,
            latest_event.seq,
            Some(latest_event.event_id.clone()),
            reason,
            snapshot.high_water,
        );
    }

    if !snapshot.plan_outcome_ids.is_empty() && (non_owner_waiting || parked_waiters >= 1) {
        let done_outcomes: HashSet<&str> = snapshot
            .recent_events
            .iter()
            .filter(|e| e.kind == BoardEventKind::Done)
            .filter_map(|e| e.outcome_id.as_deref())
            .collect();
        let pending_count = snapshot
            .plan_outcome_ids
            .iter()
            .filter(|id| !done_outcomes.contains(id.as_str()))
            .count();
        if pending_count > 0
            && let Some(target) = unstick_target
        {
            let reason = format!(
                "board idle with {} pending outcome(s) at #{}",
                pending_count, latest_event.seq
            );
            return make_stalled(
                BoardStallClass::MutualWaitDeadlock,
                target,
                latest_event.seq,
                Some(latest_event.event_id.clone()),
                reason,
                snapshot.high_water,
            );
        }
    }

    StallDiagnosis::healthy()
}

/// Outcome of one [BoardStallTracker::evaluate] tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StallDecision {
    Healthy(StallDiagnosis),
    /// Stalled, but within grace/backoff window (not yet ready to emit an alert).
    Pending {
        diagnosis: StallDiagnosis,
        alerts_sent: u32,
    },
    /// Emit one targeted `#seq`-citing wake to the single member who can unstick the board.
    EmitWake {
        wake: Box<BoardWake>,
        diagnosis: StallDiagnosis,
        alerts_sent: u32,
    },
    /// Alert cap reached (3 alerts sent for unchanged stall signature); now dormant.
    Capped {
        diagnosis: StallDiagnosis,
        alerts_sent: u32,
    },
    /// Monitor is dormant due to inactivity or exhausted cap until any new board post arrives.
    Dormant {
        diagnosis: StallDiagnosis,
        alerts_sent: u32,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct BoardMonitorEntry {
    last_seen_high_water: u64,
    last_activity_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    active_signature: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_detected_ms: Option<u64>,
    alerts_sent: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_alert_ms: Option<u64>,
    dormant: bool,
    #[serde(skip)]
    last_sample_wall_ms: Option<u64>,
    #[serde(skip)]
    last_sample_awake_ms: Option<u64>,
    #[serde(skip)]
    awake_anchor_ms: Option<u64>,
}

impl BoardMonitorEntry {
    fn persisted_key(&self) -> (u64, Option<&str>, u32, Option<u64>, bool) {
        (
            self.last_seen_high_water,
            self.active_signature.as_deref(),
            self.alerts_sent,
            self.last_alert_ms,
            self.dormant,
        )
    }

    fn is_nontrivial(&self) -> bool {
        self.alerts_sent > 0 || self.dormant
    }
}

/// Per-host deterministic stall tracker enforcing class (e): 3-alert cap per unchanged stall
/// signature, auto-dormancy after inactivity or cap exhaustion, and auto-resume on any new post.
/// When configured with `threads_root`, per-board alert counts and dormancy persist atomically in
/// `<threads_root>/<owner>/board/stall-monitor.json` so host restarts never re-arm exhausted or
/// dormant alerts.
#[derive(Debug, Default)]
pub struct BoardStallTracker {
    config: StallMonitorConfig,
    boards: HashMap<BoardId, BoardMonitorEntry>,
    threads_root: Option<PathBuf>,
}

impl BoardStallTracker {
    pub fn new(config: StallMonitorConfig) -> Self {
        Self {
            config,
            boards: HashMap::new(),
            threads_root: None,
        }
    }

    /// Creates a stall tracker backed by per-board `stall-monitor.json` files under `threads_root`.
    /// Touches nothing on disk until a board is inspected or updated.
    pub fn with_threads_root(threads_root: PathBuf) -> Self {
        Self::open(threads_root, StallMonitorConfig::default())
    }

    /// Creates a stall tracker with explicit config and per-board persistence under `threads_root`.
    pub fn open(threads_root: PathBuf, config: StallMonitorConfig) -> Self {
        Self {
            config,
            boards: HashMap::new(),
            threads_root: Some(threads_root),
        }
    }

    pub fn config(&self) -> StallMonitorConfig {
        self.config
    }

    pub fn set_config(&mut self, config: StallMonitorConfig) {
        self.config = config;
    }

    fn read_entry_from_disk(&self, board_id: &BoardId) -> Option<BoardMonitorEntry> {
        let root = self.threads_root.as_ref()?;
        let layout = crate::store::layout::BoardLayout::for_board(root, board_id).ok()?;
        let bytes = std::fs::read(&layout.stall_monitor).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn load_entry(&mut self, board_id: &BoardId) {
        if self.boards.contains_key(board_id) {
            return;
        }
        if let Some(entry) = self.read_entry_from_disk(board_id) {
            self.boards.insert(board_id.clone(), entry);
        }
    }

    fn persist_entry(&self, board_id: &BoardId) {
        let Some(root) = self.threads_root.as_ref() else {
            return;
        };
        let Ok(layout) = crate::store::layout::BoardLayout::for_board(root, board_id) else {
            return;
        };
        if !layout.dir.is_dir() {
            return;
        }
        match self.boards.get(board_id) {
            Some(entry) if entry.is_nontrivial() => {
                if let Ok(bytes) = serde_json::to_vec(entry) {
                    let _ = crate::store::journal::atomic_write(&layout.stall_monitor, &bytes);
                }
            }
            _ => {
                if layout.stall_monitor.exists() {
                    let _ = std::fs::remove_file(&layout.stall_monitor);
                }
            }
        }
    }

    /// Auto-resumes the board's monitor on any new board post (`high_water` advance).
    pub fn on_board_post(&mut self, board_id: &BoardId, high_water: u64, now_ms: u64) {
        self.load_entry(board_id);
        let mut should_clear_persisted = false;
        self.boards
            .entry(board_id.clone())
            .and_modify(|entry| {
                if high_water > entry.last_seen_high_water {
                    should_clear_persisted = entry.is_nontrivial();
                    entry.last_seen_high_water = high_water;
                    entry.last_activity_ms = now_ms;
                    entry.active_signature = None;
                    entry.first_detected_ms = None;
                    entry.alerts_sent = 0;
                    entry.last_alert_ms = None;
                    entry.dormant = false;
                }
            })
            .or_insert(BoardMonitorEntry {
                last_seen_high_water: high_water,
                last_activity_ms: now_ms,
                ..BoardMonitorEntry::default()
            });
        if should_clear_persisted {
            self.persist_entry(board_id);
        }
    }

    /// Removes a tombstoned board from active tracking.
    pub fn on_board_tombstoned(&mut self, board_id: &BoardId) {
        self.boards.remove(board_id);
        self.persist_entry(board_id);
    }

    /// Active (non-dormant) board IDs the host watchdog should inspect.
    pub fn active_boards(&self) -> Vec<BoardId> {
        let mut ids: Vec<BoardId> = self
            .boards
            .iter()
            .filter(|(_, entry)| !entry.dormant)
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort();
        ids
    }

    /// Read-only `(alerts_sent, dormant)` state for `board status` reporting.
    pub fn state_for(&self, board_id: &BoardId) -> (u32, bool) {
        if let Some(entry) = self.boards.get(board_id) {
            return (entry.alerts_sent, entry.dormant);
        }
        self.read_entry_from_disk(board_id)
            .map(|e| (e.alerts_sent, e.dormant))
            .unwrap_or((0, false))
    }

    /// Read-only `(alerts_sent, dormant)` state aware of the board's current `high_water`:
    /// if a newer event has committed beyond the tracked watermark, the tracker will reset on the
    /// next tick so the effective state is `(0, false)`.
    pub fn state_for_high_water(&self, board_id: &BoardId, high_water: u64) -> (u32, bool) {
        let check = |entry: &BoardMonitorEntry| {
            if high_water > entry.last_seen_high_water {
                (0, false)
            } else {
                (entry.alerts_sent, entry.dormant)
            }
        };
        if let Some(entry) = self.boards.get(board_id) {
            return check(entry);
        }
        self.read_entry_from_disk(board_id)
            .map(|e| check(&e))
            .unwrap_or((0, false))
    }

    /// Evaluates one board snapshot using separate wall-clock (`now_wall_ms`) and awake-time
    /// (`now_awake_ms`) readings. If wall time jumped ahead of awake time by `> 60s` (system
    /// sleep/wakeup), resets the stall/dormancy elapsed timers while keeping `last_activity_ms`
    /// at the true wall-clock last-activity timestamp.
    pub fn evaluate_awake(
        &mut self,
        snapshot: &StallSnapshot,
        now_wall_ms: u64,
        now_awake_ms: u64,
    ) -> StallDecision {
        self.load_entry(&snapshot.board_id);
        let entry = self
            .boards
            .entry(snapshot.board_id.clone())
            .or_insert(BoardMonitorEntry {
                last_seen_high_water: snapshot.high_water,
                last_activity_ms: now_wall_ms,
                last_sample_wall_ms: Some(now_wall_ms),
                last_sample_awake_ms: Some(now_awake_ms),
                awake_anchor_ms: Some(now_awake_ms),
                ..BoardMonitorEntry::default()
            });
        let sleep_gap = entry
            .last_sample_wall_ms
            .zip(entry.last_sample_awake_ms)
            .map(|(pw, pa)| {
                now_wall_ms
                    .saturating_sub(pw)
                    .saturating_sub(now_awake_ms.saturating_sub(pa))
            })
            .unwrap_or(0);
        entry.last_sample_wall_ms = Some(now_wall_ms);
        entry.last_sample_awake_ms = Some(now_awake_ms);
        if sleep_gap > STALL_SLEEP_WAKEUP_JUMP_MS {
            entry.awake_anchor_ms = Some(now_awake_ms);
            entry.active_signature = None;
            entry.first_detected_ms = None;
            entry.last_alert_ms = None;
        }
        let anchor = *entry.awake_anchor_ms.get_or_insert_with(|| {
            now_awake_ms.saturating_sub(now_wall_ms.saturating_sub(entry.last_activity_ms))
        });
        let awake_elapsed = now_awake_ms.saturating_sub(anchor);
        let synthetic_now = entry.last_activity_ms.saturating_add(awake_elapsed);
        let true_last_activity = entry.last_activity_ms;
        let prev_high_water = entry.last_seen_high_water;
        let new_post = snapshot.high_water > prev_high_water;
        let any_working = snapshot.members.iter().any(|m| m.active && m.working);
        let decision = self.evaluate(snapshot, synthetic_now);
        let mut persist = false;
        if let Some(updated) = self.boards.get_mut(&snapshot.board_id) {
            let next_activity = if new_post || any_working {
                updated.awake_anchor_ms = Some(now_awake_ms);
                now_wall_ms
            } else {
                true_last_activity
            };
            if updated.last_activity_ms != next_activity {
                updated.last_activity_ms = next_activity;
                persist = updated.is_nontrivial();
            }
        }
        if persist {
            self.persist_entry(&snapshot.board_id);
        }
        decision
    }

    /// True last-activity wall timestamp tracked for `board_id`, if any.
    pub fn last_activity_ms_for(&self, board_id: &BoardId) -> Option<u64> {
        self.boards.get(board_id).map(|e| e.last_activity_ms)
    }

    /// Evaluates one board snapshot at `now_ms`, advancing state and emitting at most one wake.
    pub fn evaluate(&mut self, snapshot: &StallSnapshot, now_ms: u64) -> StallDecision {
        self.load_entry(&snapshot.board_id);
        let prev = self.boards.get(&snapshot.board_id).cloned();
        let decision = self.evaluate_inner(snapshot, now_ms);
        let curr = self.boards.get(&snapshot.board_id);
        let needs_persist = match (prev.as_ref(), curr) {
            (Some(p), Some(c)) => {
                (c.is_nontrivial() && p.persisted_key() != c.persisted_key())
                    || (p.is_nontrivial() && !c.is_nontrivial())
            }
            (None, Some(c)) => c.is_nontrivial(),
            _ => false,
        };
        if needs_persist {
            self.persist_entry(&snapshot.board_id);
        }
        decision
    }

    fn evaluate_inner(&mut self, snapshot: &StallSnapshot, now_ms: u64) -> StallDecision {
        let entry = self
            .boards
            .entry(snapshot.board_id.clone())
            .or_insert(BoardMonitorEntry {
                last_seen_high_water: snapshot.high_water,
                last_activity_ms: now_ms,
                ..BoardMonitorEntry::default()
            });

        // Any new board post resumes a dormant monitor and resets stall counters.
        if snapshot.high_water > entry.last_seen_high_water {
            entry.last_seen_high_water = snapshot.high_water;
            entry.last_activity_ms = now_ms;
            entry.active_signature = None;
            entry.first_detected_ms = None;
            entry.alerts_sent = 0;
            entry.last_alert_ms = None;
            entry.dormant = false;
        }

        // Active work is in progress: refresh activity so long turns never trip dormancy, and
        // preserve `active_signature`/`alerts_sent` so a woken member that runs a turn and goes
        // idle again without posting advances cleanly 1 -> 2 -> 3 -> Capped without replaying
        // earlier deduplicated request IDs.
        if snapshot.members.iter().any(|m| m.active && m.working) {
            entry.last_activity_ms = now_ms;
            return StallDecision::Healthy(StallDiagnosis::healthy());
        }

        let diagnosis = diagnose_stall(snapshot);

        if entry.dormant {
            return StallDecision::Dormant {
                diagnosis,
                alerts_sent: entry.alerts_sent,
            };
        }

        if now_ms.saturating_sub(entry.last_activity_ms) >= self.config.dormant_after_ms {
            entry.dormant = true;
            return StallDecision::Dormant {
                diagnosis,
                alerts_sent: entry.alerts_sent,
            };
        }

        if !diagnosis.stalled {
            entry.active_signature = None;
            entry.first_detected_ms = None;
            entry.alerts_sent = 0;
            entry.last_alert_ms = None;
            return StallDecision::Healthy(diagnosis);
        }

        if entry.active_signature != diagnosis.signature {
            entry.active_signature = diagnosis.signature.clone();
            entry.first_detected_ms = Some(now_ms);
            entry.alerts_sent = 0;
            entry.last_alert_ms = None;
        }

        // Input queued for the target starts a turn that can still answer: no alert is spent and the
        // cap is not reached before that turn has ended.
        let target = diagnosis.target_thread_key.as_ref();
        if (snapshot.members.iter()).any(|m| m.queued && Some(&m.thread_key) == target) {
            return StallDecision::Pending {
                diagnosis,
                alerts_sent: entry.alerts_sent,
            };
        }

        if entry.alerts_sent >= self.config.max_alerts_per_signature {
            entry.dormant = true;
            return StallDecision::Capped {
                diagnosis,
                alerts_sent: entry.alerts_sent,
            };
        }

        let ready = if entry.alerts_sent == 0 {
            let since = entry.first_detected_ms.unwrap_or(now_ms);
            now_ms.saturating_sub(since) >= self.config.grace_ms
        } else {
            let since = entry.last_alert_ms.unwrap_or(now_ms);
            now_ms.saturating_sub(since) >= self.config.alert_interval_ms
        };

        if !ready {
            return StallDecision::Pending {
                diagnosis,
                alerts_sent: entry.alerts_sent,
            };
        }

        let (Some(target_thread), Some(event_seq), Some(reason), Some(signature)) = (
            diagnosis.target_thread_key.as_ref(),
            diagnosis.event_seq,
            diagnosis.reason.as_deref(),
            diagnosis.signature.as_deref(),
        ) else {
            return StallDecision::Healthy(StallDiagnosis::healthy());
        };

        entry.alerts_sent += 1;
        entry.last_alert_ms = Some(now_ms);
        let wake = BoardWake::stall_alert(
            &snapshot.board_id,
            target_thread,
            event_seq,
            reason,
            signature,
            entry.alerts_sent,
            diagnosis.event_id.as_ref(),
        );
        StallDecision::EmitWake {
            wake: Box::new(wake),
            diagnosis,
            alerts_sent: entry.alerts_sent,
        }
    }
}

#[cfg(test)]
#[path = "monitor_tests.rs"]
mod tests;
