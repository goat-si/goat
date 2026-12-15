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
pub mod limits;
pub mod loop_guard;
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
pub use trust::EventAuthority;
pub use validate::{AdmittedAttachment, AttachmentAdmission, NoAttachments};
pub use wake::{BoardEffectiveWakePolicy, BoardWake, ChildResult, WakeConfirm, merge_wakes};
