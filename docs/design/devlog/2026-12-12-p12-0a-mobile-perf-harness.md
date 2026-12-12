# P12-0a: mobile 120Hz perf tracing harness, route inventory and stress replay fixtures

Lane: PRD Part 12 Wave A, PABCD lane on mac-studio. Base: `origin/goat2` @ `e4e4d597d2`.
Branch: `feat/p12-0a-mobile-perf-harness`. Class: C3 (new mobile module installed at app start, restart-persisted local
state, read by later Part 12 lanes). Owned paths: `apps/mobile/src/perf/**`, plus one install call in
`apps/mobile/src/App.tsx` and one test mock (see Deviations).

## Findings before planning (base)

- `CADisableMinimumFrameDurationOnPhone` is not in `apps/mobile/app.config.ts` or any plugin. Prebuild uses Expo's
  default template (no `--template` in `apps/mobile/package.json` scripts); npm's `sdk-58` dist-tag is
  `expo-template-bare-minimum@58.0.39`, whose `ios/HelloWorld/Info.plist` sets the key to `true` (58.0.36 does too), and
  `ios.infoPlist` keys merge on top of it. 120Hz is on today; `app.config.ts` stays unchanged (no native fingerprint
  change). A guard test pins it.
- Routes: 102 `createNativeStackScreen` entries, 95 in `apps/mobile/src/Stack.tsx` and 7 from
  `apps/mobile/src/features/settings/goat-settings-screens.ts`; `ComponentCatalog` sits in the `__DEV__` branch, so
  release builds register 101.
- `scripts/lib/unwired-seams.ts` (run by `pnpm check:ratchets`) fails on any new export that only tests use, so the
  module needs a real consumer in the app.
- `.github/scripts/pr-evidence.cjs`: every production file under `apps/mobile/src` (`.ts` included,
  `.github/scripts/pr-evidence.test.cjs:75`) needs head-tied iOS Simulator evidence. A pure-`.ts` change does not avoid it.
