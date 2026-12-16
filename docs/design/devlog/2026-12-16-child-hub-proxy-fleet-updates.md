# Child (non-Hub) fleet updates through the Hub (Option C), ghost SSH probes, sign-in-needed auto-updates

## Goal

On a machine that is a Pen member but not the Pen Hub (a Child, e.g. a travel laptop), the Update dialog
(App & servers, Runtimes) shows `This machine` at once and the rest of the fleet as the Hub sees it, and
applies remote rows through the Hub. The Child never dials its siblings for the dialog. A Hub that is
offline, slow or too old gives one calm notice, never one error per sibling. The Hub and a standalone
machine behave exactly as before. Two fixes ride along: a Pen member whose `goat2-pen-*` SSH alias is not
configured here is never probed over `ssh` (no `Could not resolve hostname`), and an automatic runtime
update that needs a person (`[unauthenticated]` Cursor Agent) no longer turns the machine's whole
automatic-update line into `Automatic update failed`.

## Baseline & Audit Evidence

Baseline: `goat2` at 1a4c72e018 (2026-12-16). Inferred from reading code at that commit:

- `crates/goat2-host-core/src/core/host_open.rs:404` feeds every `links.bound_members()` into the
  fleet backend whatever `PenLinks::pen_hub_state()` says, so a Child's dialog probes every sibling.
- `crates/goat2-host-service/src/service/fleet_member.rs:151` starts `probe_single_target` (SSH) beside
  the Pen report for every non-Windows member that has not said it applies itself; on a Child whose
  `~/.ssh/config` has no Pen 2 include, `ssh goat2-pen-<name>` fails with `Could not resolve hostname` and
  `live_backend_ops.rs:102-128` words it as `GOAT server unavailable or status invalid`.
