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

Integration of the four parts (2026-12-18, base `b6a46195`, integration commits `d55f0c2ac3`..`79f10ed302`):

- One owner per duplicated method, following the Go file each lives in: `local` owns `bump_acct_gen_locked`
  (`account_qr.go:40-44` is called from `account.go`'s sign-in paths) and the deletion hold with
  `begin_account_deletion` (its copy clears the relay latch through its port); `joiner` owns `mesh_vouch_status` and
  the vouch journal (`vouch.go`). One copy each of `reject_remote_self_lockout` (local), `check_joined` (joiner),
  `device_pub_key_hash` (admission), the flight-forgotten text and `DELETE_ACCOUNT_CONFIRM_PHRASE` (local),
  `NO_SERVICE_YET` and `FLEET_RESET_HELP_URL` (the login client).
- The joiner keeps its `Seams` trait only as the injection point of its unit tests: every default body is the real
  call into the owning part, and production (`Lanes`) overrides nothing. Its mirrored types are gone: it uses
  `client::{Start, Token, Account, OfferedMember, OfferedMesh, RegisterResult, EntitlementRefreshResult,
  VouchResult}`, local's `LocalAccountState` / `DeleteIntent`, admission's `AccountOutcome` and the proto's
  `AccountStatus`, `AccountLoginResult`, `AccountMeshJoinStatus` and `MeshVouchStatus`. `LoginErr` wraps the
  client's `ClientError` and keeps only the flows' own errors (`Forgotten`, `Canceled`, `DeadlineExceeded`).
- One join status: local's `mesh_join_status` / `set_mesh_join_status` read and write the joiner's generation-fenced
  controller; local's own store is removed.
- The joiner and codes parts take the identity the lane loads once at install.
- `account/mod.rs` re-exports what Go's `cli/login.go` calls from `daemon` and `login` (`JoinReach` with
  `Account::{account_join, sync_approved, sync_with_members, finish_join}`, `ERR_NO_MEMBER_ONLINE`, `ERR_NOT_APPROVED`,
  `JoinFail`, `load_entitlement_token`, `entitlement_refuses_relay`, `request_sign_out`, `sign_out_pending`,
  `JOINED_FILE`, `LEFT_MARKER`; the login client and its types are `account::client`, with `fleet_reset_help` and
  `SKEW_SECS`) and the parts' option types.
- Tests that pinned a "not connected" answer now assert the real outcome. The joiner ops test used to resolve the
  production login URL (no `loginUrl` in the request); it now runs against `logintest`.

| Seam | Connected to |
|---|---|
| admission `sync_local_account_from_binding` | local `Account::sync_local_account_from_binding` |
| admission `account_logout_context` (`account-unbind`) | local `Account::account_logout_context` |
| admission `login_forget` (forget loop) | `client::Client::forget` (`forgets::ClientForget`) |
| admission / joiner `reject_remote_self_lockout` | local `reject_remote_self_lockout` |
| joiner client calls (start, wait, register, refresh, delete, vouch) | `client::Client` |
| joiner local state, guarded set, delete intent, markers, hold, entitlement, push revoke, status, node name, login URL | local `Account` methods and free functions |
| joiner `mesh_account_join` / `refresh_account_qr` | admission `account_join` / `refresh_account_qr` |
| joiner `bind_account_and_apply` / `unbind_account` | admission `Account::bind_account_and_apply` / `bind_account(None)` |
| joiner pending and forget clears, `forgets_add`, `close_all_account_sessions` | admission books and desk slots (`Slots::close_all`, new) |
| joiner `cancel_all_live_invites`, `has_active_code_joins` | codes `Account::cancel_all_live`, `has_active_code_joins` |
| local login flights forget, clear vouches, poke vouch, cancel join, meshVouch | joiner `flights.forget`, `clear_vouches_locked`, `poke_vouch`, `cancel_account_join_non_blocking`, `mesh_vouch_status` |
| local pending QR clear | admission `pending_clear_qr_challenges` |
| local `mesh_join_status` / `set_mesh_join_status` | joiner `account_join_status` / `set_account_join_status` |

Integrator hand-offs (ports to other lanes, each answering Go's empty-state answer while that lane is absent):

1. P2-B membership: implement `codes::port::{BoundBook, MembershipPort}` on `InviteBook` / `Membership` (code in
   `account/codes/port.rs` docs) and return it from `codes/seams.rs` `membership_port`. Until then the bound-invite
   ops and `join.code` are not installed, an account deletion with the membership lane present fails its
   `freeze_admissions` step on `cancel_all_live`, and a joiner's adoption of the account's mesh (`replace_mesh`) fails.
2. P2-E services: expose `revokeAllServiceClientsWithIDs` and `clearServiceInvites` and call them from
   `joiner/seams.rs`; with the services lane present the deletion steps that need them fail rather than report
   clients revoked that were not.
3. P2-C links: make `Links::redial_uplinks` reachable and call it from `local/seams.rs` `redial_uplinks` (logout and
   entitlement changes; the uplinks keep their header until the next dial meanwhile).
4. P2-A runtime: add a reset of the relay-reached latch on `RelayBoard` and call it from `local/seams.rs`
   `clear_relay_latch` (deletion hold and deletion start).
5. P2-H clients: implement `account::ports::ClientHooks`; call `Account::pending_deny_key` / `pending_is_denied` from
   the phone account admissions (`phone_account_admit.go:336,380,399`, `clients.go:152`).
6. P2-A / CLI: install the lane in `up`, hand over the hooks, run `sign_out_loop` with `SIGN_OUT_EVERY`, build
   `LocalOptions::on_push_revoke` with `new_http_push_revoker` from `GOAT2_PEN_PUSH_URL`, and lift D7a.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/06d2301c` | P2-G thread | `account/`, account verbs, `tests/p2g_*`, this entry | integration verified at `79f10ed302` (2026-12-18), local only |

## Verification Proofs

At `79f10ed302` on the lane worktree (macOS, kache, `RUST_TEST_THREADS` default):

- `cargo test --locked -p goat2-pen-node --no-fail-fast`: 33 test binaries, 339 passed, 0 failed (lib 212, including
  `account::admission::tests::cross_joiner`; `p2g_account_flows` 4; `p2g_joiner_ops` 1; `p2g_local_ops` 1).
- `cargo clippy --locked -p goat2-pen-node --all-targets -- -D warnings`: clean.
- `cargo fmt --all -- --check`: clean. `git diff --check`: clean. No `.dSYM` under `target/debug/deps`.
- Every account and `p2g_*` Rust file is under 800 lines.

NOT RUN: `scripts/disk-preflight.sh` (505 GB free by `df`), the CI opt-in jobs, the Linux run, the 50-run load proof
(the new tests start `logintest` and wait for its ready line before any deadline; no fake-child deadline test was
added), the CLI verbs (`goat2-pen-cli`) against this API.
