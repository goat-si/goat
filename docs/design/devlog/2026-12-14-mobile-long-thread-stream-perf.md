# Mobile Long-Thread Open, Scroll & Streaming Hot-Path Optimization

## Goal

Deliver a measurable step-change in shared iOS + Android long-thread streaming, tool-completion, and history-paging JS/React responsiveness inside `apps/mobile/src/features/threads/**` without changing architecture, UX, selection, accessibility, actions, history anchoring, streaming cadence, or fallback behavior.

## Scope & Work Class

- **Class:** C3 (crosses pure native row batch planning/mapping, timestamp formatting, React feed hooks, and the native feed adapter boundary; zero wire/native/navigation/composer changes).
- **Owned production paths:**
  - `apps/mobile/src/features/threads/threadFeedNativeRowMapper.ts`
  - `apps/mobile/src/features/threads/ThreadFeedNativeAdapter.tsx`
  - `apps/mobile/src/features/threads/thread-feed/useThreadFeedPresentation.ts`
  - `apps/mobile/src/features/threads/thread-feed/useStableFeedRows.ts`
  - `apps/mobile/src/features/threads/turnArtifactCards.logic.ts`
  - `apps/mobile/src/features/threads/messageTimestamp.ts`
- **Excluded:** Composer, navigation, perf harness (`apps/mobile/src/perf/**`), native modules (`apps/mobile/modules/**`), `apps/mobile/src/lib/**`, `apps/mobile/vite.config.ts`.
- **Non-duplication:** Built on top of PR #6011 (`e57b5f3a47`, burst memoization of `nativeMessages` and `userReasons`) and PR #6026 (`73988aaa0f`, Rust SSOT reducer + zero-JSON JSI batching).

## Baseline & Audit Evidence

Baseline commit: `32cec457f673e4979bbc1871c3198297ca1f6c5f` (`origin/goat2` at `deb3338fc8a7ea8a227ad40689290041c0c198ba` adds two web-only commits `#6034` and `#6035`).

### Reconciliation of Exploratory Probe vs Matched Benchmark Runs

Two separate baseline measurements were recorded during this lane and must not be conflated:
1. **Exploratory scratch probe (Phase P discovery, not used for before/after ratios):** Ran under Bun (JavaScriptCore) with a mocked `formatTime: (iso) => iso.slice(11, 16)`, yielding `133.08 ms` p50 for 60 sender deltas and `171.79 ms` p50 for 20 map+plan updates at 10,000 rows (`3.08 / 3.23 ms` at 220 rows; `15.59 / 15.10 ms` at 1,000 rows).
2. **Matched before/after benchmark suite (`apps/mobile/src/features/threads/threadFeedNativePerf.test.ts`, authoritative for all ratios below):** Ran identically before edits (`32cec457f673`) and after edits under Node 26 / V8 via `GOAT2_NATIVE_FEED_PERF=1 pnpm --filter @goat/mobile test --maxWorkers=1 src/features/threads/threadFeedNativePerf.test.ts`, using the **real** `createMessageTimeFormatter(true, "en-US")` (`Intl.DateTimeFormat`), 2 warmup passes + 9 measured repeats per fixture size. The higher Node/V8 baseline (`233.173 ms` sender / `525.521 ms` map+plan at 10k rows) reflects V8 vs JSC and real `Intl.DateTimeFormat` formatting instead of string slicing.

### Root causes identified (pinned to `32cec457f673`)

1. **`apps/mobile/src/features/threads/threadFeedNativeRowMapper.ts:395-459` (`planRowBatch`), `:360-384` (`sameFields`), `:267-358` (`mapThreadFeedRows` / `overlayLiveTexts`), `:525-559` (`createNativeFeedSender`):**
   - `planRowBatch` lacked `if (held === next) return null`, and `createNativeFeedSender.pump()` unconditionally re-invoked `pump()` after every accepted batch while `held === target`, running `planRowBatch(sent, sent, revision)` twice per delta.
   - Every `planRowBatch` call allocated `held.map(...)` tuple arrays, `new Map(...)`, `next.map(...)`, `new Set(...)`, `keptHeld` + `.join("\u0000")`, `keptNext` + `.join("\u0000")`, and `removed`, even for identical-order text-only updates, pure tail appends, pure head prepends, or pure tail removals. The `\u0000` join also missed reorders when row IDs contained `\u0000`.
   - `sameFields` cloned both rows via `withoutLanes` and ran recursive `Object.keys().sort()` + `JSON.stringify` (`stableJson`) on every non-identical object.
   - `mapThreadFeedRows` cached `message` entries via `WeakMap` (`#6011`) but recreated every `activity-group` tool row, `work-toggle`, `run-fold`, `thinking`, `sent-message`, and `checkpointSummary` diff row on every call.
   - `overlayLiveTexts` always allocated a fresh array via `rows.map(...)` even when no streaming assistant row changed.