- `crates/goat2-host-service/src/service/auto_update_runner.rs:381-388` pushes a `needs_person`
  failure (`runtime_update_failure.rs`, #6144) into `failed`, so the round's outcome is `Failed` even
  when every other runtime updated.
- Peer RPC already carries `fleet_update_report` / `fleet_update_apply` (#4264, #4750);
  `FleetUpdater` already sends a self-applying member its rows in one request (`members.rs`).

## Decisions

- Owner chose Option C plus common fixes 1 and 2 (2026-12-16), and asked to keep it as simple as GOAT
  Mobile's model: the Hub is the single fleet reader and updater; the Child shows its own rows plus the
  Hub's view and forwards remote applies to the Hub.
- The Hub is one more fleet target on the Child. In Child mode (`MemberReader::fleet_role()` is
  `Child { hub }`) the check's targets are `local` plus the Hub target only; the Hub target's probe asks the
  Hub for its whole fleet check (`fleet_update_report` with `fleet: true`) and keys the Hub's own `local`
  rows to the Hub target, keeping sibling rows as the Hub keyed them. Caching, the soft budget,
  `checkingMore` and sorting are the existing check's. A check pinned to `hosts: ["local"]` never asks the Hub.
- The Hub drops the asking machine's own rows before answering, so `This machine` never shows twice.
- Every selected remote row goes to the Hub in one `fleet_update_apply` with `fleet: true`, through the
  existing member batch: a row on the Hub itself goes as `local:<x>`, a sibling's row keeps its id, and the
  answer is keyed back by that exact id. The Hub runs its own `apply_with`: Hub-first, OpenCodex Home before
  Children, its `fleet-rollout.json`, its idle gate. Rows are routed by the exact ids of the Child's check,
  never by alias.
- The Hub forwards a proxied apply only to itself and its bound Pen members, never to the asking machine and
  never to a host named only in its `~/.ssh/config`.
- A retry of one machine on the Child records the Hub's whole answer but returns only that machine's rows,
  so the dialog's per-host merge never duplicates siblings.
- The Hub's own rows carry `isHome` (`FleetServerUpdateEntry.is_home`), so the dialog shows them as the Hub
  and never holds them behind its Hub-first guard.
- A Child whose Hub binding is still pending is a Child too: it shows itself and one `hub_unreachable`
  notice, and never dials its siblings.
- Loop-proof: a machine serves `fleet: true` only while it is the Pen Hub (`fleet_role() == Hub`); a Hub
  never forwards (its role is never Child). Authorization is unchanged: `PeerCapability::RemoteUpdate`
  (full peers). Phone read-only rules are untouched (a phone only sends `hosts: ["local"]`).
- New capability `fleet.update_hub/1`: the new fields go only to a Hub that advertises it; an older Hub is
  one `hub_too_old` notice. An unreachable or slow Hub is one `hub_unreachable` notice.
- Ghost SSH: before the SSH fallback for a Pen member, the backend asks `ssh -G <alias>` whether this
  machine's ssh config routes the alias (a `ProxyCommand`/`ProxyJump` or a different `HostName`). When it
  does not, the member's own report decides; no `ssh` process is started.
- Sign-in-needed: `needs_person` items go to a new `FleetAutoUpdateState.needsPerson` line; the
  outcome comes from the other items only (`Updated` when they updated, `UpToDate` when nothing else was
  due). A later round that holds such an item as given up keeps it on that line; an item given up after
  repeated failures stays `Failed`.
- Plan review (gpt-6.3-astra, round 1, 2026-12-16): NEEDS-CHANGES with five P1s (real Hub held behind the
  Child by Hub-first rules; mixed Home/Child ordering through a member batch; alias routing; whole-Hub reply
  on a targeted retry; `needsPerson` on later rounds and in the hand-written client parser). The decisions
  above and the apply order below resolve them.
- Code review (same reviewer, round 2 and last, on `b41e307240`): round-1 P1s confirmed fixed; two new P1s fixed
  in the follow-up commit. (1) A Hub that answered `AlreadyCurrent` on an older release no longer lets this
  machine's newer server run: the Hub's reported version must reach this row's version
  (`fleet_hub.rs` `local_server_block`, test `a_hub_current_on_an_older_release_holds_this_childs_newer_server`,
  failing before the fix). (2) A Child that is an OpenCodex Home also reads the activity of machines linked to
  it but not yet to the Hub (`FleetUpdater::members_outside_hub_view`, used by `auto_update_runner.rs`), so a
  busy Child missing from the Hub's view is never read as idle. P2s fixed forward: a Hub notice's Retry checks
  the whole fleet again (`retryScope`), and the dialog's Hub-first guard follows the remote Hub on a Child
  (`isHubUpdatePending`).

Wiring (4 layers):

| # | Layer | Piece | Where |
|---|---|---|---|
| 1 | contract | `FleetHostErrorReason` `hub_unreachable`, `hub_too_old` | `crates/goat2-contracts/src/fleet_update.rs` |
| 2 | contract | `FleetAutoUpdateState.needsPerson` | `crates/goat2-contracts/src/fleet_update.rs` + generated TS |
| 3 | contract | `fleet.update_hub/1`; `fleet`/`force` on `FleetUpdateReport`, `fleet` on `FleetUpdateApply` | `crates/goat2-host-peer/src/peer.rs`, `rpc/body.rs` |
| 4 | service | `FleetRole`, `MemberReader::fleet_role/hub_report/hub_apply` | `crates/goat2-host-service/src/service/fleet_member.rs` |
| 5 | service | Child-mode target set (local + Hub) | `fleet_updater/check.rs` |
| 6 | service | Hub probe and row keying (pure) | `crates/goat2-host-service/src/service/fleet_hub.rs` |
| 7 | service | Hub batch wire ids and `hub_apply` | `fleet_updater/members.rs` |
| 8 | service | Hub serving: `hub_report` (drops asker), `hub_apply`, both refuse unless Hub | `fleet_hub.rs` |
| 9 | service | `FleetBackend::ssh_route_configured` (`ssh -G`) and skip | `live_backend.rs`, `fleet_member.rs` |
| 10 | service | `needs_person` out of `failed` | `auto_update_runner.rs` |
| 11 | host | `PeerMemberReader` role from `pen_hub_state()`, hub RPCs | `crates/goat2-host-core/src/opencodex_child_sync.rs` |
| 12 | host | RPC clients take the Hub flag, handshake reads the cap | `remote_dispatch/peer_ui.rs`, `peer_handshake.rs` |
| 13 | host | peer dispatch serves `fleet: true` through the service | `remote_dispatch/peer_dispatch.rs` |
| 14 | web | `hub_unreachable`/`hub_too_old` notices, `needsPerson` line | `apps/web/src/updates/MachineCheckNotices.tsx`, `AutoUpdateParts.tsx` |
| 15 | web | copy in 9 locales | `apps/web/src/i18n/translations/*/fleetUpdates.json` |

Apply order on a Child (`apply_via_hub`, one explicit sequence under the apply lock):

1. This machine's selected OpenCodex Home row, if any. If it fails, the remote OpenCodex Child rows are not sent.
2. One request to the Hub with every remote row.
3. This machine's server rows, gated on the Hub: skipped when the Hub's server row failed or waited, or when it
   updated (the Hub restarts onto it after answering); checked against the Hub's version when not selected.
4. This machine's OpenCodex Child row: skipped when a remote Home in the batch did not succeed, run against the
   Home's new version when it did.
5. The rest of this machine's rows through the normal local apply, whose own server restart comes last.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_child_hub_proxy_fleet_updates` | child-hub-proxy-updates lane | this entry | (open) |

Commit `b41e307240` carries the change (Rust by a gpt-6.3-astra worker, web, client and copy by the lane lead).

## Verification Proofs

Observed on `b41e307240` unless noted (local, macOS):

- RED before the fix: the new Rust tests (worker run, on the base behavior) failed on the base behavior (2 auto-update tests with the round
  `Failed` and Cursor folded into the detail; the peer body rejecting `fleet`; 6 Child/SSH tests including
  direct sibling calls from a Child and 2 unwanted SSH probes; a stale asker Home). The new web test file had 4 of
  5 tests failing with the web fix reverted (the Hub notices and the `needsPerson` line); the fifth (Hub row shown
  as the Hub) depends only on the host's new `isHome`.
- `cargo fmt --check` -> ok. `cargo clippy -p goat2-contracts -p goat2-host-peer -p goat2-host-service
  -p goat2-host-core -p goat2-host-ws --all-targets -- -D warnings` -> ok (worker run).
- `cargo test -p goat2-contracts -p goat2-host-peer -p goat2-host-service` -> 1664 passed, 1 ignored (live dry
  run) (worker run); lead rerun `cargo test -p goat2-host-service --lib -- fleet_hub fleet_member auto_update
  fleet_updater` -> 158 passed; `cargo test -p goat2-host-peer --lib fleet` -> 4 passed.
- `cargo test -p goat2-host-core fleet` -> 7 passed; `cargo test -p goat2-host-core
  mcp::remote_dispatch::security_tests` -> 7 passed; `cargo test -p goat2-host-ws
  phone_fleet_update_check_is_local_read_only` -> 1 passed (worker run).
- `node scripts/check-ratchets.ts` -> pass; host-core production lines 91476 / 91495 (+8). No `.dSYM` under
  `target/debug/deps`.
- `ssh -G -- goat2-pen-<name>` on a Mac without the Pen 2 ssh include prints only `hostname goat2-pen-<name>`:
  the route check reads that as no route, so no `ssh` process starts.
- Web: `pnpm --filter @goat2/web typecheck`, `pnpm --filter @goat2/client typecheck`, `pnpm lint:oxlint`,
  `pnpm check:i18n` (0 problems), `pnpm check:parity` (0 findings), `node scripts/check-discipline.ts`
  (0 findings), `pnpm --filter @goat2/client test` -> ok; `vitest run src/updates/` -> 123 passed;
  `node apps/web/scripts/check-entry-bundle.mjs` -> ok (first-frame with a terminal drawer 2,955,413 B gzip of
  2,960,000).
- Chromium (`apps/web/e2e/fleet-child-hub.spec.ts`, fake host): the Hub-proxied and Hub-offline dialogs in light
  and dark -> 4 passed; screenshots inspected (Hub row with its Home badge and selectable, one muted Hub notice
  with Retry on both tabs, `Waiting for you: Cursor ...` beside `Updated automatically`).

NOT RUN: `cargo test --workspace`, goat2-host facade integration tests, a live Child/Hub fleet over Pen 2, the
other OS, opt-in CI jobs (owner: Fast CI only for this PR).

## Open Gaps

- On a Child the dialog follows the remote Hub for its Hub-first guard, and this machine's own server row stays
  selectable beside the Hub's; the host skips it with the Hub-first reason when the Hub is not ready (step 3).
  Follow-up: hold that row on the web too while the Hub is behind.
- The automatic updater on a Child reads the fleet through the Hub too (one snapshot, one cache): a Child whose
  Hub is offline finds no OpenCodex Home and waits, where it used to probe the Home directly.
