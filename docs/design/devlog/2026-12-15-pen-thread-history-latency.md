# Pen Thread Subscription & History Projection Latency Optimization

## Goal
Reduce measurable unnecessary waits and redundant projections on the path from subscribing to a selected chat to usable cached/live history over Pen (`packages/client-runtime/src/goat2/{threadMethod,threadProjection}*.ts` and `packages/client-runtime/src/state/{threads,threadRetention}.ts`), with zero protocol changes, zero speculative caching, zero stale/missing rows, and zero cursor or permission weakening.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `4f6ac622f7` (2026-12-15, newer than `#6039` `f228f8aa9b`).
- Observed baseline profile on `4f6ac622f7`:
  - `projectGoat2Thread` (`packages/client-runtime/src/goat2/threadProjection.ts:1892-1979`) ran an unhoisted `Schema.decodeUnknownSync(OrchestrationV2ThreadProjection)` on every snapshot, re-decoding already schema-validated `turnItems` (2nd decode), `visibleTurnItems` via `projectedTurnItemArray` (3rd and 4th decodes of every `OrchestrationV2TurnItem`), `attempts`, `nodes`, `providerTurns`, `subagents`, and `messages`. `projectTurnItem` (`packages/client-runtime/src/goat2/threadProjectionItems.ts:454`) and 10 synthetic item sites ran unhoisted 25-member union decoders.
  - On `longThreadFixture` (20-run average), `projectGoat2Thread` at 600 lines (416 turn items) took `5.97 ms`, of which `3.44 ms` (`57.6%`) was the redundant final `OrchestrationV2ThreadProjection` decode.
  - Wired mobile benchmark (`GOAT2_LONG_THREAD_PERF=1`, 3-run median on 28,281-line coordinator fixture): `coldOpenMs = 5.33 ms`, `pageBackMs = 224.37 ms`, `liveStreamMs = 793.73 ms`.
- Observed code findings in `packages/client-runtime/src/goat2/threadMethod.ts`:
  - `:718-766`: When `input.afterSequence !== undefined` lagged behind `saved.lastSequence` in `cursorStore` (e.g. after `threadRetention` evicts at 10 threads / 5 min while SQLite retains an older sequence for an expanded or active thread), `subscribeGoat2Thread` discarded the valid in-memory `cursorStore` entry, awaited disk `loadBaselineHook`/`loadCursorHook`, and fell back to `after: null` full Pen replay when baseline persistence missed.
  - `:1308-1354`: On a clean Pen reconnect where `subscribe_thread` caught up before `subscribe_cards` populated `threadRegistry` (`liveOwnCard === null`), `ownCardAffectsProjection(lastProjectedOwnCard, null, state)` returned `true` whenever `lastProjectedOwnCard.engineRef` was set, emitting a spurious full snapshot with `threadCard: null` and a second spurious full snapshot moments later when the unchanged `card_changed` arrived.
  - `:840-842` & `:1349`: Clean resume ran `syncStateAttachments(state)` twice over all `state.lines` even when `state` was unchanged.
- Phase A audit (independent Neon subagent) verified schema parity across `packages/contracts/src/orchestrationV2.ts:1122-1158,1458-1731,1911-1936`, caught `screen_cell`/`workspace_preparation` type remapping before per-type decoding, caught `overlayOutput` leaving an explicit `outputOmitted: undefined` own property, rejected speculative pre-host baseline emission and concurrent `loadCursorHook`, required extending `clearedOverlayWithoutCard` for `lastProjectedOwnCard` on older hosts, and verified `threadRetention.ts` (`THREAD_SNAPSHOT_IDLE_LIMIT = 10`) and `threads.ts` (`cache.loadThread` ordering) should remain unchanged.

## Decisions
1. **Hoisted per-type `TurnItem` decoders & narrow envelope validation (`threadProjectionDetails.ts`, `threadProjectionItems.ts`, `threadProjection.ts`)**:
   - Exported hoisted `decodeTurnItemSync` / `decodeTurnItemOption` in `threadProjectionDetails.ts` dispatching by `type` literal across `OrchestrationV2TurnItem.members` with full-union fallback, and hoisted `decodeProviderGoal`.
   - Replaced monolithic `Schema.decodeUnknownSync(OrchestrationV2ThreadProjection)` with hoisted `decodeProjectionEnvelope` validating only unvalidated envelope fields (`thread`, `runs`, `providerSessions`, `providerThreads`, `runtimeRequests`, `checkpointScopes`, `checkpoints`, `updatedAt`), constructing `messages` and `visibleTurnItems` directly from already-validated `OrchestrationV2TurnItem`s with `envelope.thread.id` and `MessageId.make(item.id)` fallback.
   - Updated `overlayOutput` to omit `outputOmitted` via destructuring instead of assigning `undefined`.
2. **In-memory `cursorStore` delta baseline on `afterSequence` mismatch (`threadMethod.ts`)**:
   - When `input.afterSequence !== undefined`, `!canResume`, `options?.initialState === undefined`, and `saved` passes cursor/threadId integrity checks, reuse `saved` as the delta baseline (`after: saved.cursor`, `resumed = false` so an authoritative caught-up snapshot is still emitted, `sequence = Math.max(saved.lastSequence, safeAfterSequence)`), skipping disk `loadBaselineHook`/`loadCursorHook` and preventing `after: null` full replays. `input.afterSequence === undefined` remains untouched.
