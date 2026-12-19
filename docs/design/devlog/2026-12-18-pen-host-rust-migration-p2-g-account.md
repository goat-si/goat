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

Review round 1 (2026-12-18, base `38ce71692f`):

- Account deletion, step 6 (finding 2). The cascade stops the relay uplinks through local's `Account::stop_uplinks`
  (board halted as `account-deleted`, relays published, P2-C's driver stopped, under the link lifecycle lock), as Go's
  `stopUplinks` and `publishRelaysLocked` under `relaysMu` (`account.go:2324-2329`, `daemon.go:1097-1108`). It no
  longer calls the core's shutdown helper (`runtime/reach.rs` `stop_uplinks`), which also stops the direct listener.
- The account half of `viewChanged` (finding 3, `daemon.go:1327-1339`). Admission's view feed now calls
  `Account::account_view_changed(old, new, signins)` once per published view, in publication order, outside every lock.
  A lost binding (`old` bound, `new` not) runs `AccountLogout`, then `forgetRevoked`, then the entitlement refresh
  poke. The logout is fenced. Local counts every applied sign-in under `acct_save` (`signin_gen`, bumped by
  `set_local_account_state*`, `set_entitlement_token` with a token and `sync_local_account_from_binding`); the feed
  reads the count before the view, and the logout runs only while the count is unchanged and the view is still unbound,
  both checked under `acct_save`. So an old unbinding event cannot clear a later sign-in. (Superseded in review round 2, finding 1: the fence now compares the sign-in's recorded hub generation with the transition's publication window; see the round-2 table.) The vouch poke of
  `viewChanged` already runs in the vouch loop. The other steps of Go's `viewChanged` (`closeOwned`, the owner
  lineage reconcile, `roomKeyMemberRevoked`, `writeKnownHosts`, `pokeReach`) belong to other lanes.
- The entitlement refresh follows Links' wake from sleep (finding 3, `wake.go:36`). When the links handle is set
  before install (the wiring order in `account/node.rs`), local's task subscribes to `Links::wakes` and pokes the
  refresh on each wake, beside the refresh loop.
- The relay start policy (finding 9). `Account::allow_relay_uplinks` already matched `account.go:956-968` (strict
  mode: the entitlement alone; zero-relay off: open; a refusing entitlement: closed; else signed in or meant to be
  reached). The disagreement with the core is in who decides: the core's `Core::allow_relay_uplinks`
  (`runtime/reach.rs:59-64`) is the signed-out policy only and answers false under strict mode even for an allowing
  entitlement. The account side of Go's `startUplinks` (`daemon.go:824-852`) is now `Account::relay_start()` ->
  `RelayStart::{Anonymous, AccountDeleted, Open}`, in Go's order: the gate first, then `deletionHolds`. Hand-off 7
  says how the core routes through it.
- Invite secrets (finding 8). The store's `Invite.secret` is a plain `Vec` (`goat2-pen-store`, not this lane), so
  part `codes` wipes every copy it owns with `zeroize`: entries a transition removes or replaces in its `next` book,
  entries it looks up (`book::Owned`), the invite a create hands back (`Owned`), status copies (no secret). The book's
  own copies follow the contract in `account/codes/port.rs` (hand-off 8).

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
7. P2-A runtime: route the core's start policy through the account lane (finding 9, `daemon.go:824-852`). Add a port
   `runtime::ports::RelayGate { fn relay_start(&self, core: &Core) -> RelayStartDecision }` (a runtime enum with
   `Anonymous`, `AccountDeleted`, `Open`) to `Ports`, set through `Install`; the account lane installs an adapter
   that maps `Account::relay_start()` one to one. In `Core::start_uplinks` (`runtime/reach.rs`), under the link
   lifecycle lock and with the gate port present, replace `if !self.allow_relay_uplinks()` by a match on the port's
   answer: `Anonymous` -> no slots, `relays().hold("anonymous")` only when no halt reason is set (Go's
   `if d.halted == ""`), publish, stop P2-C's driver; `AccountDeleted` -> no slots, `relays().halt("account-deleted")`
   whatever the halt reason was (Go assigns it), publish, stop the driver; `Open` -> today's open path. Use the same
   answer in `uplinks_unsupported` (`Open` only) and `gate_changed` (held as anonymous vs not `Open`). Without the
   port, `Core::allow_relay_uplinks` stays the signed-out policy. The terminal halts (`stopped`, `left`,
   fail-closed) keep winning as today. Proof to add: a strict-mode node with an allowing entitlement opens its uplinks,
   and a running deletion's hold halts them as `account-deleted` after a recheck.
