# Pen host Rust migration, P2-2b-wire: accounts, clients and dashboard wired, and Gate G2b

## Goal

Lane `P2-2b-wire` of [the Phase 0 blueprint](./2026-12-18-pen-host-rust-migration-phase0.md) ("Phase 2", "Gate G2b"), on top
of [P2-2a](./2026-12-18-pen-host-rust-migration-p2-2a-wire-g2.md) and the Phase 2b lanes
[P2-G](./2026-12-18-pen-host-rust-migration-p2-g-account.md), [P2-H](./2026-12-18-pen-host-rust-migration-p2-h-clients.md)
and [P2-I](./2026-12-18-pen-host-rust-migration-p2-i-dashboard.md). `goat2-pen-rust up --foreground` runs a node with the
account lane (`AccountLane`), the clients lane (`ClientsLane`) and the dashboard lane (`DashboardLane`) installed and
connected, honours account and deletion state instead of refusing it (D7a lifted), and Gate G2b proves it against Go.
Class C4 (accounts, admission, persisted security state, control protocol).

## Baseline & Audit Evidence

Baseline: `goat2` at `63f13bd1` (P2-2a #6322, P2-I #6320, P2-H #6324, P2-G #6342 merged), 2026-12-18; rebased onto `5ff90467`
(2026-12-19), which brought #6357 (the D7a direct path class, the dead `unsupported` removed) and #6396 (the P2-G Go oracle under
both Go JSON engines).

- Observed: `crates/goat2-pen-cli/src/verbs/up.rs` installed P2-B to P2-F only (`wiring::NodeLanes`); `preflight` refused every
  home holding account state; `Core::commit_mesh` refused account binding and lock records; `signout.pending` failed the
  node closed (`runtime/failclosed.rs`); `membership/ops.rs` refused `lock on` (`LOCK_ON_REFUSED`).
- Observed: the hand-offs each lane left: P2-G hand-offs 1 to 9 (P2-G devlog, "Integrator hand-offs"), P2-H Open Gaps 1 and 2,
  P2-I decisions 4, 9 and 10, P2-2a Open Gap 3.

## Plan and Decisions