2. **`apps/mobile/src/features/threads/ThreadFeedNativeAdapter.tsx:248-255,296-337,456`, `thread-feed/useThreadFeedPresentation.ts:14-41`, `thread-feed/useStableFeedRows.ts:32-47`, `turnArtifactCards.logic.ts:72-86`:**
   - `useStableFeedRows` always returned a new array via `next.map(...)` even when every row kept identity, and `useThreadFeedPresentation` passed the fresh rest `props` object and built `new Set(Object.entries(...))` on every render.
   - `onAccepted` unconditionally allocated `new Set(held.map((row) => row.id))` and called `setHeldIds(...)` on every accepted batch (including pure `appendText` deltas), triggering a second full React re-render per streaming delta.
   - `createTurnArtifactsCache()` lacked `if (feed === lastFeed) return previous;` (unlike `createTurnThreadTargetsCache`).
   - `hasTurnCards` and `nativeThreadFeedBlocker` ran unmemoized on every render.
3. **`apps/mobile/src/features/threads/messageTimestamp.ts:22-65`:**
   - Re-parsed ISO strings and called `Intl.DateTimeFormat.format()` 3–6 times per message (including re-formatting `nowMs` on every message).

### Independent Audits & Reviews (Neon + Neon)

1. **Phase A Independent Design Audit:** -> `BLOCK` with 4 P1 constraints + 3 P2 recommendations, all incorporated before coding:
   - **P1-1 (`messageTimestamp.ts`):** Decoupled `nowMs` day formatting from `ZONE_RECHECK_MS` via `nowDayParts(f, nowMs)` keyed by `(timeZone, Math.floor(nowMs / 1_000))` using `Intl` only (preserving Hermes `react/react-native#59131` safety and exact midnight/DST/explicit-`nowMs` rollovers); explicit `nowMs` bypasses cache without clearing; cap raised to `16_384` (P2-6).
   - **P1-2 (`planRowBatch` fast paths):** Enforced ID-match and slice-disjointness checks **before** `if (old === row) continue;` in Fast paths 2, 3, and 4; capped Fast path 4 at `MAX_FAST_SLICE = 128` with duplicate-free tail validation; kept `next.length === 0` on generic fallback; replaced `\u0000` join with an allocation-free two-pointer kept-ID equality scan.
   - **P1-3 (`useThreadFeedPresentation.ts` & React Compiler):** Destructured all 7 `props` fields before `useMemo` with complete dependency arrays (including `feedCache`), verified with `src/reactCompilerCoverage.test.ts` (2,026/2,026 passing, 0 bailouts, `deriveThreadFeedPresentation` cached = `[true]`).
   - **P1-4 (`mapThreadFeedRows` WeakMaps):** Keyed `nativeCheckpointDiffs` by `checkpoint` validating `id`, `path`, and `turnId`; keyed `nativeActivities` by `activity` validating `collapsed` and expanded `getFullDetail()` output without calling `getFullDetail()` while collapsed; keyed `nativeThinkingRows` by `entry` validating `label`.
   - **P2-5 (`sameFields`):** Direct JSON-equivalent comparator skipping `"text"` and `"output"` only at top level (preserving nested `PlanRow.items[i].text`), ignoring `undefined` object keys, matching `-0 === 0` and JSON-null normalization for non-finite numbers, keeping `withoutLanes(row)` on emitted `updateItem`.
   - **P2-7 (`ThreadFeedNativeAdapter.tsx` & `createNativeFeedSender`):** Gated memoized `nativeThreadFeedBlocker` on `earlyBlocker === null`; added `if (!mustReset && sent === held) return;` at the top of `pump()`.
2. **Phase C Independent Code Review:** on `ff6bd5aa1747` -> **`PASS`** (0 P0, 0 P1, 3 non-blocking P2 items):
   - **P2-1 (`messageTimestamp.ts`):** Resolved in follow-up commit — parse `Date.parse(input)` before calling `nowDayParts(f, nowMs)` so invalid `input` + `NaN` `nowMs` returns `""` cleanly without throwing `RangeError` (regression added to `messageTimestamp.clock.test.ts`).
   - **P2-2 (`threadFeedNativePerf.test.ts`):** Resolved — updated the two internal-duplicate case labels to `"generic fallback parity"`.
   - **P2-3 (devlog):** Resolved — pinned final SHAs and marked Phase C review complete.

## Red-First Regressions (observed failing on `32cec457f673` before edits)

