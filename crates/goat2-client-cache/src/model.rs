use crate::error::CacheError;

/// Most deltas one `AppendDeltas` may carry, ops one `Batch` may hold, and payload bytes one transaction may
/// write. They keep every writer transaction short (p99 <= 20 ms) so a drain fits the background budget.
pub const MAX_DELTAS_PER_APPEND: usize = 256;
pub const MAX_OPS_PER_BATCH: usize = 1024;
pub const MAX_PAYLOAD_BYTES_PER_WRITE: usize = 8 * 1024 * 1024;
pub const MAX_KV_KEY_BYTES: usize = 512;
pub const MAX_KV_VALUE_BYTES: usize = 1024 * 1024;
pub const MAX_KV_LIST_LIMIT: u32 = 1024;
pub const MAX_SHELL_CARDS_PER_WRITE: usize = 512;
pub const MAX_SHELL_CARDS_PAGE: u32 = 256;

/// Most ordinary (non-bot) threads kept in `conversations.sqlite`. The byte budget below is the limit that matters. This
/// one only bounds the number of rows when every page is tiny.
pub const MAX_THREAD_BASELINE_ORDINARY_SCOPES: usize = 256;
/// Total stored payload bytes across all kept threads (ordinary and bots combined).
pub const MAX_THREAD_BASELINE_TOTAL_BYTES: usize = 8 * 1024 * 1024;

const BOT_THREAD_PREFIXES: &[&str] = &["goat-bot-session:", "channel-bot:", "channel-member-bot:"];