8. P2-B membership and the store: the invite secret contract (finding 8, `mesh/invites.go:458-493`). P2-B's
   `commitLocked` (the `BoundBook` implementation of hand-off 1) wipes a transition's `next` book with
   `codes::book::wipe_offers` when its write fails, and wipes the book it replaced the same way when it succeeds;
   `goat2-pen-store`'s `Offers::settle` should zeroize the secret of each entry it settles (or `Invite.secret`
   becomes `Zeroizing<Vec<u8>>`). `account/codes/tests/testport.rs` does the first two and is the reference.
9. **REQUIRED before the account lane is installed** (P2-B membership, review 2 finding 2; Go `ops.go:208-220`,
   `outgoing.go:16-33`): every outgoing join drains the account admissions under way, and P2-B's invite join
   (`membership/join.rs`, its call of `Membership::begin_outgoing_join`) does not yet. The account side is ready:
   `Account::drain_account_admissions(cancel)` (crate-visible) and its handle `Account::admission_drain()` (public,
   `account::AdmissionDrain`, holding the account weakly) wait while any served `account` session, `approve` or QR
   approval is counted in `Shared::admissions`, return `Ok` once none is, and return `Err(DrainCanceled)` when the
   cancel ends or the daemon stops. The integrator:
   - adds to `Membership` a slot `admission_drain: OnceLock<crate::account::AdmissionDrain>` with a setter, and has
     the account lane's install (or the `up` wiring of hand-off 6) call
     `membership.set_admission_drain(account.admission_drain())`;
   - in `Membership::begin_outgoing_join`, right after `drop(self.admit.lock().await);` and while the `OutgoingJoin`
     guard `end` is held, calls
     `if let Some(drain) = self.admission_drain.get() && drain(cancel).await.is_err() { drop(end); return Err("context canceled".into()); }`
     where `cancel` is the join op's `Option<goat2_pen_net::clock::Cancel>` (`None` waits until the daemon stops, as
     the code join does today);
   - then may drop the lane's own drains after the barrier (`account/codes/joiner.rs` `begin_outgoing_join`,
     `account/joiner/join_flow.rs:525`), which become a second wait that returns at once.
   Proof to add with it: an invite join started while an account approval is counted waits for it, and the join's
   cancel ends the wait with `context canceled`. The drain's own contract is proven by
   `joiner::tests_join::the_admission_drain_handle_keeps_the_drain_contract`.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/06d2301c` | P2-G thread | `account/`, account verbs, `tests/p2g_*`, this entry | integration verified at `79f10ed302` (2026-12-18), local only |
| `goat/06d2301c` | P2-G review round 1 | the round-1 fixes below | `6beb18da4e` and this entry (2026-12-18), local only |
| `goat/06d2301c` | P2-G review round 2 | the round-2 fixes below | see Verification Proofs (2026-12-18), local only |

### Review round 1: finding -> fix -> test

| # | Finding | Fix (commit) | Test |
|---|---|---|---|
| 0 | `up.rs`'s `start_config` made `pub(super)` | `up.rs` back to its base; login's own `start_config` in `login_join.rs` (`defaultRelays` false) (`4592316f42`, `3e52c17434`) | CLI `login_tests` (all) |
| 1 | live cancel turned into a bool under `acct_save` | `set_local_account_state_checked` reads an `Ended` check under the lock; the joiner seams and `bind_account_and_apply` carry the flight's `&Cancel` (`b192c27315`) | `joiner::tests_join::a_cancel_while_the_save_waits_for_acct_save_refuses_the_write` (production `Lanes` seams) |
| 2 | deletion stopped direct discovery | `Account::stop_uplinks("account-deleted")` (`47669b886b`) | `joiner::tests_delete::a_deletion_stops_the_relay_uplinks_only` |
| 3 | view hook only forgot revoked members; refresh slept on a new binding | `account_view_changed` (fenced logout, forget, refresh poke); `poke_on_wakes` (`56f393f376`) | `local::tests_view::{a_lost_binding_signs_out_and_pokes_the_refresh, an_old_unbinding_event_keeps_a_later_sign_in (replaced in round 2, finding 1), a_wake_from_sleep_pokes_the_refresh}` |
| 4 | account join skipped the admissions drain | `Account::drain_account_admissions(cancel)` shared by the code join and the account join barrier (`688fe35de5`) | `joiner::tests_join::the_join_barrier_drains_account_admissions_and_its_cancel_ends_the_wait` |
| 5 | cancel dropped after the dial | the exchange races `r.cancel` (`JoinFail::Canceled`), the link closes on every exit (`10074538b2`) | `joiner::tests_join::a_cancel_mid_exchange_ends_the_account_join_promptly` |
| 6 | vouch timer reset by unrelated events | one deadline (`sleep_until`) across events (`346a30c97f`) | `joiner::tests_vouch::link_events_keep_the_vouch_deadline` (paused clock; fails on the old loop: 1 pass instead of 2) |
| 7 | closes detached, reported before done | `Slots::close_all` async, awaited outside the lock; the seam returns a future (`39c35fefa8`) | `admission::tests::protocol::closing_every_account_session_completes_before_it_returns` |
| 8 | invite secret copies dropped unwiped | wipe helpers, `Owned`, wiped removals and replacements; contract in `port.rs` (`ee440c2ae7`) | `codes::book_tests::cancelled_secrets_are_wiped_and_status_carries_none`, `a_transition_that_cannot_be_saved_changes_nothing` |
| 9 | strict-mode gate disagreed with the core | `Account::relay_start` (gate, then the deletion hold) and hand-off 7 (`1763447cb1`) | `local::tests::the_relay_start_follows_the_gate_then_the_deletion_hold` |
| 10 | pid-only kills; 46 MiB per run in per-PID folders | Go children kept as `Child` until reaped; oracle builds in one fixed folder under a build lock, renamed into place (`f41859cad4`, `518b9657b5`) | the `go_tests`, `p2g_admission_ops`, `p2g_*` and `p2g_login_diff` runs |
| 11 | tests could fall back to the production login URL | `client::forbid_default_url_for_tests` (always on in this crate's unit tests) panics before a request to `DEFAULT_URL`'s host; P2-G test helpers switch it on (`518b9657b5`) | `client::tests::tests_never_reach_the_production_login_service` |

The discipline check also named 9 lines from before this round (lane `#[allow(clippy::too_many_arguments)]` and
three test sleeps): each has a `discipline-allow` reason now (`6beb18da4e`).

