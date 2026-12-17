# Decommission: OpenCodex Child detach and Home revoke before the machine leaves

## Goal

`machine.decommission` retires a machine that may be an ephemeral OpenCodex Child linked over Pen 2
(`opencodex.child_link/1`, #6245; OpenCodex `link.ephemeral/1`, OpenCodex #9736). Today the pipeline tears the machine
down and removes it from the mesh while `ocx-child` may still be attached and the Home still lists the link: the
Child keeps retrying a link whose forward is gone, and the Home keeps a lease record until it expires (up to 30 days).

After this change the hub, before it asks the machine to tear itself down or leave, best effort:

1. asks the machine's GOAT host for its Child link (`opencodex_child_link` `status`) and, when this hub is the Home
   that attached it, detaches it (`detach { linkId }`): `ocx-child detach --expect-link` runs there and the supervised
   `goat2-pen forward` stops;
2. revokes this machine's own OpenCodex Home link(s) to it (`ocx link revoke --link-id <id> --json`, plain: no
   `--force`, no `--purge`), only for ephemeral lease links;
3. records a non-secret summary in the stage receipt (`data.opencodex`).

Neither step blocks the decommission: an unreachable, outdated or refusing machine, a missing OpenCodex or a failed
revoke is recorded and the stage goes on.

## Class

C4: machine decommission (destructive pipeline), a new caller of a peer RPC that starts and stops processes on another
machine, and a new local mutation of OpenCodex Home state. No wire schema changes: the peer RPC, its capability and
`MachineDecommissionRecord` are unchanged (stage `data` is already free JSON).

## Baseline and audit evidence

- Baseline `origin/goat2` `14dfcd596e` (2026-12-17), with #6245.
- Stages: `crates/goat2-host-control-runtime/src/control/decommission/stages.rs` `run_stage` (drain, wait_runs,
  uninstall_wipe = `stage_finalize`, pen_leave, fleet_forget, poweroff_hook). The machine leaves the mesh on its own once
  the hub has read its hand-off receipt inside `stage_finalize` (`machine_side.rs`: reading `plan` is the sign to
  leave); with `uninstall_wipe` skipped, `stage_pen_leave` asks it to leave through `stage_finalize`. So the Child must be
  detached before `stage_finalize` first runs, not at `pen_leave`.
- Raft stale learner removal (#6212): `stage_fleet_forget` -> `forget_control`. Untouched: the cleanup runs before the
  stage body and never changes its outcome or its `raft_member_remaining` failure.
- Child side (#6245): `crates/goat2-host-ports/src/opencodex_child_link.rs` `serve`: status answers the link id only
  to the owner (`owned_by_caller`, verified node, device and proven Noise key); detach needs the owner and the exact link
  id, is idempotent (no session: `detached`) and holds new-work admission (`busy` while runs are active).
- Peer call without host-core: `goat2_host_core::mcp::remote_dispatch::{open_and_handshake_peer_rpc, rpc_round_trip}`
  and `PeerRpcClient::capabilities` are public; `Host::remote_dispatch()` is public. `host-core-src-lines` is at its
  max (91495 / 91495), so no line is added to `goat2-host-core`.
- OpenCodex Home (`opencodex` `origin/dev` `59db2752c`): `structure/remote-link.md` "Ephemeral leases": "No step of
  issue, renew, replacement, expiry or revoke runs SSH, writes a tombstone ... `ocx link revoke --link-id <id>` removes
  such a link through the ordinary client-initiated path". `src/cli/link.ts` `runRevoke`: plain revoke is
  `DELETE /api/link/<id>`, prints `{"linkId"}`, and a link already gone (`link_not_found`) is success.
  `ocx link status --json` lists rows `{id, alias, ..., lease?: {instanceId, generation, expiresAt}}` (the CLI asks
  `?lease=1`, and adds leases offline too). A lease record's alias is its instance id.
- The hub's own OpenCodex is found the way the fleet updater finds it for `home_link_status`
  (`fleet_updater/live_backend_ops.rs`: runtime probe, the install whose command is `ocx`).

## Design

### When

`plan::opencodex_cleanup_stage(options)` (pure, `goat2-fleet::decommission`): the first enabled stage of
`uninstall_wipe`, `pen_leave`, `fleet_forget`, `poweroff_hook`. `run_stage` runs the cleanup at the start of that
stage, before its own body, and merges the summary into the stage outcome's `data` (`opencodex` key; an outcome without
data gets `{"opencodex": ...}`). A retried stage runs it again (every step is idempotent). With none of those stages
enabled (drain only) the machine stays in the mesh and nothing runs. Dry runs change nothing and do not call it.

### Child side (`opencodex_child_link` over Pen 2)

`ChildLinkAnswer` = `Status(OpenCodexChildLinkStatus)` | `Refused(reason)` | `Outdated` | `Unreachable` | `Unknown`
| `TimedOut`. The real call (control-runtime): dial with `open_and_handshake_peer_rpc`, require the answering device to
be the machine, require the capability `opencodex.child_link/1` in its hello (else `Outdated`, nothing sent), one
`rpc_round_trip`, bounded close. Every call is bounded by the hooks' `opencodex_child_wait` (default 90 s: the Child's
own `ocx-child detach` deadline is 60 s).

