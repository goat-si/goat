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

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fleet_wire3_live_heads_ui` | FLEET-WIRE-3 lane | TS client, Mobile and Web live head rows | see PR (2026-12-08) |

## Verification Proofs
See the PR description for commands and results on the final head.

## Open Gaps
1. Web lists live rows in the status view only; the default activity view (Priority / active rows) does not show them yet.
2. A pending Web thread opened from a live row names its machine by node id until a card of that machine arrives
   (`keyMachine` reads names from loaded cards, not the fleet feed).
3. Heads carry no project, so a project scope hides them on Web and Mobile.
