# FLEET-WIRE-3-LIVE-HEADS-UI: #4502 live heads as rows on Mobile and Web

## Goal
Every online peer's `running` and `needs_you` threads, from the host's live heads (#4502, `FleetMachine.liveHeads` /
`FleetMachineSummary.liveHeads`), list as rows in the Web sidebar's status view and on Mobile Home with no card link
open. A loaded full card (Web) or shell (Mobile) always wins over its head, a row opens the remote thread through the
existing remote-open path, and hosts before #4502 behave as before.

## Baseline & Audit Evidence
Baseline `origin/goat2` `6198134b1d` (#4502; #4497, #4495, #4493 and #4492 before it).

- packages/goat2-client/src/fleet.ts `fleetMachineOfSummary` rebuilt each machine without `liveHeads`, so the compact
  summary feed (Mobile, client-runtime `FleetInterestSession`) never carried them; `sameFleetMembers` ignored them, so a
  heads-only change (a status flip with unchanged totals) was never republished.
- Web's `subscribe_fleet` snapshots already carried `liveHeads` raw (`orderFleetMachines` spreads each machine), but
  nothing read them: the status view listed loaded cards only.
- Web open path for a machine-scoped key with no card: `useThread` holds focus+open interest through `keyMachine` and
  ThreadMode renders `RemoteThreadPending` until the card arrives (apps/web/src/host/HostProvider.tsx `useThread`,
  apps/web/src/threads/ThreadMode.tsx). Mobile opens `{transport environment, encodeRemoteMachineThreadId}`, the id a
  loaded remote shell has.
- Observed red (commit `0ea2fff974`): @goat2/client fleet.test.ts 2 failed (liveHeads dropped; heads-only flip compared
  same); client-runtime fleetInterest.test.ts 1 failed (published liveHeads undefined); the Web and Mobile projection
  modules did not exist.

## Decisions
- One shared wire scenario, `@goat2/client/testing/fleetLiveHeads` (unlinked busy peer with a needs-you head, a running
  head and its subagent; an offline peer; a reading-only delta; link attached; heads moved on; a host before #4502),
  replayed by @goat2/client, client-runtime, Mobile and Web, each asserting the same rows per step.
- `fleetLiveHeadsOf` takes a digest whole or not at all. `fleetLiveHeadRows` lists online, uncached peers only; never
  this machine, and nothing when the local machine is unknown (its own threads would list twice). A subagent whose parent
  is live on the same machine folds into the parent's row and lifts it to needs-you; a parent cycle lists each head.
  Order: needs-you, newest 30 s bucket, nodeId, threadId (code units). `sameFleetMembers` compares `contentHash`.
- Web: live rows follow the card rows of Needs you and Running and share their Show more paging; header counts add live
  rows only for machines without host ThreadCounters (a host-counted machine's counts already cover them). The rows show
  in the status view over the whole list only (a head carries no project). `ThreadSidebarList` stays under 1000 lines
  through one `useStatusFleet` hook.
- Mobile: Home lists the rows under "Other machines" next to the bots fold (existing catalog strings only); a machine two
  hubs relay is listed once, a directly paired machine never, and the machine filter narrows them.
- No new wire frames or round-trips: both clients read the fleet feed they already subscribe to.

- Review round 1 (Codex gpt-6.1-terra xhigh, request changes, 2 P1, 1 P2), red first in `8b0a403cd0`, fixed in
  `db97ef9646`:
  - P1: folding ran before the loaded-card check and tested only the root, so a loaded child listed again under its
    parent's head, and a loaded parent swallowed a needs-you child. Loaded heads are now dropped before folding.
  - P1: Mobile deduplicated per node before the machine filter and before checking for usable heads, and checked loaded
    shells only on the current hub. Loaded threads are now keyed by machine and raw id across hubs, and each peer is
    listed through the first hub the filter keeps that holds usable heads.
  - P2: live rows past a section's first page dropped the open thread's row; it is now kept, as `windowRows` keeps the
    route's card row (GOAT 1 `settledLaunchShelf.ts` keeps the route root outside the page the same way).
- Mobile Home hides live rows under a project filter, as Web does (`7a9480a72f`).
- Review round 2 (same reviewer, request changes, 1 P1, 1 P2), red first in `12ff7a3d14`, fixed in `d5bbaaf8eb`:
  - P1: on Mobile a shell loaded only through hub A suppressed hub B's head while the machine filter selected the peer
    through B, and the list hid A's shell, so the thread vanished. A shell now counts as loaded only when Home lists it
    (not archived, inside the filter by `threadMachineKey`, as threadListV2 filters), and a hub's own key lists no peer
    rows (the list shows none there either).
  - P2: Show more promised a row already listed (the open row past the page). It now counts the rows one more page
    lists, as `windowRows` does.
- Screenshots: an isolated browser render of the status view did not load the v1 sidebar's Tailwind utilities, so it
  did not show the real look; the PR carries `ui-screenshot-waived` (owner-authorized for this lane) and says the
  change adds visible rows.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fleet_wire3_live_heads_ui` | FLEET-WIRE-3 lane | TS client, Mobile and Web live head rows | see PR (2026-12-08) |

## Verification Proofs
On `d5bbaaf8eb` (macOS, sequential runs): @goat2/client `vitest run` 180 passed; client-runtime `vp test run` 5121
passed; Mobile `vp test run` 7874 passed, 1 skipped; Web `vitest run --project unit` 5483 passed, 1 skipped; typecheck
of @goat2/client, client-runtime, Mobile and Web exit 0; `pnpm run check:ratchets` exit 0;
`node scripts/check-discipline.ts` 0 findings; `pnpm run check:i18n` 0 new hard-coded strings; `git diff --check` clean.

NOT RUN: Web `--project browser` suite, simulator or device runs, the cross-platform full CI (`ci-full.sh`, coordinator).

## Open Gaps
1. Web lists live rows in the status view only; the default activity view (Priority / active rows) does not show them yet.
2. A pending Web thread opened from a live row names its machine by node id until a card of that machine arrives
   (`keyMachine` reads names from loaded cards, not the fleet feed).
3. Heads carry no project, so a project scope hides them on Web and Mobile.
4. Mobile counts a loaded shell against a head when Home's archive and machine filters list it; Home's other hiding
   rules (subagents outside coding bots, side chats, hidden bot threads; threadListV2.ts) are not modeled, so such a
   loaded but unlisted shell still hides its head (narrow verification after review round 2, approve).
