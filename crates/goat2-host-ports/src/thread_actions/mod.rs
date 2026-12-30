//! Pure thread-action rules, promotion validation, soft-delete receipts, and timer state
//! (moved down from `goat2-host-core/src/thread_actions`, P16-1 C2.2b).

pub mod cleanup;
pub use cleanup::IdleDelete;
pub mod detach;
pub mod direct_organize;
pub mod display_parent;
pub mod move_project;
mod organize;
pub mod promote;
mod promote_plan;
mod receipts;
pub mod receipts_ops;
mod receipts_reconcile;
mod snapshots;
pub mod timers_state;

use std::collections::HashSet;

use goat2_contracts::{LogEvent, ProjectId, ThreadCard, ThreadChanged, ThreadId};

use crate::api::{Reason, Refusal};
use crate::thread_rules as rules;
#[cfg(any(test, feature = "test-support"))]
pub use organize::decide_auto_settle;
pub use organize::{
    ActorFacts, OrganizeOp, Plan, changed_before_auto_settle, decide,
    decide_auto_settle_with_watches, effective_snoozed, on_input_accepted, pin_change, refuse,
};
pub use promote_plan::{
    PromoteMode, PromoteOutcome, PromotePlan, PromoteRequest, ensure_clean_checkout,
    promote_lock_for, validate_branch_name, validate_promote_card,
};
pub use receipts::{
    ActiveReceiptGuard, DELETE_AFTER_RECEIPT_PAUSE, DELETED_THREADS_DIR, DeletePauseBarriers,
    RECEIPTS_LOCK, RESTORE_BUNDLE_FILE, RESTORE_BUNDLE_VERSION, SOFT_DELETE_RECEIPTS_ENV,
    THREAD_DELETE_RECEIPT_RETENTION_DAYS, THREAD_DELETE_RECEIPTS_FILE,
    THREAD_DELETE_RECEIPTS_VERSION, ThreadDeleteReceipt, ThreadRestoreBundle,
    bundle_restored_bot_tab, fallback_thread_created_from_card, is_bot_chat_tab_bundle,
    is_receipt_expired, is_receipt_op_active, is_soft_delete_receipts_enabled,
    read_delete_receipts, set_delete_after_receipt_pause, write_delete_receipts,
};
pub use receipts_ops::{
    drop_recovery_copies, finalize_delete_receipt, peek_restore_bot_id, peek_restore_bundle,
    persist_delete_snapshot, prune_and_read_delete_receipts_locked, purge_delete_receipt_locked,
    read_recovery_bundle, rollback_delete_receipt,
};
pub use receipts_reconcile::{
    prune_expired_delete_receipts, reconcile_delete_receipts_locked,
    reconcile_delete_receipts_locked_with, reconcile_delete_receipts_on_startup,
};
pub use rules::{CardTimes, format_ms, now_ms, parse_ms};
pub use snapshots::{
    copy_dir_contained, copy_dir_recursive, copy_thread_dir_held, remove_snapshot_checked,
    validate_snapshot_dir,
};
