# Mobile on GOAT 2: unwired IPC and stale polling (Wave-G)

## Goal

A phone connected to a GOAT 2 host can use MCP Apps, open Memory from every entry point, see true
computer use readiness and the emergency stop, and gets live pull request checks without polling
while the app is backgrounded or the screen is hidden.

## Baseline & Audit Evidence

Baseline `origin/goat2` @ `3d5b73bc3f` (2026-12-08). Six reported defects, each re-read on the baseline:

| Id | Status on baseline | Evidence (read on `3d5b73bc3f`) |
|---|---|---|
| MOB-BOT-INGEST | already fixed, skipped | `packages/v1/client-runtime/src/goat2/botChannelMethods.ts:373` registers `channel.ingest` (landed `68fbd25230`); `botChannelMethods.test.ts` 8 passed (observed) |
| MOB-ATTACH-INDEX | already fixed, skipped | `threadMethod.ts:724-754` indexes `screen_cell` images, `htmlRender`, `mcpApp` and tool image blocks; answer attachments do not exist on the GOAT 2 wire (`commandMethod.ts:937-953` refuses them visibly) |
| MOB-MCP-APPS | confirmed | `state/mcpApps.ts` calls four `mcpApps.*` methods; nothing in `src/goat2/` registers them; the host takes `mcp_app_request` from phones |
| MOB-MEMORY-ROUTE | confirmed | `SettingsMemoryRouteScreen.tsx:133` and `CommandPalette.tsx:352` gate on `supportsMemoryProtocol`, never true for a GOAT 2 config (`session.ts:1059-1110`) |
| MOB-CUA-ESTOP-READINESS | confirmed | `session.ts:535-568` (`toV1CuaHostStatus`) sets no `readiness`, so `computerUse/readinessSteps.ts:423` is never ready; `goat2PhoneCapabilities.ts:39-60` returns `[]` with no session |
| MOB-POLL-AND-PR-SYNC | confirmed | polling not gated on app state (`usePullRequestLiveChecks.ts`, `useReviewGuide.ts`, `SettingsHubNodesRouteScreen.tsx:216-222`); `prMethods.ts:525` refresh stream emits once and never pushes |

## Decisions

- Memory stays off `capabilities.memory` in the GOAT 2 config: setting it would route the v1
  `memory.*` RPCs (`rpc/client.ts:403`), which GOAT 2 does not serve. Mobile gates on
  `supportsMemoryProtocol` or a GOAT 2 host advertising `host_memory` instead.
- MCP App requests for a thread on another machine are refused before sending: the
  `mcp_app_request` frame has no machine field. The v1 error has no matching reason, so it uses
  `provider-unsupported` with a clear message.
- Computer use readiness claims only what the host's permissions answer proves. A `ready` answer
  comes from a permissions probe (`crates/goat2-host-cua/src/cua/status.rs:427-431`), so the helper
  stays unconfirmed and capture pending (review R1 P1). A ready Mac with both grants on shows "checks
  itself again before the next agent"; Linux and Windows ready hosts are not shown as ready.
- PR checks reads ask the host for fresh data unless a refreshed detail is under 15 s old (GOAT 1
  keeps checks for 15 s against a 60 s detail cache). The refresh stream follows
  `pull_request_refreshes` when `host_status.threadPrTracking` is set and the host serves
  `pull_request_get`; otherwise it keeps the single revision.
- `subscribeGoat2PullRequest` stays unregistered: no v1 method streams one PR's detail.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_wave_g_mobile_unwired_ipc` | Wave-G | client-runtime `src/goat2/**`, `apps/mobile/**` | `1d0bd5e822`, R1 fixes `17dce91721` |

## Verification Proofs

Observed on this branch (Linux):

- Red first, each new test failed on the baseline for the stated reason, then passed: `mcpAppMethods.test.ts`
  (5 failed "method not supported", then 6/6), `prMethods.refresh.test.ts` (5 failed, then 7/7),
  `cuaHostStatus.test.ts` (readiness undefined, then 10/10), `goat2PhoneCapabilities*.test.tsx`
  (loaded-empty latch and the post-unmount retry, then 7/7), `useForegroundInterval.test.tsx` and the
  polling callers (timers armed in the background, then green), `memoryReachability.logic.test.ts` and
  the GOAT 2 Settings rows (Memory row missing, then green).
- `packages/v1/client-runtime`: `pnpm exec vp test run` -> 461 files, 5142 tests passed (on `1d0bd5e822`).
- `apps/mobile`: `pnpm test` -> 810 files, 7887 passed, 1 skipped (pre-existing) (on `1d0bd5e822`); the R1 fix files reran green on `17dce91721`.
- Review: Terra xhigh R1 CHANGES (1 P1 readiness overclaim, 1 P2 retry after unmount), both fixed; R2 APPROVE on `17dce91721`.
- `pnpm -r typecheck` -> every package done, no errors; `pnpm check:ratchets` -> pass.

NOT RUN: `GOAT Dev iPhone` simulator before/after (Linux machine, no simulator); a live phone against a
real GOAT 2 host; a render test of the command palette's memory probes.

## Open Gaps

- Linux and Windows GOAT 2 hosts in the `ready` state still read as not ready on the phone: the host
  reports no capture or tree proof. Next step: the host reports those proofs (or a proven-on-start
  signal) in `computer_use_permissions`.
- The memory entry points read `goat2.phoneCapabilities` through their own small hook: importing
  `useGoat2PhoneCapabilities` pulls the connection runtime into eight test harnesses. Unify once those
  harnesses mock it.
- On GOAT 2 the hub screen still shows the host status read error notice; only the polling stops.