1. `threadFeedNativeRowMapper.test.ts` (3 red failures): non-message row identity reuse (`toBe`), `overlayLiveTexts` unchanged-reference return, and `planRowBatch` NUL-ID reorder detection.
2. `threadFeedNativeSender.test.ts` (1 red failure): `onAccepted` `idsChanged` flag (`undefined` instead of `true/false/false/true/true`).
3. `ThreadFeedNativeAdapter.test.tsx` (1 red failure): 10 `onAccepted(rows, false)` accepts triggered 10 extra adapter commits instead of 0.
4. `threadFeedNativePerf.test.ts` (2 red failures): `useStableFeedRows` array reference retention (`toBe`) and `createTurnArtifactsCache` unchanged-`feed` short-circuit (`reads = 2` instead of `1`).
5. `messageTimestamp.clock.test.ts` (1 red failure): repeated same-day formatting re-ran `Date.parse` + `Intl.DateTimeFormat` on every call.

## Matched Before vs After Benchmarks (Observed, Node 26 / V8, Identical Fixture)

Command (identical before and after): `GOAT2_NATIVE_FEED_PERF=1 pnpm --filter @goat/mobile test --maxWorkers=1 src/features/threads/threadFeedNativePerf.test.ts`
Methodology: 2 warmup iterations + 9 measured iterations per fixture size; timings (ms p50 / p95 / max) are strictly separated from deterministic counts. Node/V8 timings prove JS/React hot-path speedup on the native-feed mapper/sender/timestamp pipeline; they are **not** extrapolated to full-app wire/projection/markdown layers or mobile device FPS.

### Timings (ms, p50 / p95 / max) — Realistic 220 & 1,000 Rows, plus 10,000-Row Stress

| Workload | Rows (mapped) | Before p50 / p95 / max (ms) | After p50 / p95 / max (ms) | p50 Speedup |
| --- | ---: | ---: | ---: | ---: |
| `createNativeFeedSender` 60 streaming text deltas | **220** (239) | 4.401 / 5.041 / 5.041 | 0.219 / 0.282 / 0.282 | **20.1×** |
| `createNativeFeedSender` 60 streaming text deltas | **1,000** (1,084) | 16.606 / 17.141 / 17.141 | 0.440 / 0.508 / 0.508 | **37.7×** |
| `createNativeFeedSender` 60 streaming text deltas | 10,000 (10,834) | 233.173 / 233.961 / 233.961 | 4.786 / 5.366 / 5.366 | **48.7×** |
| `overlayLiveTexts` + `planRowBatch` 60 text deltas | **220** (239) | 2.947 / 3.315 / 3.315 | 0.698 / 0.797 / 0.797 | **4.2×** |
| `overlayLiveTexts` + `planRowBatch` 60 text deltas | **1,000** (1,084) | 9.390 / 9.691 / 9.691 | 0.993 / 1.869 / 1.869 | **9.5×** |
| `overlayLiveTexts` + `planRowBatch` 60 text deltas | 10,000 (10,834) | 123.806 / 127.436 / 127.436 | 4.714 / 5.145 / 5.145 | **26.3×** |
| `mapThreadFeedRows` (real `Intl`) + `planRowBatch` (20 updates) | **220** (239) | 10.342 / 10.620 / 10.620 | 0.590 / 1.850 / 1.850 | **17.5×** |
| `mapThreadFeedRows` (real `Intl`) + `planRowBatch` (20 updates) | **1,000** (1,084) | 48.005 / 48.536 / 48.536 | 2.481 / 3.216 / 3.216 | **19.3×** |
| `mapThreadFeedRows` (real `Intl`) + `planRowBatch` (20 updates) | 10,000 (10,834) | 525.521 / 533.376 / 533.376 | 25.857 / 26.582 / 26.582 | **20.3×** |
| `planRowBatch` 15 pure tail tool appends | **220** (239) | 0.488 / 0.869 / 0.869 | 0.146 / 0.160 / 0.160 | **3.3×** |
| `planRowBatch` 15 pure tail tool appends | **1,000** (1,084) | 2.190 / 2.411 / 2.411 | 0.314 / 0.348 / 0.348 | **7.0×** |
| `planRowBatch` 15 pure tail tool appends | 10,000 (10,834) | 29.192 / 30.208 / 30.208 | 1.838 / 2.229 / 2.229 | **15.9×** |
| `planRowBatch` 50-row history head prepend | **220** (239) | 0.027 / 0.028 / 0.028 | 0.005 / 0.007 / 0.007 | **5.4×** |
| `planRowBatch` 50-row history head prepend | **1,000** (1,084) | 0.116 / 0.123 / 0.123 | 0.024 / 0.035 / 0.035 | **4.8×** |
| `planRowBatch` 50-row history head prepend | 10,000 (10,834) | 1.839 / 2.295 / 2.295 | 0.262 / 0.278 / 0.278 | **7.0×** |

