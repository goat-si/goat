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

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_wave_g_mobile_unwired_ipc` | Wave-G | client-runtime `src/goat2/**`, `apps/mobile/**` | in progress |

## Verification Proofs

Pending.

## Open Gaps

Pending.
