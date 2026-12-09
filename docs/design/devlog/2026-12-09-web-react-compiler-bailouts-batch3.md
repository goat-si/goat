# Web: React Compiler bailouts, batch 3 (45 -> 0)

## Goal

Make every remaining component and hook in `apps/web/src` that React Compiler leaves uncompiled compile, with the same
runtime behavior, and lock `react-compiler-bailouts` at the new count (target 0) in `scripts/ratchets.json` and
`scripts/react-compiler-bailouts.json`. No new `react-effect-hooks` or `manual-memo-hooks` findings, no casts to
`any`. Owner scope (Part 3): all of `apps/web/src` except `apps/web/src/planned/`, `apps/web/src/onboarding/`,
`apps/web/src/settings/MachinesSettingsPage*` and `apps/web/src/v1/seam/goat2/pullRequests*` (other lanes); none of
the 45 lives there.

## Baseline

`origin/goat2` `3676f7f336` (2026-12-09): `node scripts/react-compiler-bailouts.ts` prints 45 bailouts in 4383 files,
the 45 entries of `scripts/react-compiler-bailouts.json`. Batch 2
([2026-12-09-web-react-compiler-bailouts-batch2.md](./2026-12-09-web-react-compiler-bailouts-batch2.md)) left them because
compiling them would cache a render-time read of state React does not track (ref, clock, module cache, client
snapshot, port capability) on fewer inputs, or because they sit in pinned GOAT 1 lifts.

## Plan

Compiler facts, checked on probe files with `oxc-transform-react` (the compiler apps/web ships):

1. A call to a `use*` function that calls no hook is never cached, and its result is a reactive value: everything
   derived from it is recomputed when it changes. A closure passed to it may read and write refs without a diagnostic.
   The compiler compiles only functions that call hooks or return JSX, so such a function is left as written.
2. A call such as `fmt(x, now())` in a compiled component is cached on `x` alone; a value read through rule 1 is a key.
3. `try/finally` and a `throw` statement inside `try` block a whole function; a call that throws (`raise`) does not.
4. `.current` on a binding whose name does not end in `Ref` is treated as a plain value (frozen when it comes from
   props or a hook).

Rewrite rules:

- **Render-time reads and writes that must stay per render** go through `useRenderPhase(run)`
  (new `apps/web/src/lib/renderPhase.ts`, rule 1): render-time ref caches and writes (scope epochs, latest-value refs
  read in render), clock reads (passed as `nowMs`), module caches (`uncertainMerges`, PR people/milestone entry caches),
  client snapshot and host flag reads, forge port capability calls (`supports*()`, which read mutable sets while the
  port keeps one identity) and `document.documentElement.lang`. The closure holds only those reads and writes. A
  render-time cache keeps its identity: the closure returns the cached value itself (useThreadSearch, the sidebar
  caches, useListProps' held props); only useViewedFiles, whose entry is mutated in place, reads a copy of its fields.
  This keeps exactly the uncompiled reads, so a discarded render behaves as before (batch 2's `useLatestRef` attempt
  failed a test on that point).
- **try/finally** moves into a module function. Where the cleanup is a guard another queued microtask could read
  (`useForkPaletteItems` `inFlightRef`, the device actions), the handler body moves statement for statement (same
  microtask). Where the cleanup only resets React state or a guard checked by later user events or timers, the handler
  uses `runThenCleanup(work, cleanup)` (new `apps/web/src/lib/runThenCleanup.ts`): cleanup runs one microtask later.
- **throw inside try** becomes `raise(error)` (existing `apps/web/src/lib/raise.ts`).
- **Frozen-value mutation**: rename a ref binding so it ends in `Ref` (rule 4), replace a mutated gesture object with a
  fresh one in its ref, or move entry mutations into module functions.
- **Use before declaration**: move the `useEffectEvent`/handler above the effect that calls it, or the effects below it,
  keeping effect order.
- **Pinned GOAT 1 lifts**: edit the adapted file and record its new SHA-256 in its `scripts/v1-lift.d/*.txt` line (the
  documented adaptation path); palette `split:` folder pin updated the same way.
- Suppression comments, manual memo and the sidebar render caches follow the same rules case by case; each case is
  written below under Decisions.

Safety check for every function that starts compiling: read its compiled output (probe script on the oxc compiler) and
confirm no render-time read of state outside React is cached on fewer inputs, every effect keeps its dependency array,
and no hook moved behind an early return.

## Verification Plan

`pnpm --filter @goat2/web typecheck`; `pnpm check:ratchets` exit 0 with `react-compiler-bailouts` at the new max,
`react-compiler-unlisted-bailouts` 0/0 and `react-effect-hooks`/`manual-memo-hooks` not higher;
`python3 scripts/v1-lift.py --check` 0 problems; `node scripts/check-discipline.ts origin/goat2 HEAD`. Focused vitest
for every touched component in the `unit` and `unit-compiled` projects and the browser project where a browser test
exists. New unit tests for the two helpers and a compiled-path test that pins the per-render semantics
(a render-time read changes without a prop change and the compiled component shows it).

## Decisions (build)

Result: 45 -> 0 bailouts; `react-compiler-bailouts` max 45 -> 0, `manual-memo-hooks` max 144 -> 126 (the current count); `react-effect-hooks` stays 194/194. Every converted function was checked on its compiled output
(probe on `oxc-transform-react` 0.152.0).

- try/finally, statement for statement in a module function (same microtask): DevicePanel, DeviceWorkspace,
  PullRequestComposer, SidebarOpenSubagent, WorktreeTableSection#Inventory, MergeBackControl, useForkPaletteItems,
  useViewedFiles, V1ThreadTimelineBody (fork guard, `timelineHelpers.tsx`), UpdateEverythingDialog
  (`fleetUpdateRequests.ts`: a check's answer inside the try, an apply's answer after the finally, as before),
  useV1RequestDock (`requestDockRequests.ts`, A-Gate P1), ComposerPromptEditor (synchronous `whileSyncingExternal`).
- try/finally through `runThenCleanup` (cleanup one microtask later): DeviceAuthModal (state resets; the scan effect's
  local guard is checked by a 10 s interval), LocalGitActionsControl (`actionBusy` is checked by click handlers only),
  usePrActions (`busy` checked by user actions), ComposerVoiceControl `transcribeRecording` (clears the controller only
  when it is still the same one). A-Gate P2 accepted: React schedules these non-event updates as a task, so no render
  lands in the one-microtask gap, and nothing queued in it reads these guards.
- throw inside try -> `raise`: PrAssignees, PrMilestone, usePrActions, ComposerVoiceControl, useComposerPullRequestSource,
  useV1RequestDock (handoff take-over).
- `useRenderPhase` (render-time reads and writes kept per render): latest-value and scope refs (HostedBrowserWebview,
  ComposerVoiceControl, useThreadComposerState, useComposerTriggers, ComposerPromptEditor, PresentRightPanel,
  UpdateEverythingDialog, useTimelineFollow, usePrActions, useV1RequestDock, useComposerIssueSource,
  useComposerPullRequestSource, ThreadFind, useSidebarRowActions), clock (SidebarOpenSubagent, Inventory,
  useComputerUseSessions, useSteerHandoff, useAssetUrlState), module caches and snapshots (MergeBackControl,
  PrAssignees/PrMilestone entry caches, LocalGitActionsControl snapshot and port capabilities, useForkPaletteItems,
  usePrActions capabilities, useThreadSearch port and searcher, useComposerAttachmentUploads, useV1RequestDock machine,
  V1ThreadTimelineBody fork history projector and module caches, DeviceAuthModal document language), render-time caches
  that keep identity (useSidebarCards, useClosedLaunchGroups, ThreadSidebarArchivedView, ThreadSidebarListShown
  partition, useListProps held props, useClientSettings, RailMorePopover mount geometry, useAssetUrls, useThreadSearch,
  ComposerPromptEditor initial content), and render-built handlers the compiler flags (SidebarThreadHoverPreview clone,
  V1ThreadTimelineBody fork and html-render handlers).
- Frozen values: palette `cloneLookupGeneration` -> `cloneLookupGenerationRef` binding; DeviceStreamView stores a fresh
  wheel gesture in its ref; PrAssignees/PrMilestone entry writes in module functions.
- Use before declaration: HostedBrowserWebview `remountCrashedWebview`, ComposerVoiceControl push-to-talk effect (still
  the last effect), PrMilestone effects (same order after the debounce effect), useV1RequestDock `swapComposerText`,
  useListProps `shownAt`. Effect order is unchanged in every file.
- Manual memo: member-expression deps read into locals (useThreadComposerState, V1ThreadTimelineBody); `runShellCommand`
  gains its missing `webT` dependency; useComposerAttachmentUploads' and useListProps' useCallbacks dropped (the
  compiler keys them on the same values, checked); ThreadSidebarListShown's nine ref-reading row callbacks are made
  once in `useSidebarRowActions` and call the latest `props.on*` (already stable wrappers from useListProps).
- Module counter: `++sidebarCommits` in `nextSidebarCommit()`.
- Pinned GOAT 1 lifts edited and re-pinned in `scripts/v1-lift.d` (browser, device, pr_panel, palette `split:`);
  HostedBrowserWebview reaches the helper through `seam/goat2/renderPhase.ts` (web-v1-lift-outward-imports).
- Found by the A-Gate: compiled code reads a module `let` once, so `const epoch = cacheEpoch; ... epoch !== cacheEpoch`
  became always false in assetUrls (useAssetUrlRefresh already compiled on base with this bug). Epoch reads now go
  through `currentCacheEpoch()`; `assetUrls.test.tsx` (unit-compiled) fails on base and passes here. No other touched
  file reads a module `let` from a compiled function.
- Guard for the helper: `src/lib/renderPhase.test.tsx` checks it compiles to `return run()` with the app's settings,
  that vite.config.ts keeps the default compilation mode, and (compiled) that a render-time read follows the outside
  value; the last test fails when the read bypasses the helper. A `"use no memo"` directive would also pin it but
  raises `manual-memo-directives` (max 0), so the test guards it instead.
- Excluded paths (planned/, onboarding/, MachinesSettingsPage*, seam/goat2/pullRequests*): no bailout lived there.
- Files kept under 1000 lines (file-lines-over-1000 9/9) by moving the new module functions into sibling files.

## Owner review follow-up (2026-12-09): useRenderPhase ledger and measured performance

The owner's review of PR #4811 objected that 0 bailouts moved 45 visible bailouts into 79 (77 at the time)
`useRenderPhase` calls nobody tracked, and that a `perf(web):` title needs measurements.

New ratchet `use-render-phase-calls` (scripts/lib/ratchets.ts, the AST pass beside `manual-memo-hooks`; test in
scripts/lib/ratchets.test.ts): every `useRenderPhase(` call in apps/web production code, tests and the definition
excluded. It starts at 49, down from 77.

Replaced (28 calls), each checked on the compiled output and the touched files' tests:

- Latest-value refs that only handlers, effects or timers read -> `useLatestRef` (written at commit, before any layout
  effect, passive effect or handler): HostedBrowserWebview hibernation request (through `seam/goat2/latestRef.ts`),
  ComposerPromptEditor callbacks, PresentRightPanel closer, useTimelineFollow follow state (its layout effects run after
  the write), useV1RequestDock active request, useSidebarRowActions, ThreadSidebarList delegated handlers and row refs,
  useClosedLaunchGroups groups, UpdateEverythingDialog's four refs. useThreadComposerState writes its five refs in one
  justified `useInsertionEffect` (the same commit-time write) because its handlers also write them ahead of a render.
- Made-once values -> `useState` initializers: useClosedLaunchGroups actions, the pointer sensor options, the composer PR
  retry function, the computer-use active projection.
- Host snapshot reads -> `useSyncExternalStore` subscriptions (now also re-render when the value changes):
  `useScopeMachine` (vcsLiveWatch.ts) for LocalGitActionsControl, the request dock's machine, useForkPaletteItems'
  remoteSideChatFork flag (`watchHostStatus`, as useRemoteThreadCommandsFlag does).
- Forge port capability reads keyed on `useForgePort`'s version, which `notify()` bumps on every capability change while
  a component is subscribed: `forgeCapabilities(port, version)` (forgePort.ts), usePrActions'
  `supportsPrCapabilities`, the composer PR port `composerPrPortOf(port, version)`.
- Pure argument-keyed caches and the once-per-key undecodable log in V1ThreadTimelineBody: plain calls (the log still
  runs on every render in the compiled output).

Kept (49), with the reason each needs a render-time read or write:

- Epoch and scope invalidation that must happen in the render that sees the change, including renders React discards
  after a state update during render (useTimelineFollow guard reset, usePrActions scope epoch and busy reset, the request
  dock's draft switch and active index, useComposerIssueSource, useComposerPullRequestSource query epoch and reopen flag,
  ComposerVoiceControl scope generation, ThreadFind, useViewedFiles' in-place entry).
- Clock reads: expiry that a timer re-renders for (useSteerHandoff, useComputerUseSessions, asset URL freshness) and two
  relative-time labels (SidebarOpenSubagent, WorktreeTableSection) that the uncompiled code recomputed on every render;
  a ticking clock store would change when they refresh.
- Module or external state with no subscription: MergeBackControl's uncertain merges, the PR people and milestone entry
  caches, the palette port's cards, searcher and connection, the host HTTP base, attachment upload fallbacks, the
  document language, the sidebar route reveal.
- Render-time identity caches whose identity downstream code compares: useSidebarCards, sidebar partition, archived
  view caches, useListProps held props, useClientSettings, useAssetUrls, useThreadSearch, ComposerPromptEditor initial
  content, RailMorePopover's mount geometry.
- Another component's ref and handlers React Compiler flags: composer handle checks (composerReply, the timeline),
  the timeline's fork and html-render handlers, SidebarThreadHoverPreview's clone, useComposerTriggers' state ref (a
  commit-time write failed a test on discarded renders in batch 2).
- The timeline's stateful fork history projector (four calls).

### Measured: `browser-perf` (apps/web), base vs this branch

Run on `macmini-cf` (idle Mac mini, 10 cores; the owner's daily Mac was not used) in the shared review worktree, the whole
`browser-perf` project (`vitest run --project browser-perf --no-file-parallelism`, React Compiler on, headless Chromium).
Base `993007e7fe` (goat2 at the merge point), 4 runs; branch head `d4142bdfa9`, 2 runs (`ebf8623454`, 2 earlier runs,
matches). Runs alternated base/head; all 10 files passed every run. Render counts are deterministic; task milliseconds
vary 15-30% between base runs on several scenarios.

| Scenario | Renders base -> head | Main-thread task ms, base runs / head runs |
|---|---|---|
| Q21 coordinator streaming | 31.7k -> 24.0k (-24%) | 2282/2251/2270/2308 / 2175/2228 (-3%) |
| Q21 coordinator correctness | 31.4k -> 24.4k (-22%) | 1996/1992/2002/2033 / 1882/1964 (-4%) |
| Q21 coordinator cards | 8.6k -> 7.0k (-18%) | 1199/1112/1097/1102 / 1142/1094 (-1%) |
| Q5 tail append (avg) | 507 -> 444 (-12%) | 61/65/63/49 / 69/63 (noise) |
| Q5 long append (avg) | 600 -> 530 (-12%) | 95/92/95/92 / 93/84 (-6%) |
| Q5 first render | 4596 -> 4526 (-2%) | 512/489/490/497 / 492/526 (noise) |
| Q5 remote burst, 60 changes | 1780 -> 1720 (-3%) | 1099/1152/1127/901 / 1136/1211 (noise) |
| Q5 mesh churn | 2349 -> 2320 (-1%) | 5102/5031/5107/5039 / 5070/4988 (-1%) |
| Q5 scroll | (frames) p95 24 ms both | 3035/3192/3083/3339 / 3044/3074 |
| Agents: 100-row scroll | 60 fps both, 0 long frames | |

Reading: compiling these components removes about a quarter of the component renders while a coordinator thread
streams, and an eighth on a tail append, because compiled parents now pass stable elements and callbacks. The
main-thread time those renders cost was small: task time moves 1-6% in the streaming scenarios and stays inside the
run-to-run spread elsewhere, and frame times do not change. The PR is therefore titled `refactor(web):`, with these
numbers; it claims fewer renders, not a measured speed-up.

## Audit

A-Gate plan audit (xai/grok-4.7 xhigh, owner directive 2026-12-09), round 1 on `57da7ba036`: FAIL with three P1s, all
folded: (1) the helper's correctness depends on the compilation mode -> guard test; (2) assetUrls epoch snapshot
aliased by the compiler -> `currentCacheEpoch()` plus a red-first compiled test; (3) sidebar caches must keep identity
(they return the cached value) and useV1RequestDock keeps module functions. P2s: pins updated; `runThenCleanup` delay
accepted with the reasoning above.

C-Gate round 1 (xai/grok-4.7 xhigh) on `036a0aed17`: PASS, no findings. Round 2 (same reviewer, continued) on the owner
follow-up `2ffe098fe8..d4142bdfa9`: PASS, no findings; its one optional idea (RailMorePopover through a `useState`
initializer) is the form React Compiler flags (a ref read in a state initializer, batch 2), so that call stays.

## Verification Proofs

On the branch after the owner follow-up (2026-12-09): `node scripts/react-compiler-bailouts.ts` 0 bailouts;
`pnpm --filter @goat2/web typecheck` exit 0; `pnpm check:ratchets` exit 0 (react-compiler-bailouts 0/0,
use-render-phase-calls 49/49, manual-memo-hooks 126/126, react-effect-hooks 194/194, file-lines-over-1000 9/9);
`python3 scripts/v1-lift.py --check` 0 problems; `node scripts/check-discipline.ts` 0 findings; `node --test
scripts/lib/ratchets.test.ts` 18/18. vitest unit over src/v1/seam, src/host, src/threads, src/lib, src/v1/browser,
src/v1/components: 598 files, 3949 passed, 1 skipped; unit-compiled: 41 files, 376 passed; browser, the 34 files next to
touched code: 322/323 in the parallel batch, the one failure (V1ThreadRightPanel tab-width matcher timeout, also seen
before this follow-up) passes 3/3 alone. Red-first: renderPhase.test.tsx and assetUrls.test.tsx fail on the base
sources and pass here. browser-perf numbers above.

NOT RUN: Playwright e2e (apps/web/e2e), the full web unit suite outside the folders above, cargo, mobile, the cross-platform full CI.