### Review round 2: finding -> fix -> test

| # | Finding | Fix (commit) | Test |
|---|---|---|---|
| 1 | the view hook's logout could clear a sign-in made after the unbinding view; transitions collapsed | each sign-in records, under `acct_save`, the hub's snapshot generation and whether the published view was bound (one hub lock, `Account::published_view`); the hook samples (view, generation) per event and passes the transition's window `ViewSpan { after, by }`; the logout clears only a sign-in the unbinding followed (`ViewSpan::unbinding_follows`) and, as Go, does not look at the view of the moment (`6a79f930b5`) | `local::tests_view::{a_sign_in_after_the_unbinding_publication_survives_a_late_hook, the_loaded_sign_in_is_older_than_every_view, which_sign_ins_an_unbinding_follows, a_lost_binding_signs_out_and_pokes_the_refresh}` |
| 2 | P2-B's invite join skips the account-admission drain | account side: the drain's contract documented, the `Account::admission_drain()` handle for membership, REQUIRED hand-off 9 (`af7def2809`); the membership call itself is outside this lane | `joiner::tests_join::the_admission_drain_handle_keeps_the_drain_contract` |
| 3 | login's `goat2-pen up` pass never applied default relays | `Setup::default_relays` read from the channel's `DEFAULT_RELAYS`; `login_join::start_config` applies this build's relays when the config has none and `relays_off` is unset, as `up.rs` does (`f1dbda642d`) | `verbs::login::tests::the_up_pass_honours_default_relays` (unset, set, set with `relays_off`: ops and config); `p2g_login_diff::login_reads_default_relays_from_the_channel_variable` (the binary with the variable unset, 0 and 1: three relays and status, reconnect, login-bind) |
| 4 | Windows all-targets build broken by Unix-only test code | the harness's control client and Go oracle in one `#[cfg(unix)]` module; `go_tests`, `relay_tests`, `magicdns_tests` (every test uses them) and three `node_tests` Unix-only; file-mode checks gated in place; `File::lock` for the oracle build locks; scratch folders under /tmp only on Unix; the CLI test modules are no longer Unix-only as a whole, only the tests over Unix-socket fake daemons (`6802f71b8c`, `f1dbda642d`) | macOS `cargo test` and `clippy --all-targets`; the Windows check is NOT RUN (no Windows target installed) |
| 5 | login.json read with exact member names | `client::unmarshal_string_fields` (Go's `json.Unmarshal` rules through the lane's Go decoder), used by `logout` (`f5182ec9b8`) | `verbs::logout::tests::login_json_is_read_with_go_rules`, `client::godec::tests::string_fields_as_go` |
| 6 | per-PID 9.2 MiB oracle binaries; guards made after readiness | `login_tests` builds `logintest` once into `target/tmp/p2g-cli-oracles` under a lock (staging name renamed into place); the service guard is made right after spawn in `login_tests` and `p2g_login_diff` (`6802f71b8c`, `f1dbda642d`) | the CLI runs below; the old `target/debug/p2g-cli-oracles` (387 MB of per-PID copies) was removed |
| R | `pnpm check:ratchets` counted test-only module files as production Rust | the `#[cfg(test)]` module files of `account/` moved under `tests/` folders of their part (`codes/tests/{harness,testport}.rs`, `joiner/tests/*.rs`, `local/tests/view.rs`) with `#[path]`, module names unchanged (`2ad9a173af`) | `pnpm check:ratchets` below |

