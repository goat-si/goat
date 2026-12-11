# Mobile Opt 5: close six Frame-0 static import leaks

## Goal

Keep modules that only a later route, sheet or timer needs off the static import graph that runs when the mobile App
root loads (`apps/mobile/index.ts` loads `src/App.tsx` after the first frame; both count as app start). Six small named
imports in `App.tsx` and `Stack.tsx` each pulled a large module and everything behind it onto that path.

## Baseline & Audit Evidence

Baseline `05487db1df` (goat2, 2026-12-11). TypeScript-only machine; no cargo, Xcode or simulator.

Observed with the extended `src/startupModuleGraph.test.ts` (failure messages print the first import chain found):

| Leak | Chain on `05487db1df` |
|---|---|
| `NewTaskDraftRouteScreen.tsx` | `App.tsx -> NewTaskDraftRouteScreen.tsx` (for `pruneNewTaskBranchCheckouts`) |
| `SettingsLegalDocumentRouteScreen.tsx` | `App.tsx -> Stack.tsx -> SettingsLegalDocumentRouteScreen.tsx` (two header buttons) |
| `ThreadSettingsSheet.tsx` | `... NewTaskDraftRouteScreen -> ThreadScreenHost -> ThreadDetailScreen -> ThreadComposer -> ThreadSettingsSheet`; also `Stack.tsx` imported `ExistingThreadSettingsRouteProvider` through its re-export |
| `ThreadSettingsCatalog.tsx` | same chain, one step further |
| `SubscriptionUsageCoordinator.tsx` | `App.tsx -> widgets/SubscriptionUsageCoordinator.tsx` (mounted 150 ms later, imported statically) |
| `ThreadArrangementSheet.tsx` | `App.tsx -> ThreadArrangementSheet.tsx` (for `ThreadArrangementHost`) |
| `react-native-webview` | `... NewTaskDraftRouteScreen -> NewTaskDraftScreen -> ComposerEditor -> ComposerContextSheet -> SourceFileSurface -> react-native-webview` |

- Inferred from code: the prune helper's registry needs only `Dialog`, `rootNavigation`, `deferred-navigation`,
  `state/vcs`, `new-task-branch-checkout` and `checkout-new-task-branch`; the first four already start with the app
  through `Stack.tsx` and `new-task-flow-provider.tsx`.
- Inferred from code: `nativeShowcaseScene.ts` also starts through `VoiceInputProvider.tsx` and
  `ShowcaseCaptureCoordinator.tsx`, so gating the `App.tsx` import removes one edge, not the module. It is small
  and has no guard assertion.

## Decisions

- `features/threads/new-task-branch-checkout-store.ts` owns the registry (`newTaskBranchCheckouts`) and
  `pruneNewTaskBranchCheckouts`; the route screen and `App.tsx` share that one instance. The block moved verbatim.
- `features/settings/components/SettingsLegalDocumentHeaderButtons.tsx` holds the close and external-browser header
  buttons (no WebView); `Stack.tsx` and the route screen import them there.
- `Stack.tsx` imports `ExistingThreadSettingsRouteProvider` from `features/threads/existing-thread-settings-route`;
  `ThreadSettingsSheet.tsx` keeps its re-export for its other users.
- `App.tsx` requires `nativeShowcaseScene` inside `if (process.env.EXPO_PUBLIC_SHOWCASE === "1")`.
- `DeferredSubscriptionUsageCoordinator` requires the coordinator on mount, caches the module in a module variable
  (stable component identity) and renders it with `createElement`, the shape `deferredScreen` already uses under the
  React Compiler.
- `features/threads/ThreadArrangementHost.tsx` reads `threadArrangementOpenAtom` and requires the sheet the first
  time it opens. `ThreadArrangementSheet.tsx` no longer exports a host.
- Every `require` path is a string literal (Metro resolution, `hermesRuntimeSafety.test.ts`).
- The guard walker now records the npm packages workspace files import while they initialize, so it can assert
  `react-native-webview` stays off app start, and its failure messages print the import chain.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `mobile-opt-5-frame0-startup-leaks` | Mobile-Opt-5 lead (Opus 5.5) | all of the above | see the PR head (2026-12-11) |
