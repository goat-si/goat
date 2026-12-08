# goat2-client slice 5: shared subagents, outbox, confirmation, and wire/frame utilities

## Goal

Fifth `@goat2/client` slice after the pilot (#4274), slice 2 (#4282), slice 3 (#4317), and slice 4 (#4367).
Unify the remaining pure GOAT 2 client projection and protocol utilities for **subagents**, **outbox /
accepted-request confirmation**, and **wire / frame helpers** between Web (`apps/web/src/host/`,
`apps/web/src/v1/seam/goat2/timeline/`, `apps/web/src/agents/`) and Mobile runtime
(`packages/v1/client-runtime/src/goat2/`) into `packages/goat2-client` (which depends only on
`@goat2/contracts-rs`, with zero React, Effect, React Native, or DOM dependencies).

Scope boundary:
- Touch only `packages/goat2-client/`, `packages/v1/client-runtime/src/goat2/`, `apps/web/src/host/`, direct
  consumers (`apps/web/src/v1/seam/goat2/timeline/`, `apps/web/src/agents/`), and this devlog.
- Do not touch `apps/mobile/src/` or `apps/mobile/package.json` (parallel lanes own mobile live-view and package
  manifest changes).
- Preserve all existing public exports and observable behavior across both Web and `client-runtime/goat2`.

## Baseline & Audit Evidence

Baseline `origin/goat2` at `183d04a2d7a` (2026-12-08; refreshed from `124cbe6f249` after audit, delta is 1 Rust
import gate in `crates/goat2-host-cua`). Measured across the three target surfaces:

### 1. Subagents (`childSubagentRows.ts`, `projectThread.ts`, `agents/project.ts` vs `threadProjectionSubagents.ts`, `threadProjection.ts`)

Already shared in `packages/goat2-client/src/childSubagents.ts` (slice 2):
- `parseChildCompletionWakeHeader`, `firstLine`, `validProviderSlug`, `mapChildSubagentStatus`,
  `mapChildNotificationOutcome`, `childSubagentTitle`, `delegatedTaskSummary`.

Measured remaining duplication & pure GOAT 2 logic:

| Concern | Web | Mobile (`client-runtime/goat2`) | Plan |
|---|---|---|---|
| Child completion wake classification (`from === "child"` + `reportedStatus !== undefined \|\| wakeHeader !== null`, status = `reportedStatus ?? wakeHeader?.status`) | `apps/web/src/v1/seam/goat2/timeline/projectThread.ts:455-462,604-606` (2 copies) | `packages/v1/client-runtime/src/goat2/threadProjection.ts:1034-1045` | **Unify** as `classifyChildCompletionWake` |
| Child wake title fallback (`cardTitle` -> `fallbackTitle` -> `childThreadId` -> `"subagent"`) | `apps/web/src/v1/seam/goat2/timeline/childSubagentRows.ts:221-233` (`resolveWakeTitle`) | `packages/v1/client-runtime/src/goat2/threadProjectionSubagents.ts:308-312` | **Unify** as `resolveChildWakeTitle` |
| Delegated-task notification source / outcome / coalesced summary (`DelegatedTaskWakeRecord`, `buildDelegatedTaskSource`, `combineWakeOutcomes`, `formatCoalescedWakeSummary`) | `childSubagentRows.ts:210-273` (multi-record coalescing) | `threadProjectionSubagents.ts:313-317` (single-record special case; exact match for 1-element array) | **Unify** in `@goat2/client` (`buildDelegatedTaskSource`, `combineWakeOutcomes`, `formatCoalescedWakeSummary`) |
| Subagent status taxonomy, terminal check, turn-item status mapping, `parseRunIdFromByItemId`, `resolveChildCardSubagentStatus` | `apps/web/src/agents/project.ts:28-38` (uses `AgentLifecycle` + `isFailedStartHold`) | `threadProjectionSubagents.ts:91-150` | **Move** pure phone status/mapping/card-status helpers to `@goat2/client`; keep Web's `AgentLifecycle` mapping local (divergences documented below) |
| Native subagent precedence tie-breaker (`lastSeq`, then `updatedAtMs`, then terminal over non-terminal) | `apps/web/src/agents/project.ts:146` | `threadProjectionSubagents.ts:500-504` | **Unify** as `isNewerSubagentRecord` (both Web and Mobile consume it) |
| Child draft fold (`child.started` / `child.reported` seq-guarded draft state) & card-vs-draft timing/status reconciliation | `childSubagentRows.ts:154-157` (zero/negative duration guard `startedAt >= completedAt`) | `threadProjection.ts:1238-1300` + `threadProjectionSubagents.ts:190-245` (`effectiveChildTimingAndStatus`) | **Move** generic `ChildSubagentDraft<At>`, `applyChildStartedDraft`, `applyChildReportedDraft`, `resolveEffectiveChildTiming`, and `shouldClearChildStartedAt` into `@goat2/client` |
| Native subagent candidate merge (`upsertNative`) | `agents/project.ts:131-175` (has `firstItemId`, `ordinal`, `advancesCurrentRun`) | `threadProjectionSubagents.ts:473-518` | **Move** pure `mergeNativeSubagentCandidate<At>` (generic over `At`) for `threadProjectionSubagents.ts`; share `isNewerSubagentRecord` with Web `agents/project.ts` |
| Instance-prefix driver inference (`driverNamedByInstance`) | `childSubagentRows.ts:347-369` | none | **Move** pure `driverNamedByInstance` to `@goat2/client`; keep Web's `childCardDriver` (depends on `ServerProviderEntry`) and React `useChildCardsForThread` in `childSubagentRows.ts` |

Recorded subagent divergences (NOT silently converged):
1. `resolveChildCardSubagentStatus` (phone) vs `agents/project.ts` (Web): phone maps `needs_you -> "waiting"`,
   `queued -> "pending"`, `fenced -> "interrupted"`, and does not check `isFailedStartHold`; Web maps
   `isFailedStartHold -> "failed"`, `needs_you -> "unknown"`, and computes `AgentLifecycle` (`queued | running | done | failed | interrupted | unknown`).
2. `acpRegistry` driver stringification: phone `engineDriverToString` returns `driver.acpRegistry.agentId`; Web
   `childSubagentRows.ts:389` returns `"acpRegistry"`; Web `projectionStore.ts:43` returns `JSON.stringify(driver)`.
   Each caller keeps its own formatting.
3. Coalescing: Web coalesces consecutive child wakes in the same run into one notification row; phone emits one
   notification row per child wake input (using the same single-record `buildDelegatedTaskSource` / `formatCoalescedWakeSummary`).

### 2. Outbox & Accepted-Request Confirmation (`apps/web/src/host/outbox.ts` vs `packages/v1/client-runtime/src/goat2/threadConfirmation.ts`)

Measured state:
- `apps/web/src/host/outbox.ts` (206 lines): pure send-first `Outbox` state machine (`OutboxStatus`,
  `OutboxTarget`, `OutboxEntry`, `OutboxStorage`, `memoryStorage`, `localStorageOutbox`, `Outbox`) depending only on
  `@goat2/client` (`StoragePort`, `loadStoredJson`, `saveStoredJson`), `@goat2/contracts-rs`
  (`parseModelUnavailable`, wire types), and 3 optional `recordSendTrace` calls (`outbox_before_persist`,
  `outbox_after_persist`, `target_gate`).
- `packages/v1/client-runtime/src/goat2/threadConfirmation.ts` (101 lines): pure LRU-bounded per-`(environmentId, threadId)`
  + `WeakMap` tracker of host-accepted `clientRequestId`s (from `input.accepted` lines) and thread follow-up modes
  that Mobile's outbox confirmation reads. Zero Effect / React Native / `@goat/contracts` imports.
- Both Web (`apps/web/src/host/client.ts:755,1881,1884`, `deriveThread.ts:229`) and Mobile (`threadProjection.ts:2062`)
  extract non-empty `clientRequestId`s from `input.accepted` `LogLine`s to settle outbox entries.
- Mobile's persisted outbox (`apps/mobile/src/state/thread-outbox*.ts`) is v1 Effect/SQLite schema v3/v4 with
  attachment upload queueing and is explicitly out of scope (cannot edit `apps/mobile/src/`).

Plan for `packages/goat2-client/src/outbox.ts`:
- Move the pure `Outbox` class, `OutboxStatus`, `OutboxTarget`, `OutboxEntry`, `OutboxStorage`,
  `OutboxTraceEvent`, `OutboxOptions`, `memoryStorage`, and `createStorageOutbox` into `@goat2/client`, adding an
  optional `onTrace?: (event: OutboxTraceEvent) => void` hook so Web keeps exact `recordSendTrace` ordering.
- Add `collectAcceptedClientRequestIds(lines: Iterable<LogLine>): Set<string>` shared by Web `HostClient` and tests.
- Move the pure LRU/WeakMap confirmation tracker (`createThreadConfirmationTracker`, `ThreadConfirmationTracker`)
  into `@goat2/client`; `packages/v1/client-runtime/src/goat2/threadConfirmation.ts` becomes a thin adapter around a
  default instance, keeping every exported function name and behavior identical.
- `apps/web/src/host/outbox.ts` becomes a thin browser adapter providing `browserLocalStorage`, `localStorageOutbox`,
  and an `Outbox` subclass defaulting `onTrace` to `recordSendTrace`, re-exporting all existing types and
  `memoryStorage`.

### 3. Common Wire & Frame Utilities (`apps/web/src/host/wire.ts`, `packages/v1/client-runtime/src/goat2/frames.ts`, `packages/v1/client-runtime/src/goat2/wire.ts`)

Measured duplication & pure protocol helpers:
- Type narrowing helpers duplicated across `apps/web/src/host/wire.ts` and `packages/v1/client-runtime/src/goat2/frames.ts`:
  `FrameOf`, `CommandFrame`, `CommandType`, `CommandBody`, `CommandResult`, `ReadFrame`, `ReadBody`,
  `SubscribeFrame`, `SubscribeBody`, `TerminalFrame`, `LogType`, `LineOf`, `PhoneHello`.
  - Note: Web's `wire.ts:16-19` manually excluded 25 non-command `ClientFrame` types and had drifted from the
    generated `ClientFrame` union (leaving `subscribe_storage_cleanup`, `set_push`, `live_view_input`, etc. inside
    `CommandFrame`). `apps/web/src/host/client.ts:2188` checks `body.type === "subscribe_storage_cleanup"` inside
    `remoteSettingsCapabilityBlock(body: CommandBody)`.
  - Phone's `frames.ts:5` uses `Extract<ClientFrame, { clientRequestId: string }>`, which matches all 217
    `clientRequestId`-bearing command variants exactly.
  - Plan: expose the strict `ClientRequestCommandFrame` / `ClientRequestCommandType` /
    `ClientRequestCommandBody` union in `@goat2/client/src/wire.ts` (consumed by `client-runtime/src/goat2/frames.ts`
    under its existing `CommandFrame` / `CommandBody` names) while **preserving** `apps/web/src/host/wire.ts`'s
    existing exported `CommandFrame` / `CommandType` / `CommandBody` aliases so no Web caller or `HostClient.command`
    signature narrows. Record the Web legacy exclusion-list drift in Open Gaps.
- Wire constants, size-cap checks, host frame registry, and `phone_hello` decoder (100% pure TS in
  `packages/v1/client-runtime/src/goat2/frames.ts` and `wire.ts`):
  - `PHONE_WIRE_PROTOCOL_VERSION = 1`
  - `CLIENT_FRAME_MAX_BYTES = 8 * 1024 * 1024`
  - `HOST_SILENCE_TIMEOUT_MS = 90_000`
  - `TERMINAL_INPUT_OVERFLOW`
  - `exceedsUtf8ByteLimit(data, maxBytes)` (de-duplicates the O(1) fast-path + `utf8ByteLength` check duplicated in
    `client-runtime/src/goat2/wire.ts:131-133` and `236-237`), `exceedsHostFrameLimit(data)`,
    `exceedsClientFrameLimit(data)`.
  - `HOST_TYPES` (`Record<Exclude<HostFrame["type"], "phone_hello">, true>` exhaustiveness check).
  - `PhoneHello`, `PhoneHelloPush`, `DecodedPhoneHello`, `decodePhoneHello`.

Recorded wire divergence (NOT silently converged):
- `REMOTE_PANEL_COMMAND_TYPES` (Web `apps/web/src/host/client.ts:490`, 53 command types, excludes non-thread
  `forge_providers` and handles `list_refs` specially) vs `REMOTE_PANEL_TYPES` (phone `client-runtime/src/goat2/wire.ts:560`,
  43 types including `subscribe_*`, `vcs_*`, `terminal_input`/`resize`, and missing 20 newer PR/git/workspace panel
  commands). Left per-client in this slice to avoid changing remote panel gating behavior without an explicit
  parity decision; documented under Open Gaps.

## Plan (P), as revised after A

1. **`packages/goat2-client/src/wire.ts`**:
   - Export shared frame narrowing types (`FrameOf`, `ClientRequestCommandFrame`, `ClientRequestCommandType`,
     `ClientRequestCommandBody`, `CommandResult`, `ReadFrame`, `ReadBody`, `SubscribeFrame`, `SubscribeBody`,
     `TerminalFrame`, `LogType`, `LineOf`, `PhoneHello`, `PhoneHelloPush`, `DecodedPhoneHello`).
   - Export `PHONE_WIRE_PROTOCOL_VERSION`, `CLIENT_FRAME_MAX_BYTES`, `HOST_SILENCE_TIMEOUT_MS`,
     `TERMINAL_INPUT_OVERFLOW`, `HOST_TYPES`, `exceedsUtf8ByteLimit`, `exceedsHostFrameLimit`,
     `exceedsClientFrameLimit`, `decodePhoneHello` (moved literally, including malformed-surrogate and exact-limit
     semantics).
   - Consumers:
     - `apps/web/src/host/wire.ts` imports and re-exports `FrameOf`, `CommandResult`, `TerminalFrame`,
       `TERMINAL_INPUT_OVERFLOW`, `LogType`, `LineOf` from `@goat2/client`, while preserving its existing
       `CommandFrame`, `CommandType`, and `CommandBody` definitions verbatim.
     - `packages/v1/client-runtime/src/goat2/frames.ts` becomes a thin re-export wrapper over `@goat2/client`
       aliasing `CommandFrame = ClientRequestCommandFrame` and `CommandBody = ClientRequestCommandBody`
       (preserving every existing export).
     - `packages/v1/client-runtime/src/goat2/wire.ts` imports `PHONE_WIRE_PROTOCOL_VERSION`, `CLIENT_FRAME_MAX_BYTES`,
       `HOST_SILENCE_TIMEOUT_MS`, `HOST_TYPES`, `exceedsHostFrameLimit`, `exceedsClientFrameLimit` from
       `@goat2/client` (re-exporting `PHONE_WIRE_PROTOCOL_VERSION`, `HOST_TYPES`, `HOST_SILENCE_TIMEOUT_MS`,
       `exceedsHostFrameLimit` for backward compatibility).

2. **`packages/goat2-client/src/outbox.ts`**:
   - Export `Outbox`, `OutboxStatus`, `OutboxTarget`, `OutboxEntry`, `OutboxStorage`, `OutboxTraceEvent`,
     `OutboxOptions`, `memoryStorage`, `createStorageOutbox`, `collectAcceptedClientRequestIds`,
     `createThreadConfirmationTracker`, `ThreadConfirmationTracker`.
   - `collectAcceptedClientRequestIds(lines, options?)` skips empty `clientRequestId` by default (matching Web cache
     replay and phone projection) and supports `{ includeEmpty: true }` to preserve Web live batch behavior verbatim.
   - Consumers:
     - `apps/web/src/host/outbox.ts` becomes a thin browser wrapper keeping exact exports, constructor signatures,
       `browserLocalStorage`, `localStorageOutbox` (preserving `loadStoredJson` non-array JSON semantics), and
       default `recordSendTrace` hook (exact trace -> storage -> listener -> send ordering).
     - `apps/web/src/host/client.ts` uses `collectAcceptedClientRequestIds` for cache replay (default) and live
       batches (`{ includeEmpty: true }`), leaving live single-line behavior verbatim.
     - `packages/v1/client-runtime/src/goat2/threadConfirmation.ts` delegates to a module-level
       `createThreadConfirmationTracker()` instance, preserving every existing function export, WeakMap identity,
       and independent LRU eviction verbatim.

3. **`packages/goat2-client/src/subagents.ts`** (keeping `src/childSubagents.ts` intact and re-exporting from `src/index.ts`):
   - Export:
     - Wake & notification helpers: `classifyChildCompletionWake` (pure on caller-supplied `reportedStatus`; does
       not alter caller lookup timing or `childReportStatusById` map lifecycle), `resolveChildWakeTitle` (trims
       `cardTitle` and `fallbackTitle`; preserves caller-normalized `childThreadId` fallback),
       `DelegatedTaskWakeRecord`, `DelegatedTaskSource`, `buildDelegatedTaskSource`, `combineWakeOutcomes`,
       `formatCoalescedWakeSummary`.
     - Lifecycle & status helpers: `SubagentStatus`, `SubagentTurnItemStatus`, `isTerminalSubagentStatus`,
       `mapTurnItemStatusToSubagentStatus`, `mapSubagentStatusToTurnItemStatus`, `parseRunIdFromByItemId`,
       `driverNamedByInstance`, `resolveChildCardSubagentStatus`, `shouldClearChildStartedAt`,
       `isNewerSubagentRecord` (takes explicit caller-supplied `isTerminal` booleans so Web's
       `interrupted_by_restart`/`stopped_by_person` and phone's normalized status union are both preserved).
     - Draft & native merge reducers (generic over timestamp type `At` via `{ parseTime, toMs }`):
       `ChildSubagentDraft<At>`, `applyChildStartedDraft`, `applyChildReportedDraft`,
       `resolveEffectiveChildTiming`, `NativeSubagentCandidate<At>`, `mergeNativeSubagentCandidate`.
   - Consumers:
     - `apps/web/src/v1/seam/goat2/timeline/childSubagentRows.ts` consumes `resolveChildWakeTitle`,
       `buildDelegatedTaskSource`, `combineWakeOutcomes`, `formatCoalescedWakeSummary`, `driverNamedByInstance`,
       `shouldClearChildStartedAt` from `@goat2/client` (keeps trimming boundary, all exports, and React hook).
     - `apps/web/src/v1/seam/goat2/timeline/projectThread.ts` uses `classifyChildCompletionWake` at its existing
       display and echo lookup points without altering its `childReportStatusById` lifecycle.
     - `apps/web/src/agents/project.ts` uses `isNewerSubagentRecord` with Web's `terminal(...)` predicate.
     - `packages/v1/client-runtime/src/goat2/threadProjectionSubagents.ts` consumes `SubagentStatus`,
       `isTerminalSubagentStatus`, `mapTurnItemStatusToSubagentStatus`, `mapSubagentStatusToTurnItemStatus`,
       `parseRunIdFromByItemId`, `resolveChildCardSubagentStatus`, `resolveChildWakeTitle`,
       `buildDelegatedTaskSource`, `formatCoalescedWakeSummary`, `resolveEffectiveChildTiming`,
       `mergeNativeSubagentCandidate`, `ChildSubagentDraft` from `@goat2/client` (keeps remote-scoping boundary,
       all exports, and Effect Schema decoding).
     - `packages/v1/client-runtime/src/goat2/threadProjection.ts` uses `classifyChildCompletionWake` at accept time
       and `applyChildStartedDraft` / `applyChildReportedDraft` (preserving `childReportStatusById.delete` on
       accepted `child.started`).

4. **Tests & Verification**:
   - New unit + seeded/boundary tests in `packages/goat2-client/src/`:
     - `subagents.test.ts`: wake classification (report-before/after-accept, restart, checkpoint, edited text,
       mismatched header ID), coalesced summary/source/outcome, whitespace/empty child IDs, status & card status
       mapping, `parseRunIdFromByItemId`, `driverNamedByInstance`, `isNewerSubagentRecord` (incl.
       `interrupted_by_restart`, `stopped_by_person`, unknown statuses, equal records), `applyChildStartedDraft` /
       `applyChildReportedDraft` out-of-order replay, `resolveEffectiveChildTiming` (restart/fence/fallback),
       `mergeNativeSubagentCandidate` (reopen, live vs terminal, seq/time ties), plus seeded randomized traces.
     - `outbox.test.ts`: full Outbox lifecycle (persist-before-send, exact trace -> storage -> listener -> send
       ordering, reload `sending -> unconfirmed`, explicit resend with same `clientRequestId` + new `reqId`,
       deduplicated old-`reqId` settlement, `ModelUnavailable` clearing on subsequent error, `beforeSend` `"defer"`
       / refusal, valid non-array JSON and throwing custom storage), `collectAcceptedClientRequestIds` (default vs
       `includeEmpty`, empty-ID persisted entry), and `ThreadConfirmationTracker` (WeakMap identity + independent
       LRU eviction for both `threadClientRequestIds` and `threadFollowUpModes`).
     - `wire.test.ts`: `decodePhoneHello` (serde rules, scopes, tolerant `push` + entitlement bounds),
       `exceedsHostFrameLimit` / `exceedsClientFrameLimit` exact 8 MiB boundaries (ASCII, surrogate pairs, lone
       surrogates), `HOST_TYPES` recognition, compile-time checks for `ClientRequestCommandBody` / `ReadBody` /
       `SubscribeBody`.
   - Adapter-level & baseline-oracle differential tests:
     - Scratch differential run comparing verbatim `183d04a2d7a` base implementations vs new implementations for
       each client independently (Web `projectGoat2Lines` + `childSubagentRows` + `agents/project`, Mobile
       `threadProjection` + `threadProjectionSubagents`, Web `Outbox`, Mobile `threadConfirmation`, `wire`/`frames`).
     - Committed Web adapter tests (trace -> storage -> listener -> send ordering, legacy `CommandBody` compile
       compatibility for `live_view_input` / `set_push` / `subscribe_storage_cleanup`, Web `projectAgents`
       `interrupted_by_restart` / `stopped_by_person` / same-event merge, and report-after-accept / restart /
       checkpoint traces).
     - Committed client-runtime adapter tests (`threadConfirmation` WeakMap + independent LRU eviction, single-wake
       equivalence + intentional divergence pins against Web rules, phone hello/session boundaries).
   - Required gates:
     - `pnpm --filter @goat2/client test`
     - `pnpm --filter @goat2/client typecheck`
     - `pnpm --filter @goat2/v1-client-runtime test`
     - `pnpm --filter @goat2/web typecheck`
     - Targeted Web & Mobile vitest suites (without modifying `apps/mobile/src/`)
     - `pnpm check:ratchets`
     - `node scripts/check-discipline.ts 183d04a2d7a HEAD`
     - `python3 scripts/check-layers.py --manifests`
     - Package boundary check (`packages/goat2-client/package.json` depends only on `@goat2/contracts-rs`; zero
       React, Effect, React Native, or DOM imports in `packages/goat2-client/src`).

## Audit (A)

Terra (`codex` / `gpt-6.1-terra` xhigh) P/A round 1 at `124cbe6f249`: CHANGES. All 6 findings accepted:

1. **P1 wake classification timing & map lifecycle**: accepted. `classifyChildCompletionWake` is pure on
   caller-supplied `reportedStatus`; Web keeps display/echo-time lookup and never clears `childReportStatusById`
   on `child.started`, while runtime keeps accept-time lookup and clears on accepted `child.started`. Cross-client
   equality is asserted only on equivalent traces; baseline-oracle tests cover report-before/after-accept, restart,
   checkpoint, edited text, and echo handling for each client independently.
2. **P1 two terminal-status vocabularies in `isNewerSubagentRecord`**: accepted. Comparator takes caller-supplied
   `isTerminal` booleans so Web's `interrupted_by_restart` / `stopped_by_person` and runtime's normalized
   `SubagentStatus` union are both preserved verbatim; tested with both special statuses, unknown statuses, equal
   records, and Web's same-event early merge.
3. **P1 Web `CommandFrame`/`CommandBody` narrowing**: accepted. `@goat2/client` exports the strict union as
   `ClientRequestCommandFrame`/`ClientRequestCommandBody` (aliased by runtime `frames.ts`); Web `wire.ts` keeps
   its existing `CommandFrame`/`CommandType`/`CommandBody` union verbatim, with compile-time compatibility checks.
4. **P1 baseline-oracle regression proof**: accepted. Scratch differential runs compare verbatim `183d04a2d7a`
   base code against the extracted code per client (Web and runtime separately), plus committed adapter tests for
   trace/storage/listener/send ordering, WeakMap/LRU confirmation tracking, and intentional divergences.
5. **P2 child ID normalization & remote scoping boundary**: accepted. Web trims before calling shared wake
   title/source helpers; runtime trims at draft build and scopes remote IDs at its existing boundary;
   `resolveChildWakeTitle` preserves caller-normalized `childThreadId` fallback.
6. **P2 accepted-ID empty-string handling & storage edge cases**: accepted. `collectAcceptedClientRequestIds`
   defaults to filtering empty IDs (cache replay & runtime) and supports `{ includeEmpty: true }` (Web live batch),
   preserving single-line, batch, and cache paths verbatim; non-array valid JSON and throwing custom storage tested.
7. **Base refresh note**: refreshed branch cleanly to `origin/goat2` `183d04a2d7a` before Phase B.

## Decisions

- Preserve Web's legacy `CommandFrame`/`CommandBody` union in `apps/web/src/host/wire.ts`; share the strict
  `clientRequestId`-bearing union from `@goat2/client` as `ClientRequestCommandFrame`/`ClientRequestCommandBody`.
- Keep wake classification lookup timing, `childReportStatusById` map lifecycle, child ID normalization/scoping,
  and terminal-status vocabularies owned by each client adapter while sharing the pure decision logic in
  `@goat2/client`.
- Keep `REMOTE_PANEL_COMMAND_TYPES` (Web) and `REMOTE_PANEL_TYPES` (phone) separate until an explicit remote-panel
  parity decision.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_r3_client_s5_subagents_outbox` | R3-CLIENT-S5 | this slice | base `183d04a2d7a`, reviewed at `69108197db1` (Terra APPROVE), rebased onto `5e589ef96d8` (2026-12-08) |

## Verification Proofs

Observed on branch `goat2_r3_client_s5_subagents_outbox` over base `183d04a2d7a` (2026-12-08):

- `pnpm --filter @goat2/client test`: 10 files, 75 passed, 0 failed (`wire.test.ts`, `outbox.test.ts`,
  `subagents.test.ts` + all 7 prior suites).
- `pnpm --filter @goat2/client typecheck` (`tsc -p tsconfig.json`): exit 0.
- `pnpm --filter @goat/client-runtime typecheck` (`tsc --noEmit`): exit 0.
- `pnpm --filter @goat/client-runtime test` (full suite): 451 files, 5,086 passed, 0 failed (incl. new
  `src/goat2/threadConfirmation.test.ts`, `subagentTasks.test.ts`, `threadProjection.test.ts`, `wire.test.ts`,
  `phoneHello.test.ts`, `hermes.test.ts`, `commandMethod.test.ts`).
- `pnpm --filter @goat2/web typecheck` (`tsc -p tsconfig.json && tsc -p tsconfig.v1.json`): exit 0.
- Targeted `@goat2/web` unit vitest (`src/host/outbox.test.ts`, `src/host/client.test.ts`,
  `src/host/client.sendTrace.test.ts`, `src/v1/seam/goat2/timeline/childSubagentRows.test.ts`,
  `src/v1/seam/goat2/timeline/childSubagentRows.remote.test.ts`, `src/v1/seam/goat2/timeline/projectThread.test.ts`,
  `src/agents/project.test.ts`, `src/v1/seam/goat2/timeline/outboxTimeline.test.tsx`): 8 files, 168 passed, 0 failed.
- Targeted `@goat/mobile` vitest (`src/state/thread-outbox.test.ts`, `src/state/threadOutboxUncertain.test.ts`,
  `src/features/threads/ThreadQueueControl.goat2.test.tsx`, read-only on `apps/mobile/`): 3 files, 52 passed, 0 failed.
- `python3 scripts/check-layers.py --manifests`: `ok, 49 crates, 0 without a layer, 0 layer violations`.
- `pnpm check:ratchets`: exit 0 (all 24 ratchets pass; `non-null-assertions` 320 / 320 after removing the non-null
  assertion migrated from `threadConfirmation.ts`).
- Package boundary check: `packages/goat2-client/package.json` depends only on `@goat2/contracts-rs`; zero
  `react`, `react-native`, `effect`, `@goat/contracts`, or DOM imports in `packages/goat2-client/src`.
- Scratch baseline-oracle differential checks (not committed; verbatim `183d04a2d7a` base files vs new, scratch
  deleted after run):
  - `decodePhoneHello`: 2,000 seeded frames, 0 mismatches.
  - `threadConfirmation`: 2,006 checks across 5,000 seeded WeakMap + LRU operations, 0 mismatches.
  - Web `Outbox`: 6,000 checks across 200 seeded 30-step traces (incl. reload, `ModelUnavailable`, storage saves,
    sent frames, listener counts), 0 mismatches.
  - Web `childSubagentRows`: 7,500 checks across 500 seeded 15-step traces (starts, reports, coalesced wakes),
    0 mismatches.

NOT RUN: full `@goat2/web` unit suite (8 targeted affected suites ran); full `@goat/mobile` suite (3 targeted
suites ran; `apps/mobile/` untouched); Playwright / browser suites; iOS / Android Metro export; Rust suites
(TS-only slice, zero Rust files changed); live host / Dev app session.

## Code Review (C)

Terra (`codex` / `gpt-6.1-terra` xhigh, `continueFrom` Plan Audit) Code Review Round 1 at `69108197db1` over
`183d04a2d7a`: **APPROVE** (0 P0/P1, 2 P2 fixed forward before PR):

1. **P2 malformed cached `input.accepted` tolerance**: fixed. `collectAcceptedClientRequestIds` now guards
   `!line || line.type !== "input.accepted"` and `typeof line.clientRequestId !== "string"` so cache replay over
   unvalidated `JSON.parse` snapshots never throws on missing or `null` `clientRequestId`. Added regression tests
   in `packages/goat2-client/src/outbox.test.ts` and `apps/web/src/host/outbox.test.ts` (real `HostClient` cache
   initialization path).
2. **P2 committed deterministic runtime projection & native-merge fixtures**: fixed. Added committed deterministic
   expected-output fixtures in `packages/v1/client-runtime/src/goat2/threadConfirmation.test.ts` covering child
   restart against a stale completed card, remote machine-scoped IDs (`goat2-remote:...`), equal-seq /
   equal-timestamp tie-breaks, and live native reopening (`completed -> running` preserving widest timestamp span).

Post-fix & rebase onto `origin/goat2` (`5e589ef96d8`) reruns: `@goat2/client` test (75/75) + typecheck,
`@goat/client-runtime` typecheck + targeted tests (83/83), `@goat2/web` typecheck + targeted tests (107/107),
`pnpm check:ratchets` (exit 0), `python3 scripts/check-layers.py --manifests` (ok),
`node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings).

## Open Gaps

1. `REMOTE_PANEL_COMMAND_TYPES` (Web, 53 types) vs `REMOTE_PANEL_TYPES` (phone, 43 types, missing 20 newer panel
   types while carrying `subscribe_*`/`vcs_*`/`terminal_input`/`resize`): intentionally kept per client in this
   slice until an owner/remote-panels parity slice aligns them.
2. `apps/web/src/host/wire.ts`'s legacy `CommandFrame` exclusion list has drifted from `ClientFrame` (still admits
   `live_view_input`, `set_push`, `subscribe_storage_cleanup`, etc.); kept intact for backward compatibility until
   an explicit contract-narrowing cleanup.
3. `resolveChildCardSubagentStatus` (phone) vs `agents/project.ts` (Web `AgentLifecycle` + `isFailedStartHold`):
   intentionally kept separate to avoid changing UI status semantics without an owner decision.
4. Mobile's v1 persisted outbox (`apps/mobile/src/state/thread-outbox*.ts`) remains on v1 Effect/SQLite schema
   v3/v4 (outside this lane's file scope).