- Workspace tab switches live in `features/workspace` reducer state, not navigation state (and that path is not this
  lane's). NAV-02/03/04 are root-stack transitions visible on `rootNavigationRef` (`apps/mobile/src/lib/rootNavigation.ts`).
- The PRD Part 12 text is not in the repository; the flag value sets are this lane's choice under the brief's safe
  defaults (`off` / `rn` / `legacy`).

## Design as built (`apps/mobile/src/perf/`)

| file | role |
|---|---|
| `perfClock.ts` | `perfNow()` (monotonic `performance.now()`); `afterNextPaint()` = two animation frames |
| `latencyRing.ts` | fixed `Float64Array` ring, O(1) allocation-free push, nearest-rank p50/p95/p99, min/max/mean, overwritten and rejected counts, samples over a per-metric budget (null when the metric has none) |
| `perfTrace.ts` | off = `null` state: every mark returns after one comparison, no clock read, no ring. NAV-01..04 begin/painted (a replaced open mark or one open over 10 s is counted as abandoned), named latency metrics, stream chunk -> frame-batch latency (`STREAM-BATCH`), `exportPerfReport()` (schema `goat.mobile.perf.v1`, 2048-sample rings, `percentileMethod`, per-metric `p99Reliable` at >= 1000 samples, `openNavMarks`). Budgets: STREAM-BATCH two 120 Hz frames (the two-frame end point sits at least one frame after the chunk); navigation and route metrics none (their targets belong to the lanes that change those paths). NAV-02..04 belong to the root-stack tracer; other call sites mark NAV-01 |
| `routeInventory.ts` | route -> group for all 102 routes (`dev` = `__DEV__`-only); `navMarkForTransition`: any -> `GoatBot` NAV-02, `GoatBot` -> `Thread` NAV-03, `Home` -> `Thread` NAV-04 |
| `navigationTrace.ts` | attached once at install, before the container mounts (the ref proxy keeps those listeners and re-adds them to every new root); each listener returns after one boolean check while tracing is off. A forward action (`NAVIGATE`, `PUSH`, `REPLACE`, `JUMP_TO`, `SELECT_WORKSPACE_DETAIL`) starts the clock; the container `state` event (a passive effect after the route commit) plus two frames ends it. No-op actions, back pops, `SET_PARAMS`, same-route and mount commits are ignored; the first action of a tap is kept; a pending action older than 1 s is dropped. Records `route:<group>` for every route change and NAV-02/03/04. Method string in every report: tap-to-first-frame, native transition not included |
| `part12Flags.ts` | 8 flags with value sets (safe value first). One record `goat.mobile.part12.v1` in `defaultHotShellKvStore` (synchronous SQLite), read once per process (cached on `globalThis` so a module re-run neither re-reads nor re-counts); changes apply at the next launch. Corrupt JSON, unknown flags and values decode to safe values. Kill switch (`manual`) and restore. Crash-loop guard, release builds only: a launch running a non-safe flag counts as pending (every Android launch, since Android reports `background` until the activity resumes; every iOS launch except a real background launch) until 10 s pass or the app, having been active, leaves that state (a crash emits no AppState event); two pending launches in a row write `killed: crash-loop` and `pendingLaunches: 0` in one record; a foreground launch on safe values ends a streak. Storage: an unreadable record, or an experimental launch that cannot be counted, runs safe values with source `storage-error`; a failed acknowledgement never throws from its timer |
| `stressWorkload.ts` | seeded mulberry32: 28,000-line transcript, 47 children (20 active), 15 tool ops (start, 2 progress, finish), 100 stream chunks whose boundaries split surrogate pairs, ZWJ, regional-indicator, skin-tone, variation-selector, decomposed Hangul, combining-mark, CRLF, tag-sequence and keycap sequences plus one whitespace-only chunk, GOAT Bot followed-thread updates for 6 threads; ordered events with logical `atMs`; FNV-1a fingerprint `004178b7` pinned |
| `stressReplay.ts` | plays a workload into a sink on an injectable scheduler, noting chunks and frame paints for `STREAM-BATCH` |
| `perfHarness.ts` | `installMobilePerfHarness()` (App.tsx module scope): resolves the launch flags, turns tracing on if the record asks, attaches the tracer, samples 120 frames of cadence when tracing turns on (report context `frameCadence`: p50, p95, refresh rate), publishes `globalThis.__GOAT_PERF__` (enable/disable with optional persist, report, reportJson, reset, flags, setFlag, killFlags, restoreFlags, measureFrameCadence, replayStress). The generator and replay load on first `replayStress` call |

Flags (safe value first): `mobile.fastWorkspaceNavigation` off|on, `mobile.conversationPreparation` off|on,
`mobile.botStructuralTimeline` legacy|structural, `mobile.incrementalChildIndex` legacy|incremental,
`mobile.clientCore` rn|rust, `mobile.feedThread` rn|native, `mobile.feedBot` rn|native, `mobile.conversationCache` off|on.

Cost with tracing off: one synchronous KV read at app start, two navigation listeners that return on one boolean
check per dispatched action, nothing per frame.

## Deviations from the brief

- `apps/mobile/src/App.tsx`: one import and one `installMobilePerfHarness()` call at module scope (without a consumer every
  export is an orphan and `pnpm check:ratchets` fails). Not touched by #5464, #5466 or #5467.
- `apps/mobile/src/features/home/splash-screen-coordinator.test.tsx`: mocks the install like the other App.tsx
  module-scope side effects it already mocks (its `rootNavigationRef` stand-in has no `addListener`).
- iOS Simulator evidence is required for this PR and was not produced: mac-studio has no Xcode (`xcode-select` points at
  the Command Line Tools, no `Xcode.app`).
- NAV-01 (tab switch) and real stream call sites belong to the lanes that own `features/workspace` and the thread feed;
  this lane ships `beginNavMark`/`markNavPainted` and `noteStreamChunk`/`noteStreamFramePainted` for them.

## Known limits

- The navigation end point is a JS-side estimate (two frames after a passive effect, late by up to a frame); the native
  transition animation is not measured. Calibrate once against Instruments before gating on absolute numbers.
- Listeners attached by a fast-refresh re-run after the container mounted are not carried over to an Android root
  replacement (dev builds only; cold start is unaffected).
- Release-device qualification is not reachable yet: the `trace` switch and the reports are only reachable through
  `globalThis.__GOAT_PERF__`, and a Release Hermes build has no JS console. It needs a diagnostics entry point (for
  example a Settings diagnostics row) from a later lane.
- The crash-loop guard's AppState reading at bundle load is taken from React Native 0.88 sources
  (`RCTAppState.mm`, `AppStateModule.kt`) and has not been observed on a device.

## Audits

- A-gate, Grok 4.7 (thread thr_ec2d59eb5b84661e9978488277bd6387): PASS-WITH-FIXES. P1 nav end point -> two frames,
  method documented, forward-action allowlist, TTL. P1 crash-loop false reverts -> release-only guard, background
  launches ignored, background = healthy, one-write revert, `globalThis` launch cache. P2 root replacement -> attach once
  before mount. P3 template version: re-checked, `sdk-58` = 58.0.39.
- A advisor, Opus 5.5 via `aside exec`: could not read the worktree; its checklist added two-frame paint, action
  allowlist, 1 s TTL, background-healthy rule, 2048 rings and `p99Reliable`, CRLF/tag/keycap/whitespace split cases.
- C-gate, Grok 4.7 (same thread, round 2): PASS. P2 safe launch did not end a streak -> fixed, regression test failed
  before the fix. P2 devlog described the pre-audit design -> this rewrite. P3 two-frame helper and production guard
  untested -> `perfClock.test.ts`, `part12Launch.test.ts`. P3 fast refresh after mount -> Known limits.
- C advisor, Opus 5.5 via `aside exec` with absolute worktree paths and `--permission full-access` (read-only prompt;
  the default permission blocked every worktree read): PASS-WITH-FIXES. P1 an SQLite error in the module-scope install
  could crash every launch -> `storage-error` path, guarded acknowledgement. P1 every nav and stream sample counted over
  the one-frame budget -> navigation and route metrics carry no budget, STREAM-BATCH two frames, frame cadence in every
  report. P2 Android cold launches read `background` (confirmed in `AppStateModule.kt`) -> every Android launch counts.
  P2 app-switcher kills counted as crashes -> leaving the active state proves the launch. P2 Release qualification and
  NAV-02..04 ownership -> Known limits and the `beginNavMark` comment. Rebutted: fast-refresh double counting (the ref
  proxy's unsubscribe also calls `current?.removeListener`, `createNavigationContainerRef.tsx`).
- C advisor round 2 (same setup): PASS; every round-1 finding fixed or rebuttal accepted, no new P0/P1. Taken from its
  notes: the ring's header comment and a budget-free `measureFrameCadence` whose result refreshes report cadence.

## Gates (PR head)

- `pnpm --filter @goat/mobile typecheck`: exit 0.
- `pnpm --filter @goat/mobile test -- src/perf/ src/reactCompilerCoverage.test.ts src/colorClassCoverage.test.ts
  src/startupModuleGraph.test.ts` (the package script runs the whole unit and react projects): exit 0, 1025 files,
  every test passed except one skip that exists on the base.
- `pnpm check:ratchets`: exit 0; no new unwired exports.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Guard tests checked against mutations: a renamed stack route and `CADisableMinimumFrameDurationOnPhone: false` both
  fail `routeInventory.test.ts`; the safe-launch streak test fails without its fix.

NOT RUN: iOS Simulator boot of a Release Hermes build (mac-studio has no Xcode); PR Evidence stays red until it runs on an
Xcode Mac.
NOT RUN: physical-device 120 Hz numbers and Instruments calibration of the tap-to-first-frame end point.
NOT RUN: Android emulator.

