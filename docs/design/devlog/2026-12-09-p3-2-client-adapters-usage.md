# 2026-12-09 P3-2: @goat2/client adapters on web Usage, Settings and client-runtime

Base: origin/goat2 `324369849ad` (P3-1 #4602 `d956580464b` landed before it). Branch
`goat2_part3_p3_2_client_adapters_usage`.

## What changed

- `apps/web/src/settings/scopedHostSettings.ts` re-exports `DEFAULT_HOST_SETTINGS` and
  `DEFAULT_TEXT_GENERATION_MODEL_SELECTION` from `@goat2/client`. The hand-kept web copy lacked 15 fields:
  `computerUseEnabled`, `cuaStrictInputGuards`, `showAgentCursor`, `cursorNameLabel`, `cursorWindowBorder`,
  the six `memory*` fields, `automaticGitFetchInterval`, `tailscaleProxyRouting`, `cliProxyEnabled` and
  `pullRequestWatchPolicy`.
- `apps/web/src/host/client/fleetUsageFeed.ts`: one `subscribe_fleet_usage` per HostClient, sent only while a view
  watches and `host_status.fleetUsage` is true; folds frames with `applyFleetUsageFrame`; resubscribes on a seq gap;
  keeps readings while disconnected; a refusal is retried only on a new connection. Hooked into `state.ts`,
  `connection.ts`, `frames.ts` with one line each and `watchFleetUsage` in `feeds.ts`; `hostClient.ts` unchanged.
- `apps/web/src/usage/usageSources.ts` (logic moved out of `UsageMode.tsx` first, unchanged, so the red test failed on
  behavior): an offline machine, or one whose own provider feed is not live yet, gets its last fleet usage readings
  with `state` and `lastSeenAt`. Before, `entries` was `null` for every offline machine.
- `packages/v1/client-runtime/src/goat2/usageMethods.ts`: `subscribeGoat2FleetUsage` as session method
  `goat2.subscribeFleetUsage`; `wire.ts` gains `fleetUsage()` from `host_status`. `session.ts` untouched (6A-4).
- Fake host scene `?fake=usage-fleet-offline` serves the feed with an offline Mac Studio.

## Review

- Round 1 (Codex gpt-6.1-terra xhigh, `30f6218`): FAIL. P1: selecting the offline machine still showed only the offline
  notice, hiding its cached readings. P2: `live` stayed true during a resync and after support was withdrawn; every row
  without `lastSeenAt` was taken as this host; synthesized reading entries could join the inferred same-account
  merge as "native" readings.
- Fixed in `1b84a5f`: `V1UsageScreen` renders the cached readings under the offline notice (UI test in
  `AccountQuotaDistribution.test.tsx`); `live` drops on resync / support off; the host row is matched by node id once
  the fleet names this machine; `entriesFrom: "fleetUsage"` keeps cached readings out of the inferred merge.
- Round 2 (`1b84a5f`): PASS, no P0/P1. Its P2 (before the fleet names this machine, a second row without
  `lastSeenAt` was dropped) is fixed forward: only the first such row is this host.

## Red first

All failed before the fix, for the stated reason: `scopedHostSettings.test.ts` (missing `computerUseEnabled`),
`usageSources.test.ts` (offline entries `undefined`, feed-only machine missing), `fleetUsageFeed.test.ts` (module
absent), `usageMethods.fleetUsage.test.ts` (method absent).

## Verification

- `apps/web` vitest `src/usage src/settings src/host src/providers` + `generalSettings.test.tsx`: 1279/1280; the one
  failure (`ProvidersMode.drag.browser.test.tsx`) fails the same with this change stashed.
- client-runtime vitest `src/goat2`: 555/555.
- `@goat/client-runtime` typecheck green; `@goat2/web` tsc green except `src/app/Workspace.tsx` (identical to base).
- `pnpm check:ratchets`: seam audit IMPROVED (subscribe_fleet_usage, fleet_usage, fleet_usage_delta wired); fails
  only on 3 orphan exports in `apps/web/src/bot-home/botChatTabs.ts` from base #4568.
- `node scripts/check-discipline.ts`: 0 findings.
- GOAT `screen.tab()` on the fake scene: before "머신 2대 · 계정 0개", Mac Studio readings absent; after
  "머신 2대 · 계정 2개" with Mac Studio's Codex and Claude windows.

NOT RUN: `scripts/pr-evidence-upload.sh` (GOAT screen.run returns screenshots as image blocks only; no file export).
NOT RUN: full `cargo` / Rust checks (no Rust changes).