1. `status {}`: `Detached` -> `not_attached`; attached but `owned_by_caller == false` -> `not_owner` (another Home's
   link: never touched); owned with a link id -> 2.
2. `detach { linkId }`: `Status` -> `detached`; `Refused(r)` -> `failed` with `r` (e.g. `busy` while runs are
   interrupted, `detach_residual`); no answer -> `unreachable`/`unknown`/`timed_out`.

### Home side (this hub's OpenCodex)

`HomeLinksRead` = `NoOpenCodex` | `Links(json)` | `Unreadable`. Candidates are lease rows only (row has `lease`) whose
`id` is the link id the Child reported to its owner, or whose `lease.instanceId` equals the machine's device id
(convention for the Home-side orchestration, next PR: it issues a GOAT machine's ephemeral link with
`--instance-id <deviceId>`). Non-lease rows are never revoked (a plain revoke of an SSH link may contact it over SSH).
Each candidate: `ocx link revoke --link-id <id> --json` (stdin null, bounded by the fleet command timeout); exit 0 with
`{"linkId": <id>}` counts as revoked. Home outcome: `no_opencodex` | `unreadable` | `none` | `revoked` | `partial` |
`failed`, plus `revoked`/`failed` link id lists.

### Summary (stage `data.opencodex`), non-secret by construction

`{"child": {"outcome", "reason"?, "linkId"?}, "home": {"outcome", "revoked": [...], "failed": [...]}}`. Only fixed
tokens, link ids (`lnk_` + 16 hex, validated) and a peer refusal reason reduced to a short token (`[a-z_]{1,64}`, else
`other`). No peer or process text (messages, stderr, `lastError`), no key, token, key id, port or pid is kept. Nothing
is logged beyond `tracing::info!` of outcome tokens and link ids.

### Seams

