//! Deterministic host-native 0-token board stall monitor (clean-room port of swarm_monitor).
//!
//! Pure logic: inspects a board's committed state plus live member run status, detects global
//! quiescence stalls across the 5 stall classes without invoking an LLM, caps alerts at 3 per
//! unchanged stall signature, auto-sleeps (dormant) on inactivity or cap exhaustion, and
//! auto-resumes on any new board post.

use std::collections::{HashMap, HashSet};

use goat2_contracts::{
    BoardEvent, BoardEventId, BoardEventKind, BoardId, BoardMemberId, BoardPrincipal,
    BoardStallClass, BoardStallStatus, ThreadId,
};

use crate::wake::BoardWake;

/// Default grace period before emitting the first stall alert for an unchanged stall (30 s).
pub const DEFAULT_STALL_GRACE_MS: u64 = 30_000;
/// Default interval between repeated alerts for the same stall signature (120 s).
pub const DEFAULT_STALL_ALERT_INTERVAL_MS: u64 = 120_000;
/// Maximum alerts emitted per unchanged stall signature before entering dormancy.
pub const DEFAULT_STALL_MAX_ALERTS: u32 = 3;
/// Default inactivity window after which the monitor becomes dormant until a new post (30 min).
pub const DEFAULT_STALL_DORMANT_AFTER_MS: u64 = 30 * 60 * 1000;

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
            if event.system.is_some() || is_author(event, &owner.member_id) {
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
                if event.system.is_some() || is_author(event, &owner.member_id) {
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

    // Class (c): Unanswered addressed `@member` instruction/ask where target `last_post_seq < event.seq`.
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
            if last_post < event.seq {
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

#[derive(Debug, Clone)]
struct BoardMonitorEntry {
    last_seen_high_water: u64,
    last_activity_ms: u64,
    active_signature: Option<String>,
    first_detected_ms: Option<u64>,
    alerts_sent: u32,
    last_alert_ms: Option<u64>,
    dormant: bool,
}

/// Per-host deterministic stall tracker enforcing class (e): 3-alert cap per unchanged stall
/// signature, auto-dormancy after inactivity or cap exhaustion, and auto-resume on any new post.
#[derive(Debug, Default)]
pub struct BoardStallTracker {
    config: StallMonitorConfig,
    boards: HashMap<BoardId, BoardMonitorEntry>,
}

impl BoardStallTracker {
    pub fn new(config: StallMonitorConfig) -> Self {
        Self {
            config,
            boards: HashMap::new(),
        }
    }

    pub fn config(&self) -> StallMonitorConfig {
        self.config
    }

    pub fn set_config(&mut self, config: StallMonitorConfig) {
        self.config = config;
    }

    /// Auto-resumes the board's monitor on any new board post (`high_water` advance).
    pub fn on_board_post(&mut self, board_id: &BoardId, high_water: u64, now_ms: u64) {
        self.boards
            .entry(board_id.clone())
            .and_modify(|entry| {
                if high_water > entry.last_seen_high_water {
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
                active_signature: None,
                first_detected_ms: None,
                alerts_sent: 0,
                last_alert_ms: None,
                dormant: false,
            });
    }

    /// Removes a tombstoned board from active tracking.
    pub fn on_board_tombstoned(&mut self, board_id: &BoardId) {
        self.boards.remove(board_id);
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
        self.boards
            .get(board_id)
            .map(|e| (e.alerts_sent, e.dormant))
            .unwrap_or((0, false))
    }

    /// Evaluates one board snapshot at `now_ms`, advancing state and emitting at most one wake.
    pub fn evaluate(&mut self, snapshot: &StallSnapshot, now_ms: u64) -> StallDecision {
        let entry = self
            .boards
            .entry(snapshot.board_id.clone())
            .or_insert(BoardMonitorEntry {
                last_seen_high_water: snapshot.high_water,
                last_activity_ms: now_ms,
                active_signature: None,
                first_detected_ms: None,
                alerts_sent: 0,
                last_alert_ms: None,
                dormant: false,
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