3. **Avoid double spurious re-projection on clean Pen reconnect & duplicate attachment scan (`threadMethod.ts`)**:
   - Diff `lastProjectedOwnCard` against `effectiveResumedCard = liveOwnCard ?? frame.card ?? null` on clean resume so `liveOwnCard === null` before `subscribe_cards` does not trigger two redundant full snapshots, while extending `clearedOverlayWithoutCard` to check `lastProjectedOwnCard.startHold`/`runStop` for older hosts omitting `frame.card`.
   - Track `initialSyncedLines` / `initialSyncedRunning` to skip the duplicate `syncStateAttachments(state)` scan on clean resume when `state` is unchanged.
4. **No edits to `threads.ts` or `threadRetention.ts`**:
   - Keeping `cache.loadThread` ahead of `subscribeThreadItems` preserves warm `afterSequence` resume; keeping `THREAD_SNAPSHOT_IDLE_LIMIT = 10` avoids unguarded memory growth while decision 2 closes the eviction-mismatch penalty.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip SHA (date) |
|---|---|---|---|
| `goat2_botopen1215_history` | history latency lane | `packages/client-runtime/src/goat2/{threadMethod,threadProjection}*.ts` + tests + devlog | `e5ca4d07b4` (2026-12-15) |

## Verification Proofs
All checks observed fresh after final edits:

### Matched Before vs After Measurements
- `projectGoat2Thread` 20-run average on `longThreadFixture`:
  - 30 lines (20 items): `0.83 ms` -> `0.72 ms` (`-13.3%`)
  - 150 lines (104 items): `1.86 ms` -> `1.37 ms` (`-26.3%`)
  - 600 lines (416 items): `5.97 ms` -> `4.11 ms` (`-31.2%`; `2.94 ms` on 100-run warmed loop, `-50.8%`)
- `GOAT2_LONG_THREAD_PERF=1 pnpm --filter @goat/mobile test src/features/threads/long-thread-perf.test.tsx` (3-run median, 28,281 lines / 1,530 loaded lines / 1,060 loaded turn items):
  - `coldOpenMs`: `5.33 ms` -> `3.76 ms` (`-29.5%`)
  - `pageBackMs`: `224.37 ms` -> `123.94 ms` (`-44.8%`, `-100.43 ms`)
  - `liveStreamMs`: `793.73 ms` -> `760.14 ms` (`-4.2%`)
  - All 47-child-lane regression assertions passed (`childStatusRoundSnapshots: [1, 1]`, `childExcerptRoundSnapshots: 0`, `unrelatedChildRoundSnapshots: 0`).
- Deterministic regression counts (red before fix -> green after fix):
  - Clean Pen reconnect before `subscribe_cards`: `2` spurious full snapshots -> `0` snapshots (verified in `threadMethod.test.ts`).
  - Reopen with lagged `afterSequence` while in `cursorStore`: disk `loadBaseline`/`loadCursor` calls `1 -> 0`, wire `subscribe_thread.after` `null -> { epoch, seq }` (verified in `threadMethod.test.ts`).
  - `overlayOutput` own property parity + full `OrchestrationV2ThreadProjection` round-trip equality across rich item types, duplicate `messageId`, `senderThreadId`, `screen_cell`, `workspace_preparation`, `file_change` (verified in `threadProjection.extended.test.ts`).

### Test, Typecheck, Lint & Ratchet Gates
- `pnpm --filter @goat2/client-runtime test` -> PASS (`414 passed (414)`, `4855 passed (4855)` before final P3 test-only additions; targeted 6-file re-run after P3 additions PASS: `6 passed (6)`, `75 passed (75)`).
- `pnpm --filter @goat/mobile test src/state/threads.test.ts src/state/threads.goat2Pagination.test.ts src/features/goat-bot/mobilePoolOwner.wire.test.ts src/features/threads/steer-order.goat2.test.ts` -> PASS (`4 passed (4)`, `25 passed (25)`).
- `pnpm -r typecheck` -> PASS (exit 0 across all workspace packages).
- `pnpm lint:oxlint` -> PASS (`0 warnings, 0 errors` on 12,632 files).
- `pnpm check:ratchets` -> PASS (exit 0).
- Phase C independent Neon diff review -> `APPROVE` (zero P0/P1 blockers).
- `NOT RUN`: Rust `cargo test`/`clippy` (zero Rust files modified), full `apps/mobile` suite beyond wired thread tests + `long-thread-perf`, iOS Simulator / Android Emulator / live Pen hardware measurements (forbidden device actions / no mobile app edits).

## Open Gaps
- P3 (observed by Phase C review): After a fresh small-thread open where the host omits `card` on initial `thread_caught_up` (`state.checkpointCard === null`), the first clean reconnect conservatively emits one snapshot because `!threadCardOverlayEqual(null, frame.card)` triggers; subsequent reconnects emit zero snapshots. Left conservative for safety.