- `DecommissionHooks` (already "effects outside this host's own state; tests replace them"): new defaulted methods
  `opencodex_child_link(host, device_id, request) -> ChildLinkAnswer` (real Pen 2 call),
  `opencodex_home_links(host) -> HomeLinksRead` and `opencodex_home_revoke(host, link_id) -> Result<(), ()>` (this
  machine's `ocx` through the fleet updater), `opencodex_child_wait()`.
- `FleetBackend`: defaulted `local_home_link_status()` and `local_home_link_revoke(link_id)`, implemented by
  `LiveFleetBackend` like `home_link_status` for the local target; `FleetUpdater` exposes both.
- Pure parts (classification, candidate matching, summary) in `goat2-host-ports::control::decommission` with unit tests.

### Not changed

- `machine.forget` and another hub's `MachineForget`: the machine stays a Pen member there or has already left; once
  its binding is gone the Child's own owner check stops the forward (`owner_revoked`, #6245), and another Home's lease
  record expires on its own (OpenCodex sweep). Covering other Homes needs the Home-side orchestration (next PR).
- `goat2-host-core`, contracts, web and mobile.

## Tests (each fails before the change)

goat2-host `pen_links_two_hosts::fleet_decommission` (hub A decommissions B; fake hooks record calls in order with B's
`start_finalizer` and `pen_leave`):

1. Online Child attached to A: `status` then `detach(lnk)` then Home revoke of `lnk`, all before B's finalizer and leave;
   record `done`, `uninstall_wipe` data `opencodex.child.outcome == "detached"`, `home.revoked == [lnk]`.
2. Child gone (unreachable) and Child hanging (no answer within `opencodex_child_wait`): no detach, Home revokes the lease
   row whose instance id is B's device id; record `done` (the pipeline is not blocked), child `unreachable` / `timed_out`.
3. No link: Child `detached`, Home has no matching lease (and a non-lease row with the same alias is left alone), and a
   hub without OpenCodex: no detach, no revoke, record `done`, home `none` / `no_opencodex`.
4. Secrets: the fake Child refuses with a message holding an `ocx_data_` key and a bearer-like token, its status carries
   a `lastError` with one, and the revoke fails with one: neither the run's answer nor the saved records file contains
   them.
5. Real Pen 2 path: hub A's real `opencodex_child_link` call reaches B's `/mesh/rpc` (B answers `not_pen_member` in this
   harness, which has no Pen delivery): child `refused`/`not_pen_member`, Home revoke still runs, record `done`.
6. Forget-only decommission (`uninstall: false, leaveMesh: false`): the cleanup runs at `fleet_forget`, before the forget,
   and the #6212 control-record outcome is unchanged.

Unit: `opencodex_cleanup_stage` for every option mix; candidate matching (lease only, id or instance id, malformed JSON);
reason token reduction.

## Verification plan

`cargo test -p goat2-fleet decommission`, `-p goat2-host-ports` (decommission), `-p goat2-host-service` (fleet_updater),
`-p goat2-host --test pen_links_two_hosts fleet_decommission`; clippy `-D warnings` on those crates and
goat2-host-control-runtime; `cargo fmt --all --check`; `node scripts/check-ratchets.ts`;
`node scripts/check-discipline.ts origin/goat2 HEAD`; `git diff --check`.

## Plan review r1 (Astra 6.3 high, REVISE: 4 P1, 2 P2) and dispositions

These replace the matching parts of the design above.

1. P1 revoke proof. A device id alias or a link id the machine reports proves nothing about which Home link is GOAT's
   (OpenCodex allows any instance id and replaces generations). As GOAT 1 did for its cloud machines
   (`apps/server/src/hub/HubProvisionedLinks.ts`: "Only a link recorded here is ever revoked"), the Home keeps a ledger
   of the ephemeral links GOAT itself issued: `<dataDir>/opencodex-home-links.json`
   (`goat2-host-service::service::opencodex_home_links`), one entry per issued link `{deviceId, penNodeId, linkId,
   instanceId, generation, issuedAtMs}`, written by the Home-side attach right after `ocx link issue --ephemeral`
   answered (the sender, next PR; an issue whose answer was lost records nothing and is never revoked by GOAT; its lease
   expires). The decommission revokes only ledger entries of the pinned machine (the record's device id, and its Pen node
   when both are known): the Home's current row with that link id must still be a lease with the same instance id and
   generation; then plain `ocx link revoke`, and the entry is dropped once revoked. A row that is gone drops the entry
   (`gone`); a row that changed is left in place (`conflict`, entry kept); an unreadable Home, no OpenCodex or a failed
   revoke keeps the entry for a retry. The link id the machine reports is used only to detach that same machine. Until
   the sender lands nothing is recorded, so the Home step reports `none`.
2. P1 reason tokens. A peer refusal reason is kept only when it is one of the known `opencodex_child_link` refusals
   (`Refusal::reason` values, `not_allowed`, `not_pen_member`) mapped to a static string; anything else is `other`.
3. P1 how `ocx` runs. The Home's `ocx` is found by the fleet runtime probe (its local `sh` command now scrubs the host
   runtime environment, `scrub_host_runtime_env`) and then run directly with an argv (`ocx link status --json`,
   `ocx link revoke --link-id <id> --json`) through `runtime_install_windows::native_command` (null stdin, no console
   window), PATH from the probe, the host runtime environment scrubbed, kill on drop, bounded. This also works on Windows.
   Budgets are separate so a slow Child never eats the Home's time: Child 90 s (status and detach together), Home 60 s
   (probe, status and every revoke), each step bounded by what is left of its budget.