/// Returns `true` when `thread_id` identifies a GOAT Bot conversation thread.
pub(crate) fn is_bot_thread_id(thread_id: &str) -> bool {
    BOT_THREAD_PREFIXES
        .iter()
        .any(|prefix| thread_id.starts_with(prefix))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ThreadScopeClass {
    Ordinary,
    Bot,
}

/// Classifies a `scopes.scope` key as a thread baseline (canonical `"{env}:{thread}"` or legacy RN
/// `["env","thread"]`), returning `None` for non-thread scopes such as `["bot-roster", 1, ...]` or
/// generic unit-test scope keys.
pub(crate) fn classify_thread_baseline_scope(scope: &str) -> Option<ThreadScopeClass> {
    if scope.starts_with('[') && scope.ends_with(']') {
        let parsed: serde_json::Value = serde_json::from_str(scope).ok()?;
        let arr = parsed.as_array()?;
        if arr.len() != 2 {
            return None;
        }
        let env = arr[0].as_str()?;
        let thread = arr[1].as_str()?;
        if env.is_empty() || thread.is_empty() {
            return None;
        }
        return Some(if is_bot_thread_id(thread) {
            ThreadScopeClass::Bot
        } else {
            ThreadScopeClass::Ordinary
        });
    }
    let (env, thread) = scope.split_once(':')?;
    if env.is_empty() || thread.is_empty() {
        return None;
    }
    let is_bot = is_bot_thread_id(thread)
        || BOT_THREAD_PREFIXES
            .iter()
            .any(|prefix| scope.contains(&format!(":{prefix}")));
    Some(if is_bot {
        ThreadScopeClass::Bot
    } else {
        ThreadScopeClass::Ordinary
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScopeRetentionEntry {
    pub scope: String,
    pub bytes: usize,
    pub bot: bool,
}

/// Computes the scopes to evict (oldest first) to enforce `max_ordinary` and `max_total_bytes`,
/// matching RN `touchThreadBaselineIndex` in `thread-baseline-retention.ts`:
/// 1. Evict oldest ordinary threads while ordinary count exceeds `max_ordinary`.
/// 2. Evict oldest ordinary threads while total bytes exceed `max_total_bytes`.
/// 3. Evict oldest bot threads while total bytes still exceed `max_total_bytes`.
///
/// `protected_scope` is never evicted, even if it alone exceeds `max_total_bytes`.
pub(crate) fn plan_thread_baseline_evictions(
    entries_oldest_first: &[ScopeRetentionEntry],
    protected_scope: &str,
    max_ordinary: usize,
    max_total_bytes: usize,
) -> Vec<String> {
    fn evict_while(
        kept: &mut Vec<&ScopeRetentionEntry>,
        evicted: &mut Vec<String>,
        protected_scope: &str,
        bot: bool,
        mut should_continue: impl FnMut(&[&ScopeRetentionEntry]) -> bool,
    ) {
        let mut pos = 0;
        while pos < kept.len() && should_continue(kept) {
            let item = kept[pos];
            if item.bot != bot || item.scope == protected_scope {
                pos += 1;
                continue;
            }
            kept.remove(pos);
            evicted.push(item.scope.clone());
        }
    }

    let mut kept: Vec<&ScopeRetentionEntry> = entries_oldest_first.iter().collect();
    let mut evicted = Vec::new();
    let total_bytes = |items: &[&ScopeRetentionEntry]| {
        items
            .iter()
            .fold(0usize, |acc, e| acc.saturating_add(e.bytes))
    };

    evict_while(&mut kept, &mut evicted, protected_scope, false, |items| {
        items.iter().filter(|e| !e.bot).count() > max_ordinary
    });
    evict_while(&mut kept, &mut evicted, protected_scope, false, |items| {
        total_bytes(items) > max_total_bytes
    });
    evict_while(&mut kept, &mut evicted, protected_scope, true, |items| {
        total_bytes(items) > max_total_bytes
    });

    evicted
}

pub const PRIORITY_FLAG_NEEDS_YOU: u32 = 1 << 0;
pub const PRIORITY_FLAG_RUNNING: u32 = 1 << 1;
pub const PRIORITY_FLAG_UNREAD: u32 = 1 << 2;
pub const PRIORITY_FLAG_PINNED: u32 = 1 << 3;
pub const PRIORITY_FLAG_ACTIVE_OVERRIDE: u32 = 1 << 4;
pub const PRIORITY_FLAG_PROVIDER_WAIT: u32 = 1 << 5;
pub const PRIORITY_FLAG_WOKE: u32 = 1 << 6;
pub const PRIORITY_FLAG_REMOTE_DELEGATED: u32 = 1 << 7;
pub const PRIORITY_RESCUE_MASK: u32 = 0x7F;

/// Computes effective priority flags by merging explicit `priority_flags` with `needs_you` and `running`.
pub const fn effective_priority_flags(priority_flags: u32, needs_you: bool, running: bool) -> u32 {
    priority_flags
        | if needs_you {
            PRIORITY_FLAG_NEEDS_YOU
        } else {
            0
        }
        | if running { PRIORITY_FLAG_RUNNING } else { 0 }
}

/// Returns whether a card belongs in the priority rescue slice (`!archived && (effective & PRIORITY_RESCUE_MASK) != 0`).
pub const fn card_is_priority(archived: bool, effective_flags: u32) -> bool {
    !archived && (effective_flags & PRIORITY_RESCUE_MASK) != 0
}

/// Computes deterministic active-first sort rank (`0..=3`) for folded launcher children.
pub const fn card_child_sort_rank(effective_flags: u32) -> u8 {
    if (effective_flags & PRIORITY_FLAG_NEEDS_YOU) != 0 {
        0
    } else if (effective_flags & (PRIORITY_FLAG_RUNNING | PRIORITY_FLAG_PROVIDER_WAIT)) != 0 {
        1
    } else if (effective_flags & (PRIORITY_FLAG_UNREAD | PRIORITY_FLAG_WOKE)) != 0 {
        2
    } else {
        3
    }
}

/// Whether a write may still be admitted while the app resigns active (`Quiescing`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteClass {
    /// Still admitted while quiescing (bounded; drained or interrupted by `quiesce_and_close`).
    Essential,
    /// Rejected from `pause_writes` on (cache fills, prefetch results).
    Optional,
}

/// Whether a read may still be admitted while the app resigns active.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadClass {
    Required,
    /// Rejected from `pause_writes` on and interrupted at once by `quiesce_and_close`.
    Speculative,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delta {
    pub seq: u64,
    pub payload: Vec<u8>,
}

/// One bounded KV metadata entry (`kv_entries`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KvEntry {
    pub key: String,
    pub value: Vec<u8>,
    pub version: u64,
    pub updated_at_ms: i64,
    pub expires_at_ms: Option<i64>,
}

/// Primary key of one persisted mobile shell card (`shell_cards`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ShellCardKey {
    pub machine_id: String,
    pub thread_id: String,
}

/// One indexed mobile shell card persisted in `shell_cards`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellCardRecord {
    pub machine_id: String,
    pub thread_id: String,
    pub project_id: String,
    pub parent_thread_id: Option<String>,
    pub title: String,
    pub status: String,
    pub running: bool,
    pub needs_you: bool,
    pub archived: bool,
    pub updated_at_ms: i64,
    pub card_seq: u64,
    pub payload: Vec<u8>,
    pub launcher_key: Option<String>,
    pub is_root: bool,
    pub priority_flags: u32,
}

