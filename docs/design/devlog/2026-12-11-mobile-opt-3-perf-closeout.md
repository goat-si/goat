# Mobile Opt 3: KaTeX off app start, bounded review ids, draft flush on background, usage seam

## Goal

Close the three open performance gaps from Mobile-Opt-2 (`2026-12-11-mobile-opt-2-bundle-hydration.md`, #5158) and
remove one `packages/v1` import from the web usage seam:

1. KaTeX and `remark-math` stop running when the mobile App root loads.
2. The review patch-id intern table in `apps/mobile/src/features/review/reviewModel.ts` gets a bound.
3. A still-debounced composer draft write lands when the app leaves the foreground.
4. `DailyTotals` and `formatDayShort`, used by `apps/web/src/v1/seam/goat2/usage/UsageDailyChart.tsx`, live in
   `@goat2/usage-model`.

## Baseline & Audit Evidence

Baseline `f95b46c374` (goat2, 2026-12-11). TypeScript-only machine; no cargo, Xcode or simulator.

- Observed: since #5142, `apps/mobile/index.ts` loads `App.tsx` after the first frame, so
  `apps/mobile/scripts/measure-startup-modules.mts` from the bundle entry alone counts 961 startup modules and calls
  KaTeX "not loaded at startup". Measured with App as a second root (the same two entries
  `src/startupModuleGraph.test.ts` walks): 5,008 modules, and KaTeX enters through
  `App.tsx -> state/threadOutboxDelivery.ts -> lib/composerContext.ts -> packages/v1/shared/src/composerInlineTokens.ts
  -> packages/v1/shared/src/markdownMath.ts -> remark-math -> micromark-extension-llm-math/dev/lib/html.js -> katex`.
- Inferred from code: `markdownMath.ts` is the only workspace importer of `remark-math`; mobile reaches it only through
  `composerInlineTokens.ts` (`markdownMathRanges`). `packages/v1` files stay verbatim (`scripts/v1-lift.py --check`).
- Inferred from code: `reviewModel.ts` interned patch ids in a `Map` that never forgot, with ids `p<size>`.
- Inferred from code (lane D): drafts debounce 200 ms and write through one serialized queue; no write ran on
  `AppState` background/inactive.
- `@goat2/client` cannot hold the usage helpers: its ratchet allows only `@goat2/contracts-rs`, and `DailyTotals`
  names `UsageProviderKind` from `@goat/contracts`. `@goat2/usage-model` already depends on both.

## Decisions

- KaTeX: `apps/mobile/metro.config.js` gets a `resolveRequest` that hands every mobile import resolving to
  `packages/v1/shared/src/markdownMath.ts` the stand-in `apps/mobile/src/lib/markdownMathDeferred.ts` (map in
  `apps/mobile/startup-module-redirects.js`), except imports made by the stand-in itself. The stand-in exports the same
  API, returns no ranges for text without any of `$ \\ \` ~` (every opener the real parser accepts contains one), and
  loads the real module with a literal relative `require` on first need (the package export has only an `import`
  condition, which `require` does not match). Web and `packages/v1` are unchanged. The startup guard follows the same
  map, and `metro.config.test.ts` drives the real resolver.
- `measure-startup-modules.mts` gains `--root <path-part>` so the deferred App root can be counted.
- Review ids: `BoundedLruCache` of 256 entries and a monotonic counter, so an evicted key never shares an id with a
  live one. Accepted (review P2): a review whose patch falls out after 256 other distinct patches gets a new id on
  reparse and loses viewed and selection marks (expansion is keyed by path and stays). Deriving ids from the scoped
  cache key would break the compact row-id invariant Mobile-Opt-2 recorded.
- Draft flush: `installComposerDraftBackgroundFlush(appState)` in `use-composer-drafts.ts` takes `AppState` from
  `App.tsx` (`appServiceDisposers`, disposed on Fast Refresh replace). A static `react-native` import in the state
  module (lane D's first cut) broke suites that load drafts without React Native mocks. On background or inactive it
  calls the existing `flushComposerDrafts()` once drafts have loaded or a write is pending; review P3 found that
  skipping when only a write was in flight lost the retry if that write failed. Typing keeps the 200 ms debounce.
- Usage: `packages/usage-model/src/dailyTotals.ts` owns `DailyTotals` and `formatDayShort`; `ledgerChart.ts` uses
  them; a test pins label parity with the GOAT 1 helper and assignability both ways. `scripts/ratchets.json` is
  unchanged (`--lower` would also lock other lanes' gains); `docs/v1-lift-inventory.md` is unchanged.
- Review: one Codex `gpt-6.1-terra` (high) round on `f95b46c374..98ff16bb3e`: no P0/P1; P3 fixed in `8c69ae9975`,
  P2 accepted above.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `mobile-opt-3-perf-closeout` | Mobile-Opt-3 lead (Opus 5.5) | all of the above | see the PR head (2026-12-11) |
| lane C (shared worktree) | Codex `gpt-6.1-terra` high | review patch ids | taken into `137f2673e2` |
| lane D (shared worktree) | Codex `gpt-6.1-terra` high | draft flush audit and tests | reworked into `11d870e45e`, `8c69ae9975` |

## Verification Proofs

`expo export --platform ios --no-bytecode --no-minify --source-maps`, then
`node scripts/measure-startup-modules.mts <export> --root apps/mobile/src/App.tsx` (observed, static count):

| Metric | `f95b46c374` | after `08d83a7780` (with lanes C/D in the tree) | Change |
|---|---|---|---|
| Modules run when the App root loads | 5,008 | 4,996 | -12 |
| Their code (unminified bytes) | 36,980,512 | 36,290,499 | -690,013 (-1.9%) |
| Modules in the bundle | 6,234 | 6,235 | +1 (the stand-in) |
| JS bundle bytes | 50,496,196 | 50,498,808 | +2,612 |
| `--why katex/dist` | chain above | not loaded at startup | |

RED before GREEN (observed):

- `src/startupModuleGraph.test.ts` with `markdownMath.ts` listed as deferred failed before the walker followed the
  redirect, and passes after.
- `reviewModel.test.ts` with size-based ids restored: 2 failures (`expected 2 to be 266`); 17/17 after.
- `use-composer-drafts.test.ts` with the flush disabled: in-flight order, background and inactive fail
  (`expected [] to have a length of 1 but got +0`); the failed in-flight retry test failed before `8c69ae9975`.

Gates on `8c69ae9975` (observed):

- `pnpm exec vp test run --project unit --project react` in `apps/mobile`: 924 files, 8,529 passed, 3 failed, 1
  skipped. The 7 failing files (`GoatBotQuestionAnswer`, three `GoatBotTimelineRow*` with `__DEV__ is not defined`,
  `ThreadDetailScreen.render-isolation`, `freezeGuard`, `reactCompilerCoverage` for `ProtectedSecretValue.tsx` and
  `NewChatOrTerminalSheet.tsx`) fail identically on `f95b46c374` (re-run there with the same command).
- `startupModuleGraph.test.ts`, `hermesRuntimeSafety.test.ts`, `AppSymbol.test.tsx`, `colorClassCoverage.test.ts`,
  `dependency-graph.test.ts`, `metro.config.test.ts` and the new tests pass.
- `@goat2/client` 147 files / 1,502 tests; `@goat2/usage-model` 7 files / 53 tests; `apps/web`
  `src/v1/seam/goat2/usage` 13 files / 52 tests: all pass.
- `pnpm -r --workspace-concurrency=1 typecheck`, `pnpm check:ratchets` (`v1-seam-pkg-v1-imports` 149 / 201),
  `pnpm check:parity` (0 findings), `pnpm check:i18n` (0 problems), `python3 scripts/v1-lift.py --check` (0 problems),
  `node scripts/check-discipline.ts f95b46c374 HEAD` (0 findings): all exit 0.

NOT RUN: Hermes bytecode export (`.hbc` size), simulator boot and screenshot on `GOAT Dev iPhone` (this machine runs no
Xcode; the PR Evidence check needs it from a lane Mac), Android emulator, on-device timing or heap measurement (module
counts are static), Fast Refresh in a dev session, cargo (no Rust changed).

## Open Gaps

1. Simulator evidence for the PR head (`scripts/pr-evidence-upload.sh`) from a Mac with Xcode.
2. Per-thread keep-alive atom families in `apps/mobile/src/features/review/reviewState.ts` (selected section,
   expanded, revealed and viewed file ids) grow with each thread opened for review; each holds only ids a person
   clicked. Not bounded here.
3. `installHotShellPersistence` (`apps/mobile/src/state/shell.ts`) throttles its writes and has no background flush
   either; it is a cache, so a lost write costs a slower first frame, not data.
4. The rest of the remark/micromark stack (about 1.3 MB) still starts with the App root: the thread feed renders
   Markdown.