Finding 1, why the generation is ordered: `HubState::snap_gen` only rises, by one per publication, under the hub lock,
and a view swap raises it in the same lock hold that swaps the view (`runtime/mesh.rs` `swap_view`). So a (view,
generation) pair read under one hub lock means that this view was published at or before this generation, and anything
published later has a higher one. Take a sign-in marked at generation `g` with the view then bound or not, and a
transition the hook read at `after` (old view, bound) and `by` (new view, unbound). With `g >= by` the sign-in came
after the unbinding and is kept. With `g <= after` it came before and is cleared. In between, a bound view at `g` means
the unbinding followed the sign-in (cleared), and an unbound one means the unbinding came first (kept). The generation is
read from the core's `pub(crate)` hub, with no `runtime/` edit. One limit is shared with Go's `viewChanged`
(`daemon.go:1280-1287`, which reads the newest view and compares it with `lastView`): views published between two
samples are not seen one by one, so a bind and an unbind inside one window collapse. The core refuses account records
(D7a), so the tests drive the hook with real hub generations and constructed views. A test of the watcher task with a
published binding has to wait for D7a's lift.

## Verification Proofs

Final head, run by the lead on the lane worktree (macOS, kache, `RUST_TEST_THREADS` default), after review round 2:

- `scripts/disk-preflight.sh`: ok, 530 GB free; kache 2.4.0 daemon and settings ok.
- `cargo test --locked -p goat2-pen-node -p goat2-pen-cli --no-fail-fast`: 42 result lines, 416 passed, 0 failed.
- `cargo clippy --locked -p goat2-pen-node -p goat2-pen-cli --all-targets -- -D warnings`: clean. `cargo fmt --all -- --check`: clean.
- `cargo metadata --format-version 1 --no-deps --locked | python3 scripts/check-layers.py` and `python3 scripts/check-layers.py --manifests`: ok, 73
  crates, 0 layer violations.