/// Filter predicates for indexed `query_cards`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CardQueryFilter {
    pub machine_id: Option<String>,
    pub project_id: Option<String>,
    pub parent_thread_id: Option<String>,
    pub needs_you: Option<bool>,
    pub running: Option<bool>,
    pub search_query: Option<String>,
    pub archived: Option<bool>,
    pub root_only: Option<bool>,
    pub priority_only: Option<bool>,
    pub launcher_key: Option<String>,
}

/// Deterministic keyset cursor for `query_cards` (`updated_at_ms DESC, thread_id ASC, machine_id ASC`,
/// or `child_sort_rank ASC, updated_at_ms DESC, thread_id ASC, machine_id ASC` when `launcher_key` is set).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardQueryCursor {
    pub updated_at_ms: i64,
    pub thread_id: String,
    pub machine_id: String,
    pub sort_rank: Option<u8>,
}

/// One cursor-paged slice of indexed shell cards.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellCardsPage {
    pub cards: Vec<ShellCardRecord>,
    pub next_cursor: Option<CardQueryCursor>,
    pub has_more: bool,
}

/// Per-machine counts served in O(1) per machine from `shell_machine_counts`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MachineCardSummary {
    pub machine_id: String,
    pub total_cards: u64,
    pub archived_cards: u64,
    pub running_cards: u64,
    pub needs_you_cards: u64,
    pub latest_updated_at_ms: i64,
    pub root_cards: u64,
}

/// Per-launcher folded child counts served in O(1) per launcher from `shell_launcher_counts`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LauncherCardSummary {
    pub launcher_key: String,
    pub total_cards: u64,
    pub running_cards: u64,
    pub needs_you_cards: u64,
    pub unread_cards: u64,
    pub lift_running_cards: u64,
    pub latest_updated_at_ms: i64,
}

/// Per-(machine, project) non-archived root counts served in O(1) per project from `shell_project_counts`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectRootSummary {
    pub machine_id: String,
    pub project_id: String,
    pub root_cards: u64,
}

/// Global, per-machine, per-launcher, and per-project shell card counts (`shell_summary`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellSummary {
    pub total_cards: u64,
    pub archived_cards: u64,
    pub total_running: u64,
    pub total_needs_you: u64,
    pub machines: Vec<MachineCardSummary>,
    pub total_roots: u64,
    pub launchers: Vec<LauncherCardSummary>,
    pub projects: Vec<ProjectRootSummary>,
}

/// One cache write. Each runs in one `BEGIN IMMEDIATE` transaction: it commits whole or not at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CacheWrite {
    /// Replace the scope's baseline: deltas are dropped and the cursor becomes `seq`.
    ReplaceBaseline {
        scope: String,
        seq: u64,
        payload: Vec<u8>,
    },
    /// Replace a thread's saved page, but only while the row still holds `expected` (its baseline seq and content, or
    /// `None` for no row). A page joined outside the transaction therefore never overwrites one it was not joined
    /// with. Refused without change as `CacheError::CursorMismatch`.
    ReplaceThreadPage {
        scope: String,
        expected: Option<(u64, Vec<u8>)>,
        seq: u64,
        payload: Vec<u8>,
    },
    /// Make a thread the most recently used one, so it is the last to leave a full cache. No change for a scope that
    /// is not stored.
    TouchThread {
        scope: String,
    },
    /// Append deltas `expected_cursor + 1 ..`; refused without change when the stored cursor differs or a seq skips.
    AppendDeltas {
        scope: String,
        expected_cursor: u64,
        deltas: Vec<Delta>,
    },
    RemoveScope {
        scope: String,
    },
    /// Upsert one bounded KV entry; identical writes are skipped (0 WAL frames).
    PutKv {
        key: String,
        value: Vec<u8>,
        version: u64,
        updated_at_ms: i64,
        expires_at_ms: Option<i64>,
    },
    /// Delete one KV entry by key.
    DeleteKv {
        key: String,
    },
    /// Prune all KV entries whose `expires_at_ms <= now_ms`.
    PruneExpiredKv {
        now_ms: i64,
    },
    /// Delete all KV entries whose keys start with `prefix`.
    ClearKvPrefix {
        prefix: String,
    },
    /// Delete all KV entries.
    ClearAllKv,
    /// Atomic delta upsert of shell cards; identical rows are skipped (0 WAL frames).
    UpsertShellCards {
        cards: Vec<ShellCardRecord>,
    },
    /// Atomic delta delete of shell cards by `(machine_id, thread_id)`.
    DeleteShellCards {
        keys: Vec<ShellCardKey>,
    },
    /// Remove all shell cards belonging to `machine_id`.
    ClearShellMachine {
        machine_id: String,
    },
    /// Remove all shell cards across all machines.
    ClearAllShellCards,
    /// Keep only the newest shell cards. When any goes, the KV entries under `clear_kv_prefix` go in the same
    /// transaction.
    TrimShellCards {
        keep: u32,
        clear_kv_prefix: String,
    },
    /// Several writes in one transaction.
    Batch(Vec<CacheWrite>),
}