### Deterministic Counts

| Count | Before (`32cec457f673`) | After (final head) |
| --- | ---: | ---: |
| `onAccepted(..., idsChanged=false)` out of 60 streaming text deltas | 0 / 60 | **60 / 60** |
| Extra `ThreadFeedNativeAdapter` commits on 10 `idsChanged=false` accepts | 10 | **0** |
| Unchanged non-message rows rebuilt in `mapThreadFeedRows` (8-row mixed fixture) | 7 | **0** |
| `Date.parse` / `Intl` calls on 200 same-day cached `createMessageTimeFormatter` calls | 200 | **0** |
| `createTurnArtifactsCache` rescans on unchanged `feed` reference | 2 | **1** |
| `planRowBatch` parity vs `referencePlanRowBatch` (26 edge cases + 500 randomized steps) | NUL reorder bug | **526 / 526 exact match** |

### Full-App Long-Thread Fixture Parity (`long-thread-perf.test.tsx`, 28,281 lines, 3 runs)

`long-thread-perf.test.tsx` exercises GOAT 2 wire frames, shell cards, thread subscription, baseline persistence, `client-runtime` projection/atoms, `buildThreadFeed`/`deriveThreadFeedPresentation`, and markdown preprocessing — it does **not** mount `ThreadFeedNativeAdapter`, `mapThreadFeedRows`, `planRowBatch`, `createNativeFeedSender`, or `messageTimestamp`. Reported strictly as parity (zero regression, no hot-path extrapolation):

| Metric (3-run median) | Before (`32cec457f673`) | After (final head) | Notes |
| --- | ---: | ---: | --- |
| `loadedLinesAfterPages` / `loadedTurnItems` | 1,530 / 1,060 | 1,530 / 1,060 | Exact match |
| `snapshotsDuringLive` / `directEventsDuringLive` | 5 / 248 | 5 / 248 | Exact match |
| `childStatusRoundSnapshots` / `childExcerptRoundSnapshots` | `[1, 1]` / 0 | `[1, 1]` / 0 | Exact match |
| `turnThreadTargetsMapChanges` / `childTickTargetsMapChanges` | 0 / 0 | 0 / 0 | Exact match |
| `coldOpenMs` / `pageBackMs` / `liveStreamMs` | 4.83 / 242.09 / 891.24 | 9.26 / 272.24 / 971.81 | Wall-clock parity under concurrent worker load (outside native adapter path) |
| `feedDerivationMs` / `markdown100ChunksMs` | 270.93 / 24.34 | 324.27 / 34.12 | Unchanged code paths (`lib/threadActivity.ts`, `lib/markdown*.ts`) |

## Verification Proofs

- `GOAT2_NATIVE_FEED_PERF=1 pnpm --filter @goat/mobile test --maxWorkers=1 src/features/threads/threadFeedNativePerf.test.ts`: **PASS (5/5)**.
- `GOAT2_LONG_THREAD_PERF=1 pnpm --filter @goat/mobile test --maxWorkers=4` (19 additional threads suites): **PASS (104/104; 20 files / 109 tests total)**.
- `pnpm --filter @goat/mobile test --maxWorkers=4 src/reactCompilerCoverage.test.ts`: **PASS (2,026/2,026, 0 bailouts, `deriveThreadFeedPresentation` cached = `[true]`)** (run on `ff6bd5aa1747`; follow-up touched only `messageTimestamp.ts`, a non-React helper, and two `.test.ts` files).
- `pnpm --filter @goat/mobile typecheck`: **PASS (0 errors)**.
- `pnpm check:ratchets`: **PASS** (`frontend-layer-violations: 0 / 0`, `non-null-assertions: 0 / 0`, `casts-to-any: 0 / 0`, `mobile-file-lines-over-1000: 26 / 26`).
- `pnpm lint:oxlint`: **PASS (0 warnings, 0 errors across 12,513 files)**.
- `python3 scripts/check-layers.py --manifests`: **PASS (65 crates, 0 violations)**.
- `node scripts/check-discipline.ts 32cec457f673 HEAD`: **PASS (0 findings)**.
- `NOT RUN:` Native iOS/Android builds, device/simulator/emulator tests, and Release Hermes paired E2E screenshots (explicitly deferred to integration head per lane brief).

## Active Branches/SHAs

| Branch | Owner | Scope | Tip SHA (date) |
| --- | --- | --- | --- |
| `goat2_speed1214_stream` | stream perf lane | `apps/mobile/src/features/threads/**` | `ff6bd5aa1747` (Phase C PASS) + P2 cleanup tip committed & pushed (2026-12-14) |

## Open Gaps

- Release Hermes iOS Simulator / Android emulator paired E2E and on-device frame-time verification handled on the integration head.