1. **One runtime switch and one port.** `Options::honour_accounts` (`runtime/options.rs`) and the port
   `runtime::ports::AccountGate` (`Install::accounts`), which the account lane installs (`account/runtime_port.rs`). The
   runtime lifts D7a only when both are present (`Core::account_gate`, review round 1): without the flag a gate is never
   consulted (an embedder keeps P2-A's refusal and fail-closed state, `tests/failclosed.rs` unchanged), and the flag without
   a gate keeps the commit check; `Daemon::run` refuses a node with the flag and no gate. With both: `Daemon::new` and `run`
   skip `check_home` and the start's `check_view`, the single mesh writer commits account binding and lock records, a pending
   sign-out is the account lane's (`Account::honour_sign_out_request`, before the first uplink and every second), `up` runs
   `channel_preflight` (the other channel's default folder only).
2. **The uplink start in Go's order** (P2-G hand-off 7, `daemon.go:824-852`): `Core::relay_start_decision` follows
   `Account::relay_start` (`Anonymous` holds as `anonymous` only while no halt is set, Go's `if d.halted == ""`;
   `AccountDeleted` halts as `account-deleted`; `Open`), and the reach loop runs `reconcileAccountUplinks(false)` through the
   gate, only for a gated node (`reach.go:94-114`).
3. **Hand-offs 3 and 4.** `Links::redial_uplinks` is public and `account/local/seams.rs` calls it; `RelayBoard::clear_reached`
   clears the relay-reached latch.
4. **Membership and accounts** (hand-offs 1, 8, 9). `InviteBook` implements `codes::port::BoundBook` and `Membership`
   implements `MembershipPort`, so bound invites, `invite.cancel/status/ack` and `join.code` run on the live book; end hooks
   are kept and fired like the book's signals; a transition's `next` book is wiped when its write fails and the replaced book
   when it succeeds. `Membership::set_admission_drain` makes every outgoing join (invite join included) drain the account
   admissions under way (`outgoing.go:16-33`); the account lane's own drains run only when no drain is set.
   `membership::AccountHooks` carries the account steps Go runs inside membership: the replaceMesh fence holds `acct_save`
   across the publication of the new mesh and then bumps `acctGen`, clears phone admissions, the room key and temporary web
   sessions (`ops.go:300-332`), leave's login `Forget` and push revocation (`ops.go:118-137`), revoke's push revocation of the
   revoked node's devices (`ops.go:60-63`). `lock on` is served once the node honours account state.
5. **Clients over the other lanes** (P2-H Open Gap 1, P2-G hand-offs 2 and 5). `Services::client_registrations` implements
   `clients::Registrations` over the live goat2 registration; the services lane tells the clients lane what it made visible
   (`services::ClientEvents`: a registration's end, a list change, the deletion's revocation) after the change. The account
   lane answers `clients::AccountPort` (`account::AccountClients`, bound after the account lane's install; deny cooldown through
   the pending book) and the clients lane answers `account::ports::ClientHooks`. `Sessions` implements `MemberSessions`
   (`kickLiveSessionsByNodeID`); the paths to a member come from one helper (`wiring::clients::member_paths`) shared with
   membership's push dialer; the `addrs` desk (`directaddrs.go`) admits only a listed phone with a free phone slot; the service
   invite's direct candidates come from the direct listener. Services' `revokeAllServiceClientsWithIDs` and
   `clearServiceInvites` are exposed and called by the deletion.
6. **Temporary web grants end to end** (P2-H Open Gap 2, decision 6; X-2 decision 8). A message 1 carrying `tempWebGrant` is
   decrypted again (`goat2_pen_proto::responder::line`) and read with Go's `decodeLine` rules: the session is admitted when Go
   reads the same values and closed 4400 before admission when Go refuses the line or reads other values. Every other payload
   keeps the canonical-length rule.
7. **The dashboard** (P2-I decisions 4 and 10): installed after membership and accounts with the presence hook and the account
   lane's pending book (`Account::dashboard_pending`); `up` passes `DashboardOptions::from_env` with the ssh config (`OnView`),
   and `ssh-config --write/--install` work (the refusal while `pipe` opened no sessions is gone).
8. **`up` gets Go's `daemonOptions`** for the new lanes (`common.go:153-196`): `GOAT2_PEN_PUSH_URL` builds the push revoker
   (a URL it refuses installs one that answers its error, as Go), the Dev channel allows loopback temporary web origins.
9. **`status` features in Go's order** (`statusFeatures`, `boundinvite.go:20-28`), whatever order the lanes install them in
   (T3 compares the lists in order).
10. **Account deletion fences** (review rounds 1 and 2; stricter than Go, which checks once at entry): a deletion's start sets
   its flag under `acct_save` and raises a deletion count; plain invites, served joins (and their burn), joins, adopts, code
   joins and account joins refuse with `account deletion is in progress` at Go's points and again after each wait; every mesh
   replacement is refused inside the `acct_save` fence when a deletion runs or began since the replacement started; invite
   mints and `service.invite` / non-empty `service.clients` are decided under their book's lock against a sweep epoch the
   deletion's sweeps raise. Lock order: `acct_save`, then the link lifecycle lock, then the mesh writer; no commit closure
   and nothing under the link lock takes `acct_save`. A mesh replacement also closes account-verified browsers (Go leaves
   them open, `ops.go:312-323`).

How the lane was built: four native subagents in the same checkout, each on a disjoint set of files (membership and account
hooks; clients, services and sessions; temporary web grants; the process-level tests), then two for review round 1 and one for round 2; the
lead wrote the runtime and wiring parts, integrated, and checked every report against the diff and a fresh run.

## Gate G2b

Process level, Rust node built as `goat2-pen-rust`, Go oracle, relay and `logintest` built from this checkout, every scenario
compared with Go (masked ids, keys, times):

| Scenario | Test | Result |
|---|---|---|
| account login (device flow) of Go and Rust nodes into one account, lock, a queued request listed and approved, a denied request refused, entitlement, `account.status`, logout; all four topologies | `g2b_accounts` | pass |
| Go, then Rust, then Go on homes Go wrote: account_state.json, entitlement.token, forgets.json, offers.json with bound invites, pending.json, account-room-state.json, temp-web-revocations.json, account-signed-out, account-deleted.hold, delete_intent.json, joined.json | `g2b_state` (4) | pass |
| phone admission: unlisted, listed (J line), roam (4409), revocation (4401), the addrs ask, pairing (SAS, wrong PSK, invite-burned); Rust phone and Go reference phone | `g2b_phones` | pass |
| temporary web grants admitted end to end, reconnect, replay, other key, unlisted approver, changed field, `temp_web.list`/`temp_web.revoke`, tombstones | `g2b_phones` | pass |
| room keys on a signed-in node | `g2b_phones` | pass |
| dashboard link, token, state with the queued request, approve and deny through the page, stop; all four topologies | `g2b_dashboard` | pass |
| a joined Rust home with each account file starts and serves as Go on a copy; bound-invite requests answered as Go; the batch with an account binding and a revocation during a live direct session is committed as Go commits it; a pending sign-out on a running node honoured as Go | `g2_d7a` (4, rewritten) | pass |
| a home holding an entitlement token served alike by Go and Rust (T3) | `t3_control` | pass |

`g2_d7a.rs` line 202 (the direct LAN path assertion) is unchanged, as are lines 145 to 204 of that test's setup. The old fourth
D7a test (a join cancelled by failing closed on `signout.pending`) is gone: `up` no longer fails closed on a sign-out request;
the node-level cancellation stays covered by `g2_daemon::a_cancelled_join_stops_dialing_during_its_retries` and the fail-closed
state by `tests/failclosed.rs`.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/p2-2b-wire-g2b` | P2-2b-wire thread | runtime gate and D7a lift, lane seams above, wiring, `up`, G2b tests, this entry | see PR (2026-12-18) |

## Verification Proofs

On `feat/p2-2b-wire-g2b` (macOS arm64, 2026-12-18; Go oracle, relay and `logintest` built from this checkout; rustup's cargo
without the machine's build cache wrapper, whose store was unreachable):

- `cargo test --locked -p goat2-pen-node -p goat2-pen-cli --no-fail-fast` on `8351ce1e66` (this branch rebased onto `goat2` at
  `5ff90467`): exit 0, 71 result lines, 587 passed, 0 failed. Before the rebase, the run on `8229f653` had 585 passed and
  2 failed: `g2b_accounts` caught a running daemon's `.daemon.json.tmp<n>` in a home listing (left out since `87308734`, test
  only; 3 runs of 3 passed then), and `p2g_local_oracle` failed on this machine's Go JSON error texts, which #6396 on
  `goat2` fixed (it passes after the rebase).
- In the run before the rebase: G2 `g2_mesh` 3, `g2_paths` 3, `g2_daemon` 11, `g2_services` 9, `g2_clientops` 4, `g2_d7a` 4; G2b `g2b_state` 4,
  `g2b_phones` 3, `g2b_dashboard` 1; `t3_control` 3; node `p2b2_runtime` 7, `p2b2_membership` 5, `p2b2_review` 6,
  `p2b2_review2` 4, `p2h2_clients` 6, `p2h2_review` 2, `p2h3_grants` 1, `wiring_lifecycle` 1. An earlier full run (on
  `85bc7a88`) found `g2_d7a`'s batch scenario comparing member lists in node id order, which differs per run; fixed in
  `611dd889` and passed since.
- Failing-before proofs: each new behaviour's test was run with the behaviour removed and failed (the lanes' reports and
  the review tables name the failure seen); the runtime tests and the two process-level D7a and T3 rewrites assert behaviour
  the base refused outright.
- `cargo clippy --locked -p goat2-pen-node -p goat2-pen-cli --all-targets -- -D warnings` and `cargo fmt --all -- --check` on
  `8351ce1e66`: exit 0.
- `python3 scripts/check-layers.py --manifests` and `cargo metadata --format-version 1 --no-deps --locked | python3
  scripts/check-layers.py`: `ok, 74 crates, 0 without a layer, 0 layer violations`. `node scripts/check-discipline.ts origin/goat2
  HEAD`: 0 findings. `git diff --check origin/goat2...HEAD`: clean.
- Ratchets: `pnpm check:ratchets` could not run (this checkout has no `node_modules`, and `pnpm install` needs the machine's
  pnpm store, which was unreachable). The measurement and evaluation of `scripts/lib/ratchets.ts` ran against this checkout
  with only `typescript@5.9.3` installed beside a copy of `scripts/` and the React Compiler measurement stubbed out (no web
  file changed): every ratchet passes; `rust-file-lines-over-1000` 134 / 134 (after the rebase; every file over 1000 lines is the base's), `rust-production-unwrap-expect` 1943 / 1943,
  `unlocked-spawns-and-pipes`, `production-pre-exec`, `windows-visible-child` and `os-side-effect-apis` 0 / 0. Every Rust file
  this branch adds or grows stays under 800 lines.
- NOT RUN: `pnpm check:ratchets` as such (its script-library tests, MCP catalog and feature index checks, the unwired-seams
  audit and the React Compiler ratchets), see above.
- NOT RUN: Windows and Linux. The new process-level tests are `#[cfg(unix)]` and need Go; the PR's opt-in jobs cover Linux.
- NOT RUN: `scripts/disk-preflight.sh` (it walks folders of the machine's other checkouts); free space was checked with `df`.
- NOT RUN: the shared simulator pairing to a Rust host (C-1) and two GOAT Dev hosts over a Rust Pen (host level).

## Review

Code review, Codex `gpt-6.3-astra` (high, default service tier). Commit ids in this entry are those after the rebase onto
`5ff90467`; the reviews and the runs before the rebase saw the same commits under their earlier ids (the rebase's one conflict,
`verbs/mod.rs`'s dead `unsupported`, was taken from `goat2`, which had removed it too).

Round 1 on `57bb52b6`: CHANGES REQUESTED, 4 P1, 2 P2, 1 P3 (74 node tests passed in its run).

| # | Finding | Fix (commit) | Test |
|---|---|---|---|
| P1 | no account-deletion check for plain invite, served join, join, adopt (Go `control.go:733`, `accept.go:311`, `ops.go:191,239`) | `AccountHooks::deleting`; the four paths refuse at Go's points and recheck after each wait, the served join also inside its burn commit (`85bc7a88`) | `p2b2_review` (6) |
| P1 | `service.invite` held in the direct candidate lookup, or a non-empty `service.clients`, could publish after the deletion's sweeps | decided under the book's lock against an epoch both sweeps raise and the live deleting flag, Go's text `account deletion is in progress` (`d959d565`) | `p2h2_review` (2), `services::book` unit test |
| P1 | a gate on a node without `honour_accounts` delegated the sign-out; the flag before the gate lifted the commit check | `Core::account_gate`: flag and gate both (`a6a24941`) | `p2b2_runtime::{a_gate_without_the_flag_keeps_d7a, the_flag_without_a_gate_keeps_the_commit_check}` |
| P1 | a bound A to bound B mesh replacement left account-verified browsers open (Go shares it) | the replace fence also closes them (`85bc7a88`); stricter than Go on purpose | `p2b2_membership::a_join_replacement_runs_the_account_fence` |
| P2 | store copies of invite secrets dropped unwiped | not taken: Open Gap 1 | |
| P2 | a case-folded grant object with a type error lost its error after a later `null` and a valid grant | each grant object is read on its own first (`d959d565`) | `sessions::respond` table, `p2h3_grants` (live Go) |
| P3 | a test dropped the daemon's stop result | asserts `StopReason::Signal` (`85bc7a88`) | |

Round 2, same reviewer (continued conversation), on `85bc7a88`: CHANGES REQUESTED, 2 residual P1 (Go shares both gaps,
`codejoin.go:464,689-706`, `control.go:733`, `account.go:2086`), the store P2 confirmed as Open Gap 1, 1 P3.

| # | Finding | Fix (commit) | Test |
|---|---|---|---|
| P1 | a code join confirmed before a deletion, or a join or adopt waiting on `acct_save`, could replace the mesh after the deletion sampled the view | the deletion's start sets `deleting` under `acct_save` and raises a deletion count; every replacement samples the count at entry and the fence refuses when a deletion runs or the count moved; the old book's retirement and its rollback moved inside the fence (`a6212c16`) | `account::local::tests::a_deletion_begins_under_acct_save_and_raises_the_deletion_count`, `account::codes::node_tests::{a_code_join_confirmed_before_a_deletion_is_refused_after_it, a_replacement_waiting_at_the_fence_leaves_the_book_to_the_deletion_sweep}`, `p2b2_review2::a_deletion_that_ends_while_a_token_join_is_outstanding_leaves_the_pre_join_mesh` |
| P1 | a plain invite or a bound mint decided before the deletion's sweep could publish after it | the invite book's sweep epoch, raised under its lock by every sweep; plain invite, bound mint and the code-join host's invite refuse at publication when it moved or a deletion runs (`a6212c16`) | `account::codes::port::tests::a_sweep_refuses_a_plain_invite_decided_before_it`, `p2b2_review2::{a_plain_invite_held_across_the_deletion_sweep_is_refused, a_bound_mint_held_across_the_deletion_sweep_is_refused}` |
| P3 | unbounded receive in a review test | bounded (`a6212c16`) | |

Round 3 on `a6212c16`: CHANGES REQUESTED, 1 P1 (a regression of round 2's fence), 1 P2, the store P2.

| # | Finding | Fix (commit) | Test |
|---|---|---|---|
| P1 | the fence's refusal came after the card: the inviter (or code-join host) signed an admit for a joiner that then refused the replacement | the token join and the code join send no card once a deletion runs or began since the join started (`mesh/join.go:215-219`, `codejoin.go:689-695`); the fence stays (`09271d43`) | `p2b2_review2::a_deletion_before_the_card_sends_no_card` (fails without: the inviter has 2 members), `account::codes::node_tests::a_code_join_confirmed_before_a_deletion_is_refused_after_it` now checks the host's mesh |
| P2 | the code-join host sampled the sweep epoch only after both confirmations | sampled when the request is shown (`09271d43`), then before it is shown (`8229f653`, round 4) | `account::codes::deletion_host_tests::a_host_deletion_while_both_sides_confirm_refuses_the_bound_invite` (fails with the old placement: the joiner joins) |

Round 4 on `09271d43`: **APPROVE**, 0 P0 and 0 P1. Its P2 (read the epoch before `ready` publishes the request) and P3 (the
host test on the real membership port, the answer and the refusal pinned, offers.json compared) were taken in `8229f653`;
the store P2 stays Open Gap 1.

## Open Gaps

1. Hand-off 8, store half: `goat2-pen-store`'s `Offers` (clones, `settle`, `burn`) still drops plain `Vec` secrets unwiped; the
   store has no `zeroize` dependency and adding one is the owner's call (review round 1, P2).
2. P2-I decision 9: the dashboard keeps its own `ApproveQuestion` and `NormalizeFingerprint` copies (the account lane has
   `normalize_fingerprint` too); folding them is a refactor left for later.
3. The account hooks the clients lane answers are synchronous (called under `acct_save`): they close the named sessions at once
   but do not wait for their tasks to end, where Go's `closeAndWait` waits.
4. Two temporary web grant lines differ from Go and are pinned: a case-variant member that changes a value, and a duplicated
   top-level member (refused inside `goat2-pen-proto/src/pen/noise.rs`, shared with the mobile transport). Both close 4400.
5. The shared simulator pairing to a Rust host (coordinator item C-1, `scripts/mobile-paired-e2e.ts`) is outside this lane.
6. P2-2a Open Gaps 4 (one transaction for membership's relay change and P2-C's forget) and 5 (`traffic.report` from `pipe` and
   `forward`) are unchanged.