impl CacheWrite {
    pub(crate) fn validate(&self) -> Result<(), CacheError> {
        let mut bytes = 0usize;
        let mut ops = 0usize;
        let mut card_ops = 0usize;
        self.measure(&mut bytes, &mut ops, &mut card_ops, 0)?;
        if bytes > MAX_PAYLOAD_BYTES_PER_WRITE {
            return Err(CacheError::InvalidInput(format!(
                "{bytes} payload bytes in one write (max {MAX_PAYLOAD_BYTES_PER_WRITE})"
            )));
        }
        if ops > MAX_OPS_PER_BATCH {
            return Err(CacheError::InvalidInput(format!(
                "{ops} ops in one write (max {MAX_OPS_PER_BATCH})"
            )));
        }
        if card_ops > MAX_SHELL_CARDS_PER_WRITE {
            return Err(CacheError::InvalidInput(format!(
                "{card_ops} shell card ops in one write (max {MAX_SHELL_CARDS_PER_WRITE})"
            )));
        }
        Ok(())
    }

    fn measure(
        &self,
        bytes: &mut usize,
        ops: &mut usize,
        card_ops: &mut usize,
        depth: usize,
    ) -> Result<(), CacheError> {
        *ops += 1;
        match self {
            CacheWrite::ReplaceBaseline {
                scope,
                seq,
                payload,
            }
            | CacheWrite::ReplaceThreadPage {
                scope,
                seq,
                payload,
                ..
            } => {
                check_scope(scope)?;
                check_seq(*seq)?;
                *bytes = bytes.saturating_add(payload.len());
            }
            CacheWrite::AppendDeltas {
                scope,
                expected_cursor,
                deltas,
            } => {
                check_scope(scope)?;
                check_seq(*expected_cursor)?;
                if deltas.len() > MAX_DELTAS_PER_APPEND {
                    return Err(CacheError::InvalidInput(format!(
                        "{} deltas in one append (max {MAX_DELTAS_PER_APPEND})",
                        deltas.len()
                    )));
                }
                for d in deltas {
                    check_seq(d.seq)?;
                    *bytes = bytes.saturating_add(d.payload.len());
                }
            }
            CacheWrite::RemoveScope { scope } | CacheWrite::TouchThread { scope } => {
                check_scope(scope)?
            }
            CacheWrite::PutKv {
                key,
                value,
                version,
                ..
            } => {
                check_kv_key(key)?;
                check_seq(*version)?;
                if value.len() > MAX_KV_VALUE_BYTES {
                    return Err(CacheError::InvalidInput(format!(
                        "kv value {} bytes exceeds max {MAX_KV_VALUE_BYTES}",
                        value.len()
                    )));
                }
                *bytes = bytes.saturating_add(key.len()).saturating_add(value.len());
            }
            CacheWrite::DeleteKv { key } => check_kv_key(key)?,
            CacheWrite::ClearKvPrefix { prefix }
            | CacheWrite::TrimShellCards {
                clear_kv_prefix: prefix,
                ..
            } => {
                if prefix.len() > MAX_KV_KEY_BYTES {
                    return Err(CacheError::InvalidInput(format!(
                        "kv prefix {} bytes exceeds max {MAX_KV_KEY_BYTES}",
                        prefix.len()
                    )));
                }
            }
            CacheWrite::PruneExpiredKv { .. }
            | CacheWrite::ClearAllKv
            | CacheWrite::ClearAllShellCards => {}
            CacheWrite::UpsertShellCards { cards } => {
                *card_ops = card_ops.saturating_add(cards.len());
                if cards.len() > MAX_SHELL_CARDS_PER_WRITE {
                    return Err(CacheError::InvalidInput(format!(
                        "{} shell cards in one upsert (max {MAX_SHELL_CARDS_PER_WRITE})",
                        cards.len()
                    )));
                }
                for card in cards {
                    check_non_empty("machine_id", &card.machine_id)?;
                    check_non_empty("thread_id", &card.thread_id)?;
                    check_seq(card.card_seq)?;
                    *bytes = bytes
                        .saturating_add(card.machine_id.len())
                        .saturating_add(card.thread_id.len())
                        .saturating_add(card.project_id.len())
                        .saturating_add(card.parent_thread_id.as_ref().map_or(0, String::len))
                        .saturating_add(card.launcher_key.as_ref().map_or(0, String::len))
                        .saturating_add(card.title.len())
                        .saturating_add(card.status.len())
                        .saturating_add(card.payload.len());
                }
            }
            CacheWrite::DeleteShellCards { keys } => {
                *card_ops = card_ops.saturating_add(keys.len());
                if keys.len() > MAX_SHELL_CARDS_PER_WRITE {
                    return Err(CacheError::InvalidInput(format!(
                        "{} shell card keys in one delete (max {MAX_SHELL_CARDS_PER_WRITE})",
                        keys.len()
                    )));
                }
                for key in keys {
                    check_non_empty("machine_id", &key.machine_id)?;
                    check_non_empty("thread_id", &key.thread_id)?;
                    *bytes = bytes
                        .saturating_add(key.machine_id.len())
                        .saturating_add(key.thread_id.len());
                }
            }
            CacheWrite::ClearShellMachine { machine_id } => {
                check_non_empty("machine_id", machine_id)?;
            }
            CacheWrite::Batch(items) => {
                if depth > 0 {
                    return Err(CacheError::InvalidInput("nested batch".into()));
                }
                for item in items {
                    item.measure(bytes, ops, card_ops, depth + 1)?;
                }
            }
        }
        Ok(())
    }
}