| review (shared worktree) | Codex `gpt-6.1-terra` high | read-only review | READY, no P0/P1 (2026-12-11) |

## Verification Proofs

RED before GREEN (observed): the guard commit `139bed1cb1` on `05487db1df` failed 7 of 10 tests in
`src/startupModuleGraph.test.ts` (the six files and `react-native-webview`, chains above); after `3581e1cd51` all 10
pass.

`expo export --platform ios --no-bytecode --no-minify --source-maps`, then
`node scripts/measure-startup-modules.mts <export> --root apps/mobile/src/App.tsx` (observed, static count):

| Metric | `05487db1df` (+ guard) | after `3581e1cd51` | Change |
|---|---|---|---|
| Modules run when the App root loads | 5,034 | 4,580 | -454 (-9.0%) |
| Their code (unminified bytes) | 36,411,193 | 33,034,251 | -3,376,942 (-9.3%) |
| `apps/mobile` modules among them | 1,178 | 845 | -333 (-2,902,797 bytes) |
| Modules in the bundle | 6,283 | 6,286 | +3 (the new leaf modules) |
| JS bundle bytes | 50,640,292 | 50,643,042 | +2,750 |

Largest packages that left app start: `packages/v1` (-36 modules, -158,774 bytes), `diff` (-19, -85,224),
`@pierre/diffs` (-8, -52,685), `micromark-extension-directive` (-9, -36,630), `react-native-webview` (-6, -26,133),
`packages/goat2-client` (-14, -45,249). Off app start now, among others: `ThreadDetailScreen`, `ThreadFeed`,
`ThreadComposer`, `ComposerEditor`, the review diff surface and `SourceFileSurface`.

Gates on `3581e1cd51` (observed; `268276820f` adds a test comment only):

- `pnpm --filter @goat/mobile test`: 926 files, 8,626 passed, 5 failed, 1 skipped. The 5 failures
  (`SecretTextInput.android.test.tsx` 3, `SecretRequestCard.test.tsx` 2: `No "Platform" export is defined on the
  "react-native" mock` from `src/components/ui/useSecretReveal.ts:225`) fail identically on `05487db1df` (same two
  files re-run there). `startupModuleGraph`, `hermesRuntimeSafety`, `reactCompilerCoverage`, `freezeGuard`,
  `splash-screen-coordinator`, `SettingsLegalDocumentRouteScreen.android` and `new-task-branch-checkout` pass.
- `pnpm -r --workspace-concurrency=1 typecheck`, `pnpm check:ratchets`, `pnpm check:parity` (0 findings),
  `pnpm check:i18n` (0 problems), `python3 scripts/v1-lift.py --check` (0 problems),
  `node scripts/check-discipline.ts 05487db1df HEAD` (0 findings): all exit 0.

Review: one Codex `gpt-6.1-terra` (high) round on `3581e1cd51`: READY, no P0/P1. P2 (showcase module still starts
through two other consumers) is Open Gap 2. P2 (the package check sees direct workspace imports with iOS resolution and
does not walk node_modules) is accepted: the export above is the third-party proof for iOS, and `268276820f` states
the scope next to the assertion. The reviewer did not prove Fast Refresh behaviour of the two cached `require`s; React
Refresh swaps implementations per component family, and `deferredScreen` already caches the same way.

NOT RUN: Hermes bytecode export (`.hbc` size), simulator boot and screenshot on `GOAT Dev iPhone` (no Xcode on this
machine; the PR Evidence check needs it from a lane Mac), Android emulator, on-device timing or heap measurement (module
counts are static), Fast Refresh in a dev session, cargo (no Rust changed).

## Open Gaps

1. Simulator evidence for the PR head (`scripts/pr-evidence-upload.sh`) from a Mac with Xcode.
2. `nativeShowcaseScene.ts` still starts through `VoiceInputProvider.tsx` and `ShowcaseCaptureCoordinator.tsx`.
3. The first open of a new-task draft, the arrangement sheet and the legal page now pays its module initialization at
   that moment instead of at launch; not timed on a device.