4. P1 scope and disclosure. The cleanup runs only when the plan retires the machine: `uninstall || leaveMesh ||
   forgetAcrossFleet`, at the first enabled stage of `uninstall_wipe`, `pen_leave`, `fleet_forget` (a caches-only or
   power-off-only plan keeps the link). `MachineDecommissionRecord` gets `opencodexCleanup` (optional bool, default
   false, set by `new_record` when the plan retires the machine): a record written before this change loads without it
   and never runs the cleanup. The dry run shows it, and the preview of that stage carries
   `data.opencodex = {"detachChildLink": true, "recordedHomeLinks": <n>}`. The person's approval text for
   `machine.decommission` says that a retiring plan detaches the machine's OpenCodex Child link and revokes this hub's
   recorded Home links to it (the approval scope string is unchanged).
5. P2 status before restore. The Child serves `status` only after its one-time restore (`restore_once`, as attach and
   detach already do; bounded by `ocx-child connect status`), so a restarted Child reports its recorded link instead of
   `detached`. Owned `failed`/`uncertain` links are detached too, and a detach counts only when it answers `detached`.
6. P2 tests. The cleanup orchestration is a function over an effects trait (`goat2-host-ports`), unit tested with paused
   time and pending effects (Child hangs, Home hangs, both). Two-host tests add: leave-only plan where the machine vanishes
   when the cleanup starts (real Pen path, `remote_online = false`) and the decommission still completes (the hub revokes
   it from Pen), drain of an offline machine still failing as before, retry after a failed stage (revoked entry not
   revoked twice), abort before the stage (no cleanup), a pre-change record (no cleanup), caches-only plan (no cleanup),
   forget-only plan (cleanup at `fleet_forget`), hostile reasons (`ocx_data_` + 40 `a`) kept out of answers, records
   and traces. host-service: ledger unit tests and the live `ocx` calls against a fake `ocx` (argv, null stdin, scrubbed
   environment, scratch home). Also run `fleet_forget_6212_removes_learner_and_keeps_voter` (control-runtime).

## Plan review r2 (REVISE: r1 #2, #4, #5 resolved; 2 P1) and dispositions

1. P1 a retry must not pick new targets. The first cleanup attempt of a decommission freezes, in its stage receipt and
   before any side effect (one record write, `data.opencodex.frozen`): the ledger entries of the machine (possibly
   none) and the Child link id the machine reported to its owner (when it answered). Every retry uses only that frozen
   set: a ledger entry added later (a new generation GOAT issued meanwhile) is never revoked by this decommission, and a
   Child that now reports another link id than the frozen one is left alone (`replaced`). A ledger entry is eligible only
   when it names the record's pinned Pen node (`penNodeId` is required in the ledger), so a device id reused by another
   Pen node never matches. The Home's row must still be a lease of the frozen instance id and generation.
2. P1 Windows discovery. `runtime_install_windows::native_command` (every native runtime probe, the Windows OpenCodex
   probe and the final `ocx` argv) scrubs the host runtime environment itself; the local `sh` probe does too. Tests
   check the scrubbed keys on both command builders.
- Empty ledger short-circuits before any probe or `ocx` call (`none`); `ledger_unreadable` is distinct; no alias
  fallback; no capability is advertised for the Home side.
- P2 tests added to the list: abort while the cleanup stage runs, a replacement generation recorded between attempts
  (not revoked on retry), and `GOAT2_CONTRACTS_BLESS` generation checked by `cargo test -p goat2-contracts --test generated`.

## Implementation (as built)

| Layer | Path | What |
|---|---|---|
| contract | `crates/goat2-contracts/src/machine_decommission.rs` | `MachineDecommissionRecord.opencodexCleanup` (optional bool; TS and schema regenerated) |
| fleet | `crates/goat2-fleet/src/decommission.rs` | `retires_machine`, `opencodex_cleanup_stage`; `new_record` sets the flag |
| ledger | `crates/goat2-host-service/src/service/opencodex_home_links.rs` | links GOAT issued on this Home, pinned to device and Pen node; reader and `record_issued` (the sender, next PR, writes it) |
| hub `ocx` | `crates/goat2-host-service/src/service/fleet_updater/live_backend_home.rs` | `ocx link status --json`, plain `ocx link revoke --link-id <id> --json`, argv only; `native_command` and the probe's `sh` scrub the host runtime environment |
| Child | `crates/goat2-host-service/src/service/opencodex_child_link.rs`, `crates/goat2-host-ports/src/opencodex_child_link.rs` | `restored_status`: status after the one-time restore |
| cleanup | `crates/goat2-host-ports/src/control/decommission_opencodex.rs` | freeze, Child status/detach, Home revoke, budgets, known refusal tokens, summary |
| hub | `crates/goat2-host-control-runtime/src/control/decommission/{opencodex.rs,stages.rs}`, `decommission.rs`, `gate.rs` | real `opencodex_child_link` call (capability-checked), hooks, freeze into the record, `run_stage` wiring, dry-run disclosure, approval text |

