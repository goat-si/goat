# P12-0a: mobile 120Hz perf tracing harness, route inventory and stress replay fixtures

Lane: PRD Part 12 Wave A, PABCD lane on mac-studio. Base: `origin/goat2` @ `e4e4d597d2`.
Branch: `feat/p12-0a-mobile-perf-harness`. Class: C3 (new mobile module wired at app start, restart-persisted local
state, read by later Part 12 lanes). Owned paths: `apps/mobile/src/perf/**`, plus a one-call wiring site in
`apps/mobile/src/App.tsx` (see Deviations).

## Findings before planning (base)

- `CADisableMinimumFrameDurationOnPhone` is not in `apps/mobile/app.config.ts` or any plugin. Prebuild uses Expo's
  default template (no `--template` in `apps/mobile/package.json` scripts); `expo-template-bare-minimum@58.0.39`
  (the `sdk-58` tag) ships `ios/HelloWorld/Info.plist` with `CADisableMinimumFrameDurationOnPhone = true`, and
  `ios.infoPlist` keys merge on top of it. 120Hz is therefore on today; `app.config.ts` stays unchanged (no native
  fingerprint change). The guard test pins that our config never sets the key to `false` and that prebuild keeps the
  default template.
- Routes: 102 `createNativeStackScreen` entries, 95 in `apps/mobile/src/Stack.tsx` and 7 from
  `apps/mobile/src/features/settings/goat-settings-screens.ts`; `ComponentCatalog` is inside the `__DEV__` branch, so
  release builds register 101.
- `scripts/lib/unwired-seams.ts` (run by `pnpm check:ratchets`) fails on any new exported TS declaration that no
  other production file mentions and its own file mentions once. Exports used only by tests fail the gate, so the
  module needs a real consumer in the app.
- `.github/scripts/pr-evidence.cjs`: every production file under `apps/mobile/src` (`.ts` included,
  `.github/scripts/pr-evidence.test.cjs:75`) needs head-tied iOS Simulator evidence. A pure-`.ts` change does not avoid it.
- Workspace tab switches live in `features/workspace` reducer state (not navigation state), a path this lane must not
  touch. NAV-02/03/04 are root-stack transitions visible on `rootNavigationRef` (`apps/mobile/src/lib/rootNavigation.ts`).
- The PRD Part 12 text is not in the repository; the flag value sets below are this lane's choice under the brief's
  safe defaults (`off` / `rn` / `legacy`).

## Design (`apps/mobile/src/perf/`)

| file | role |
|---|---|
| `perfClock.ts` | monotonic `performance.now()` (Hermes and Node both have it) |
| `latencyRing.ts` | fixed-capacity `Float64Array` ring, O(1) push, nearest-rank p50/p95/p99, min/max/mean, overwritten count, frames over the 8.33 ms budget |
| `perfTrace.ts` | one module boolean gates everything; when off every mark returns before reading the clock and no ring exists. NAV-01..04 begin/painted marks (a new begin abandons the open mark; marks older than 10 s are dropped as abandoned), stream chunk arrival -> frame-batch painted latency, `exportPerfReport()` / JSON (schema `goat.mobile.perf.v1`) with the Part 12 flag snapshot |
| `routeInventory.ts` | every route name -> group (`root`, `thread`, `bot`, `thread-sheet`, `settings`, ...) and dev-only marker; `navMarkForTransition(from, to)`: any -> `GoatBot` NAV-02, `GoatBot` -> `Thread` NAV-03, `Home` -> `Thread` NAV-04 |
| `navigationTrace.ts` | attaches to `rootNavigationRef` only while tracing is on: `__unsafe_action__` (dispatch = tap) begins the mark for the pending transition, the `state` event (after commit) plus one animation frame marks it painted |
| `part12Flags.ts` | registry of the 8 Part 12 flags with value sets and safe defaults; one KV record (`goat.mobile.part12.v1` in `defaultHotShellKvStore`) read once per launch into a frozen snapshot; overrides apply at the next launch (no mid-session path flip); kill switch forces every flag to its safe value; corrupt or unknown values decode to safe defaults; crash-loop guard: a launch with any non-safe flag counts as pending until it survives 10 s, and two pending launches in a row revert to safe defaults |
| `stressWorkload.ts` | seeded (mulberry32) generator: 28,000-line thread, 47 children (20 active), 15 tool ops (start/progress/finish), 100 streaming chunks with chunk boundaries inside surrogate pairs, ZWJ emoji, regional-indicator flags, skin tones and decomposed Hangul, GOAT Bot followed-thread updates; ordered replay events with logical `atMs`; FNV-1a fingerprint pinned by the test |
| `stressReplay.ts` | plays a workload's events into a caller sink on an injectable scheduler, reporting stream chunk -> painted latency through `perfTrace` (Vitest: fake scheduler; device: real frames) |
| `perfHarness.ts` | `installMobilePerfHarness()`: reads the Part 12 record once, re-enables tracing if it was left on, exposes `globalThis.__GOAT_PERF__` (enable, disable, report, reportJson, reset, flags, setFlag, killFlags, replay) |

Flags (safe default first): `mobile.fastWorkspaceNavigation` off|on, `mobile.conversationPreparation` off|on,
`mobile.botStructuralTimeline` legacy|structural, `mobile.incrementalChildIndex` legacy|incremental,
`mobile.clientCore` rn|rust, `mobile.feedThread` rn|native, `mobile.feedBot` rn|native, `mobile.conversationCache` off|on.

## Deviations from the brief

- `apps/mobile/src/App.tsx`: one import and one `installMobilePerfHarness()` call at module scope. Without it every
  export is an orphan and `pnpm check:ratchets` fails. Not touched by #5464, #5466 or #5467.
- iOS Simulator evidence is required (any production `apps/mobile/src` file). Planned in D: `GOAT Dev iPhone`, Hermes build
  of the head, app past the splash screen, `__GOAT_PERF__` report captured.
- NAV-01 (tab switch) call site and real stream call sites belong to the lanes that own `features/workspace` and the
  thread feed; this lane ships the API, the replay consumer and the navigation tracer.

## Tests (`apps/mobile/src/perf/*.test.ts`)

- `latencyRing.test.ts`: percentiles on known data, wrap-around, overwritten count, budget misses.
- `perfTrace.test.ts`: off = zero clock reads and zero rings; NAV begin/paint, abandon, timeout; stream batches; JSON shape.
- `navigationTrace.test.ts`: fake ref emitting action/state events -> NAV-02/03/04 samples; no listeners while off.
- `part12Flags.test.ts`: defaults, corrupt JSON, unknown values, next-launch semantics, kill switch, crash-loop guard.
- `stressWorkload.test.ts`: exact counts (28,000 lines, 47/20 children, 15 tool ops, 100 chunks), determinism and
  pinned fingerprint, well-formed UTF-16 after concatenation, the split cases present.
- `routeInventory.test.ts`: Babel-parsed route names from both source files equal the inventory; 101 release + 1
  dev-only (`__DEV__` branch); `SETTINGS_SCREENS` and `goatSettingsScreens` spread into the stack; NAV targets exist;
  `app.config.ts` never sets `CADisableMinimumFrameDurationOnPhone` to `false` and prebuild keeps the default template.

## Gates (exact head)

`pnpm --filter @goat/mobile typecheck`; `pnpm --filter @goat/mobile test -- src/perf/ src/reactCompilerCoverage.test.ts
src/colorClassCoverage.test.ts src/startupModuleGraph.test.ts`; `pnpm check:ratchets`;
`node scripts/check-discipline.ts origin/goat2 HEAD`.

