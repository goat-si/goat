//! Accounts (Phase 2b): login and `login-bind`, entitlement refresh, `lock`, pending requests and approvals,
//! QR join, code join and its rendezvous, bound invites, vouch, forgets, sign-out, delete, and the refusal of a remote
//! caller's self-lockout. Replaces the D7a refusal of account state with real handling once the P2-2b integrator
//! installs the lane and lifts D7a.
//!
//! Ports: `pen/internal/daemon/account.go`, `account_join.go`, `account_qr.go`, `boundinvite.go`, `codejoin.go`,
//! `codejoin_relay.go`, `entitlement_refresh.go`, `forgets.go`, `lockout.go`, `login_flight.go`, `pending.go`,
//! `signout.go`, `vouch.go`, `wallsleep.go`, the `shared.go` symbols P2-A delegates (`ApproveQuestion`,
//! `NormalizeFingerprint`, `MatchPending`), `pen/internal/mesh/{account,bound,invitestatus}.go` and the login service
//! client `pen/internal/login/client.go`.
//!
//! Layout (one folder per part, so the parts are built in disjoint files):
//!
//! - [`client`]: the login service's HTTP client (device flow, register, vouch, forget, entitlement refresh, early
//!   access, account deletion).
//! - `local`: this node's account state on disk (`account_state.json`, `entitlement.token`, `delete_intent.json`,
//!   the signed-out and deletion-hold markers, `signout.pending`), the entitlement the uplinks present and its refresh,
//!   `account.status`, `entitlement.set`, `account.early_access.redeem`, `account.logout` and sign-out.
//! - `admission`: the kind 0x04 account protocol (`mesh/account.go`), the pending book, the member's admission desk,
//!   approvals and denials, QR inspect and approve, `login-bind` / `account-unbind`, forgets.
//! - `joiner`: the joining node's side: `account.login` (device flow), login flights, the account join controller,
//!   `account.join.cancel`, `account.join.qr.refresh`, vouch, `account.delete`.
//! - `codes`: bound invites (`invite` with `subject` / `mintId` / `expiresAt`, `invite.cancel`, `invite.status`,
//!   `invite.ack`) and code join with its rendezvous (`join.code*`).
//!
//! The parts call one another directly (one owner per Go function); the joiner reaches the others through its
//! [`Seams`] trait, whose default bodies are those calls and which only its unit tests replace. What the lane needs
//! from lanes beside it is a port answering Go's empty-state answer while that lane is absent: [`ports::ClientHooks`]
//! (P2-H), the membership port of part `codes` (P2-B), the services calls of [`Seams`] (P2-E), and part `local`'s
//! redial and relay-latch ports (P2-C, P2-A). The P2-G devlog lists each with what the integrator does.
//!
//! How it attaches: see [`AccountLane`]. `lock` stays P2-B's op (`membership/ops.rs`); lifting its D7a refusal of
//! `lock on` is the integrator's.
//!
//! Owner: lane P2-G (account, Phase 2b). Devlog:
//! `docs/design/devlog/2026-12-18-pen-host-rust-migration-p2-g-account.md`.

mod admission;
pub mod client;
mod clients_port;
mod codes;
mod joiner;
mod local;
mod membership_hooks;
mod node;
pub mod ports;
mod runtime_port;

pub use clients_port::AccountClients;
pub use node::{
    Account, AccountLane, AccountOptions, AdmissionDrain, DrainCanceled, Hooks, Shared,
};

// What the CLI's login verb calls (Go's `cli/login.go` reaches these in packages `daemon` and `login`: `JoinCtx` with
// `account_join`, `sync_approved`, `sync_with_members` and `finish_join`, built without a daemon; `check_joined`; the
// login client and its types are [`client`]), and what the integrator configures.
pub use admission::{AccountOutcome, Options as AdmissionOptions};
pub use codes::Options as CodesOptions;
pub use goat2_pen_store::dirs::LEFT_MARKER;
pub use goat2_pen_store::mesh_file::JOINED_FILE;
pub use joiner::{
    AccountDialer, AccountLoginResult, AccountMeshJoinStatus, DELETE_ACCOUNT_CONFIRM_PHRASE,
    DeleteAccountOptions, DeleteAccountResult, DeleteAccountStep, DialCtx, ERR_NO_MEMBER_ONLINE,
    ERR_NOT_APPROVED, FleetResetRequest, JoinCtx, JoinFail, LoginErr, NetAccountDialer,
    Options as JoinerOptions, Reach as JoinReach, Seams, account_join_error, check_joined,
    solo_mesh_blocker_message,
};
pub use local::{
    ACCOUNT_DELETED_HOLD_FILE, ACCOUNT_SIGNED_OUT_FILE, ACCOUNT_STATE_FILE, DELETE_INTENT_FILE,
    DeleteIntent, ENTITLEMENT_TOKEN_FILE, ERR_REMOTE_SELF_LOCKOUT_BLOCKED, LocalAccountState,
    Options as LocalOptions, PushRevoker, RefreshHook, RelayStart, SIGN_OUT_EVERY, SetStateError,
    entitlement_allows_relay, entitlement_refuses_relay, load_entitlement_token,
    new_http_push_revoker, request_sign_out, resolve_login_url, sign_out_pending,
    valid_push_gateway_url,
};