No line in `goat2-host-core` (`host-core-src-lines` 91490 / 91495, as on the base).

## Verification proofs (this lane, macOS arm64, head of this branch)

- Red first, behavioural: the seams and the two-host tests were committed before the wiring; on that commit
  `cargo test -p goat2-host --test pen_links_two_hosts fleet_decommission` ran 23 tests: 10 of the 11 new OpenCodex tests
  FAILED (no cleanup ran: missing `opencodex` stage data, no Child call before the finalizer), the eleventh (old record,
  drain-only plan) is a negative guard. After the wiring: 23 passed.
- Unit: `goat2-host-ports` `decommission_opencodex` 11 (paused time: hanging Child, hanging Home, retry on frozen
  targets, freeze failure, refusal tokens); `goat2-fleet` decommission 10; `goat2-host-service` ledger 3, the scrubbed
  command builders, a fake `ocx` run through the real probe (argv, null stdin, only `{"linkId"}` counts), the restarted
  Child's status.
- `fleet_forget_6212_removes_learner_and_keeps_voter` (control-runtime) passes; control-runtime lib 12 passed.
- clippy `-D warnings` on goat2-contracts, goat2-fleet, goat2-host-service, goat2-host-ports, goat2-host-control-runtime,
  goat2-host (all targets); `cargo fmt --all --check`; `node scripts/check-ratchets.ts`;
  `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings); `git diff --check`.
- NOT RUN: Windows and Linux (the Windows `ocx` path shares `native_command` with the existing Windows probe), a live
  decommission against a real OpenCodex Home and a real attached Child (the Home-side attach sender is the next PR; until
  it lands the ledger is empty and the Home step reports `none`), CI.

## Open gaps

- The Home-side attach sender (next PR) writes the ledger with `record_issued` right after `ocx link issue --ephemeral`
  answered, and should refuse to issue for a machine with a decommission in flight.
- Another Home's links to a decommissioned machine expire with their lease (OpenCodex sweep); `machine.forget` and
  `MachineForget` are unchanged.

## Code review r1 (Astra 6.3 high, REVISE: 4 P1, 4 P2) and dispositions

1. P1 a later first answer could detach a newly attached link. The first attempt freezes the Child target whatever it
   got: the link the machine reported, or none (no answer, a refusal, not attached). A later attempt detaches only that
   link; any other owned link is `replaced`. Unit test `a_retry_acts_only_on_its_frozen_targets` (first attempt
   unreachable, retry sees an owned link: no detach, no revoke, no rewrite).
2. P1 frozen targets lost or guessed. They are written once (only when nothing was frozen) and never rewritten; every
   outcome carries them on. Stage data holding `opencodex.frozen` that does not read back as well formed is
   `Previous::Unreadable`: nothing is asked or changed (`not_run`, `frozen_unreadable`) and the raw value is kept as it
   is. Tests `unreadable_earlier_targets_change_nothing_and_are_kept`, `nothing_changes_when_the_targets_cannot_be_kept`.
3. P1 device only. The real call requires the answering peer to be the record's device on the record's pinned Pen node
   (`peer_node_id`), else nothing is sent (`identity_changed`); a record without a Pen node asks nothing. Two-host test
   `a_device_answering_on_another_pen_node_is_never_asked` (real Pen path).
4. P1 ledger I/O. The ledger is capped (512 links, 256 KiB; larger is unreadable, a full one refuses `ledger_full`), read
   and written on a blocking thread under `LEDGER_WAIT` (5 s), settled links are forgotten in one write
   (`remove_all`), and past the Home budget no revoke starts (`past_the_home_budget_no_revoke_starts`).
- P2: the RPC deadline is the Child budget (90 s), not the dispatch default; a Home row without a link id makes the
  answer unreadable (never `gone`); instance ids shaped like a link key are refused in the ledger and in frozen data; the
  abort test releases the Child only after the abort is recorded (no timing window).
- Pre-existing flake (not this change): `fleet_decommission::it_waits_for_the_last_run_then_tears_down_leaves_and_forgets_on_its_own`
  fails about half the time when its file's group runs in parallel (`!worktrees.exists()`: B's `worktrees` folder comes back
  after B removed it). Reproduced on untouched `origin/goat2` `e0eb4f4b06`: 3 of 5 runs of
  `cargo test -p goat2-host --test pen_links_two_hosts fleet_decommission` failed there; it passes alone.

## Code review r2 (REVISE: r1 fixes verified; 1 P1) and disposition

- P1 a failed first freeze could later read as a first attempt. Any `opencodex` summary already in the stage's data
  without targets that read back well formed is `Previous::Unreadable`: nothing is asked or changed by that decommission
  any more (fail closed; another Home's lease expires on its own). A failed first freeze and an unreadable value both keep
  only the marker `"frozen": "unreadable"`, never the value itself. Test
  `nothing_changes_when_the_targets_cannot_be_kept_and_no_retry_acts_either` (freeze fails, the stage keeps that summary,
  a resume finds a replacement link attached and recorded: no call at all).
- P2: the dry run reads the ledger on a blocking thread under `LEDGER_WAIT`; a ledger write the next read would refuse
  (over 256 KiB) is refused (`ledger_full`, test `a_write_the_next_read_would_refuse_is_refused`); a Home row whose id is
  not a link id makes the answer unreadable.

## Code review r3 (REVISE: r2 fix verified; 1 P1) and disposition

- P1 a restart or a lost save between the stage's start and the kept targets. The call that starts the cleanup's stage
  for the first time (its receipt has `attempts == 0`; a resume resets `failed` to `pending` but never `attempts`)
  writes the marker `opencodex.frozen = "unreadable"` in the same record write that marks the stage running; only that
  call looks targets up (`Previous::for_attempt`). Every other call acts only on kept targets, and on nothing when there
  are none (no summary, or the marker). Two-host test
  `a_stage_resumed_after_a_restart_mid_cleanup_never_looks_targets_up_again` (stage `running`, `attempts = 1`, no
  data or the marker, a replacement link attached and recorded: no call). Mutation proof: with the earlier rule
  (`from_stage_data` alone) that test FAILED (the replacement `lnk_…bb` was detached and revoked); restored, it passes.

## Code review r4: APPROVE at `e21ccf7fe7` (0 P0 / 0 P1)

- r3 P1 resolved: the marker and the running transition are one record write; `first_cleanup` is passed only after it
  was saved; a resumed stage without kept targets runs no effect.
- Open P3 (fix forward): the restart test builds the interrupted record by hand; it could also assert the on-disk
  `running`, `attempts = 1` and marker while `ChildMode::Gate` holds the Child, to pin the production write.
- After the approval, one test-only gate fix: the hanging fake revoke in the unit tests never ends instead of sleeping
  (`check-discipline` `test-fixed-sleep`).

## Final verification (head of this branch, merged with `origin/goat2` `b5c059e702`, macOS arm64)

- `cargo test -p goat2-host --test pen_links_two_hosts`: 62 passed (13 OpenCodex cleanup tests, 12 existing decommission
  tests); `-p goat2-host-ports --lib -- decommission opencodex_child_link` 17 passed; `-p goat2-host-service --lib --
  opencodex fleet_updater decommission` 159 passed (1 ignored, existing); `-p goat2-host-control-runtime --lib` 12 passed
  (`fleet_forget_6212_removes_learner_and_keeps_voter` ok); `-p goat2-fleet --lib decommission` 10 passed;
  `-p goat2-contracts` all passed (generated TS and schema current); `-p goat2-host-core --lib opencodex_child_link` 1
  passed; `pnpm -C packages/contracts-rs typecheck` exit 0.
- clippy `--all-targets -D warnings` on goat2-contracts, goat2-fleet, goat2-host-service, goat2-host-ports,
  goat2-host-control-runtime, goat2-host: clean; `cargo fmt --all --check`; `node scripts/check-ratchets.ts` exit 0
  (`host-core-src-lines` 91492 / 91495, no host-core line from this change); `node scripts/check-discipline.ts
  origin/goat2 HEAD` 0 findings; `git diff --check` clean.
- NOT RUN: Windows and Linux; a live decommission with a real OpenCodex Home and an attached Child (the attach sender that
  writes the ledger is the next PR); CI (opt-in labels are the coordinator's).
