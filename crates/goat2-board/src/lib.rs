//! Thread board: one durable, ordered board per owner thread, shared with the threads that work for it.
//!
//! Pure engine (identity, membership, plan revisions, waiters, deliveries and the safety guards) plus
//! [store::FileBoardStore], which keeps a board under `threads/<owner-id>/board/`. Wire shapes live in
//! `goat2_contracts::board`; the host reaches this crate through `goat2_host_ports::board::BoardService`.

pub mod clock;
pub mod error;
pub mod principal;

pub use clock::{Clock, FixedClock, SystemClock};
pub use error::{BoardError, BoardResult};
pub use principal::AuthenticatedPrincipal;

pub mod broadcast;
pub mod deadlock;
pub mod delivery;
pub mod limits {
    pub use goat2_contracts::{
        BOARD_ATTACHMENTS_MAX, BOARD_ATTACHMENTS_MAX_TOTAL_BYTES, BOARD_BROADCAST_MAX_MEMBERS,
        BOARD_CLIENT_REQUEST_ID_MAX_BYTES, BOARD_ID_PREFIX, BOARD_PLAN_MAX_OUTCOMES,
        BOARD_READ_MAX_LIMIT, BOARD_TEXT_MAX_BYTES, BOARD_WAIT_MAX_TIMEOUT_MS,
    };
    pub const MAX_AUTO_HOPS: u32 = 4;
    pub const PAIR_COOLDOWN_MS: u64 = 30_000;
    pub const RATE_WINDOW_MS: u64 = 300_000;
    pub const RATE_MAX_EVENTS: usize = 20;
    pub const RATE_PENALTY_MS: u64 = 600_000;
    pub const BROADCAST_COOLDOWN_MS: u64 = 60_000;
    pub const IDEMPOTENCY_WINDOW_MS: u64 = 86_400_000;
}
pub mod loop_guard;
pub mod mail_batch;
pub mod monitor;
pub mod plan;
pub mod trust;
pub mod validate;
pub mod wake;

pub mod state;
pub mod store;

pub use broadcast::BroadcastGuard;
pub use deadlock::{WaitEdge, WaitGraph};
pub use delivery::{DeliveryIntent, DeliveryStep};
pub use loop_guard::{HopCheck, LoopGuard, ReplyParent};
pub use mail_batch::{
    BoardMailBatchResult, MAIL_BATCH_MAX_UTF8_BYTES, is_urgent_or_wake, pack_mail_batch,
};
pub use monitor::{
    BoardStallTracker, DEFAULT_STALL_ALERT_INTERVAL_MS, DEFAULT_STALL_DORMANT_AFTER_MS,
    DEFAULT_STALL_GRACE_MS, DEFAULT_STALL_MAX_ALERTS, STALL_SLEEP_WAKEUP_JUMP_MS, StallDecision,
    StallDiagnosis, StallMemberInfo, StallMonitorConfig, StallSnapshot, diagnose_stall,
};
pub use trust::EventAuthority;
pub use validate::{AdmittedAttachment, AttachmentAdmission, NoAttachments};
pub use wake::{BoardEffectiveWakePolicy, BoardWake, ChildResult, WakeConfirm, merge_wakes};