- `pnpm check:ratchets`: exit 0, no regression; `rust-file-lines-over-1000` 133 / 134 (not grown).
- `node scripts/check-discipline.ts f1705a93bb HEAD`: 0 findings. `git diff --check f1705a93bb HEAD`: clean.
- A lead run before the round-2 fixes caught one flaky CLI test (`verbs::login::tests::a_go_daemon_is_refused_before_it_gets_a_request`:
  it read the fake daemon's record before the fake had logged the closed connection). The test now waits, bounded,
  for that record; 30 of 30 runs passed afterwards.

How the lane was built: the four node parts and the CLI were first given to Codex `gpt-6.1-terra` (xhigh, default
tier) workers, as the repo asks. All six Terra runs (two rounds, the second with a four-hour timeout) ended within 3 to
10 minutes with only primitives committed, so the parts, the integration and both fix rounds were done by native
subagents on the lead's model (Opus) in GOAT-managed worktrees, and merged by the lead. The two review rounds ran on
Codex `gpt-6.3-astra` (high, default service tier).

Review round 2, on the lane worktree (macOS, kache, `RUST_TEST_THREADS` default). The test and clippy runs are at
`f5182ec9b8`. The commits after it (`discipline-allow` comments in test files and this entry) were checked with
fmt, the discipline check and ratchets:

- `scripts/disk-preflight.sh`: ok, 514 GB free.
- `cargo test --locked -p goat2-pen-node -p goat2-pen-cli`: 42 test binaries, 416 passed, 0 failed (goat2-pen-node
  lib 228, goat2-pen-cli lib 50, `p2g_login_diff` 2).
- `cargo clippy --locked -p goat2-pen-node -p goat2-pen-cli --all-targets -- -D warnings`: clean.
- `cargo fmt --all -- --check`: clean. `git diff --check f1705a93bb HEAD`: clean.
- `node scripts/check-discipline.ts f1705a93bb HEAD`: 0 findings. Moving the test-only files under `tests/` made the
  check read their sleeps as test sleeps, so each now has its reason (bounded polls, paused-clock steps, the deadline
  under test, quiet windows of negative checks).
- `pnpm check:ratchets`: exit 0, no regression. `production-pre-exec`, `unlocked-spawns-and-pipes` and
  `windows-visible-child` are 0 / 0, and `rust-file-lines-over-1000` is 133 / 134 (not grown).
- Every Rust file changed since `f1705a93bb` is under 800 lines (largest `verbs/login.rs`, 799). No `.dSYM` under
  `target/debug/deps`.

NOT RUN (round 2): `cargo check --target x86_64-pc-windows-{gnu,msvc} --all-targets` (no Windows target is installed,
and installing one is the owner's call). Instead, every P2-G test file and every `#[cfg(test)]` module under
`account/` and the account verbs was audited for `std::os::unix`, `libc`, `UnixListener` / `UnixStream`,
`PermissionsExt`, `AsRawFd` / `FromRawFd`, `pre_exec` and `/tmp`. The `p2g_*` integration files that stay whole-file
`#![cfg(unix)]` (`p2g_account_flows`, `p2g_admission_ops`, `p2g_codes_ops`, `p2g_joiner_ops`, `p2g_local_ops`,
`p2g_login_diff`) start Go daemons over Unix sockets or signal children. Also not run: the CI opt-in jobs, the Linux
run, a review of round 2, the watcher task with a published binding (D7a), and P2-B's invite-join drain (hand-off 9).

Review round 1, at `6beb18da4e` on the lane worktree (macOS, kache, `RUST_TEST_THREADS` default):

- `cargo test --locked -p goat2-pen-node -p goat2-pen-cli --no-fail-fast`: 42 test binaries, 409 passed, 0 failed
  (goat2-pen-node lib 224, goat2-pen-cli lib 48, every `p2g_*` binary ok).
- `cargo clippy --locked -p goat2-pen-node -p goat2-pen-cli --all-targets -- -D warnings`: clean.
- `cargo fmt --all -- --check`: clean. `git diff --check 38ce71692f HEAD`: clean.
- `node scripts/check-discipline.ts f1705a93bb HEAD`: 0 findings.
- Every Rust file changed since `f1705a93bb` is under 800 lines (largest `verbs/login.rs`, 796);
  `verbs/up.rs` equals its base. No `.dSYM` under `target/debug/deps`.

NOT RUN (round 1): `scripts/disk-preflight.sh` (about 500 GB free by `df`), the CI opt-in jobs, the Linux run, a
second review round, the 50-run load proof (no new fake-child deadline test; the Go children keep waiting for their
ready line before any deadline). The account join's call of the shared drain (finding 4) is proven through the drain
itself: the join flow cannot reach that barrier in the unit kit without P2-B's membership port (hand-off 1).

At `79f10ed302` on the lane worktree (macOS, kache, `RUST_TEST_THREADS` default):

- `cargo test --locked -p goat2-pen-node --no-fail-fast`: 33 test binaries, 339 passed, 0 failed (lib 212, including
  `account::admission::tests::cross_joiner`; `p2g_account_flows` 4; `p2g_joiner_ops` 1; `p2g_local_ops` 1).
- `cargo clippy --locked -p goat2-pen-node --all-targets -- -D warnings`: clean.
- `cargo fmt --all -- --check`: clean. `git diff --check`: clean. No `.dSYM` under `target/debug/deps`.
- Every account and `p2g_*` Rust file is under 800 lines.

NOT RUN: `scripts/disk-preflight.sh` (505 GB free by `df`), the CI opt-in jobs, the Linux run, the 50-run load proof
(the new tests start `logintest` and wait for its ready line before any deadline; no fake-child deadline test was
added), the CLI verbs (`goat2-pen-cli`) against this API.
