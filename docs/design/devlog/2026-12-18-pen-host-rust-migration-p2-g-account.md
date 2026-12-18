# Pen host Rust migration, P2-G: accounts (Phase 2b)

## Goal

Lane P2-G of [the Phase 0 blueprint](./2026-12-18-pen-host-rust-migration-phase0.md) ("Phase 2", P2-G row; "Control
ops by phase" rows for bound invites, code join and accounts; Gate G2b), on top of P2-A..P2-F and X-2 (#6314,
`SessionPayload` `assertion` / `tempWebGrant`). It ports the account half of the Go node into
`crates/goat2-pen-node/src/account/` as one `AccountLane`, and the account CLI verbs into
`crates/goat2-pen-cli/src/verbs/{login,logout,account,approve,deny}.rs`. Class C4 (accounts, secrets, persisted
security state, control protocol).

Out of scope here and left to the P2-2b integrator: the `daemon.install(&AccountLane::...)` line in `up`, the hooks
wiring, and lifting D7a (the start refusal of account files, the `commit_mesh` refusal of account and lock records,
P2-B's `lock on` refusal, P2-A's fail-closed answer to `signout.pending`).

## Baseline & Audit Evidence

Baseline: `goat2` at `f1705a93bb` (#6314, X-2), 2026-12-18.

- Observed: `account/mod.rs` held only P2-0's owner comment; `verbs/{login,logout,account,approve,deny}.rs` are P2-0
  stubs.
- Observed (Go): the account half is about 10,000 lines: `pen/internal/daemon/account.go` (2,624),
  `account_join.go` (1,181), `account_qr.go` (583), `codejoin.go` (730), `codejoin_relay.go` (380),
  `entitlement_refresh.go` (409), `pending.go` (455), `vouch.go` (375), `login_flight.go` (348),
  `boundinvite.go` (245), `forgets.go` (221), `signout.go` (79), `wallsleep.go` (47), `lockout.go` (13);
  `pen/internal/mesh/account.go` (431), `bound.go` (128), `invitestatus.go` (87); the login client
  `pen/internal/login/client.go` (878); the CLI `pen/internal/cli/login.go` (631) and `account.go`.
- Observed: the proto crate already has the login messages and assertion types (`goat2_pen_proto::login`), the
  bound-invite codecs (`control/bound.rs`, `mesh/bound.rs`, `tokens/subject.rs`), the QR codecs (`tokens/qr.rs`);
  the store has `offers.json`, `pending.json` and `forgets.json` codecs and the D7a probe; P2-D's sessions lane has
  desks for `DeskPath::Account` and `DeskPath::CodeJoin`; P2-C's links take an `Entitlement` and expose
  `renew_uplinks`; P2-B's `Membership` exposes `append`, `push_all` / `push_to`, `require_v11`, the admission lock
  and the joining-out guard.
- Observed: no Rust login-service HTTP client exists in the Pen crates (the host's lives in `goat2-host-*`, which
  D10 forbids here).

## Plan

One lane, four parts in disjoint folders under `account/` (each a `Part` with `new` and `install`), so they can be
built side by side:

| Part | Folder | Go sources | Ops, desks, tasks |
|---|---|---|---|
| local | `local/`, `client/` | `login/client.go`; `account.go` (local state, entitlement, deletion hold, status, logout, push revocation); `entitlement_refresh.go`; `signout.go`; `wallsleep.go`; `lockout.go` | `account.status`, `entitlement.set`, `account.early_access.redeem`, `account.logout`; refresh and sign-out loops; the uplinks' `Entitlement` |
| admission | `admission/` | `mesh/account.go`; `account.go` (admission, approve, deny, bind, forgetRevoked); `account_qr.go`; `pending.go`; `forgets.go`; `shared.go` pending helpers | `login-bind`, `account-unbind`, `pending`, `account.pending`, `pending.watch`, `account.pending.watch`, `approve`, `account.approve`, `deny`, `account.deny`, `account.qr.inspect`, `account.qr.approve`; desk `Account`; forget loop |
| joiner | `joiner/` | `account.go` (login, AccountJoin, SyncApproved, FinishJoin, delete cascade); `account_join.go`; `login_flight.go`; `vouch.go` | `account.login`, `account.login.complete`, `account.join.cancel`, `account.join.qr.refresh`, `account.delete`; vouch loop |
| codes | `codes/` | `boundinvite.go`; `mesh/bound.go`, `invitestatus.go`; `codejoin.go`; `codejoin_relay.go` | bound `invite`, `invite.cancel`, `invite.status`, `invite.ack`; `join.code`, `join.code.watch`, `join.code.answer`, `join.code.relay`; desk `CodeJoin` |

Shared: `node.rs` (`Account`, `AccountLane`, `Hooks` for the other lanes' handles, `Shared` for Go's
`accountDeleting`, `acctGen`, `acctSave`, `logoutMu`, `accountAdmissions`), `ports.rs` (`ClientHooks` for P2-H).

Proof: unit tests in each part; `crates/goat2-pen-node/tests/p2g_*.rs` against the Go `logintest` service run as a
process (`pen/internal/logintest/cmd/logintest`) and the Go `goat2-pen` built from this checkout; Go-Rust-Go round
trips of every account file; CLI output compared with Go's.

## Decisions

(filled as the build moves)

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/06d2301c` | P2-G thread | `account/`, account verbs, `tests/p2g_*`, this entry | see PR (2026-12-18) |

## Verification Proofs

NOT RUN: (filled at the end)