fn check_scope(scope: &str) -> Result<(), CacheError> {
    if scope.is_empty() {
        return Err(CacheError::InvalidInput("empty scope".into()));
    }
    Ok(())
}

fn check_non_empty(field: &str, value: &str) -> Result<(), CacheError> {
    if value.is_empty() {
        return Err(CacheError::InvalidInput(format!("empty {field}")));
    }
    Ok(())
}

fn check_kv_key(key: &str) -> Result<(), CacheError> {
    if key.is_empty() {
        return Err(CacheError::InvalidInput("empty kv key".into()));
    }
    if key.len() > MAX_KV_KEY_BYTES {
        return Err(CacheError::InvalidInput(format!(
            "kv key {} bytes exceeds max {MAX_KV_KEY_BYTES}",
            key.len()
        )));
    }
    Ok(())
}

fn check_seq(seq: u64) -> Result<(), CacheError> {
    if seq > i64::MAX as u64 {
        return Err(CacheError::InvalidInput(format!(
            "seq {seq} exceeds i64::MAX"
        )));
    }
    Ok(())
}

/// A scope read in one read transaction: baseline, every delta after it, and the cursor, from one snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopeSnapshot {
    pub scope: String,
    pub baseline_seq: u64,
    pub baseline: Vec<u8>,
    pub deltas: Vec<Delta>,
    pub cursor_seq: u64,
    /// Generation of the write that last changed the scope.
    pub generation: u64,
}

/// A read result and the lifecycle generation it was admitted under. A result whose generation is older than
/// `ClientCache::generation()` is a late completion from before a resume.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamped<T> {
    pub generation: u64,
    pub value: T,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriteReceipt {
    pub generation: u64,
    /// Time from `BEGIN IMMEDIATE` returning to `COMMIT` returning.
    pub tx_micros: u64,
}

/// A scope whose stored cursor is not `baseline_seq + contiguous deltas` (or deltas without a scope row).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsistencyViolation {
    pub scope: String,
    pub detail: String,
}
