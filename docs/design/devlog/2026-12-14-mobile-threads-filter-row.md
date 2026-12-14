# One phone filter row for Threads and Terminals

## Why the row moved

At `73988aaa0fa5aec8e44a96d788028e9c58908979`, the phone header drew three view chips. Machine and project filters lived inside the thread list. Both phone roots unmounted that list in Terminals, so moving the toggle into the list would have removed the way back. GOAT 1 used a horizontal environment, project and reset row in `apps/mobile/src/features/home/ThreadListFilters.tsx:27-101` at `916b5ccc1b2`.

## Implementation

On `goat/35063ea6` at `22906da2534d7503500068f09ea98018dab3f687`, the phone roots pass their terminal launcher through HomeRouteScreen. `apps/mobile/src/features/home/HomeScreen.tsx:238-260` keeps one scroller above the content switch, including during loading. Native iPad, Duo and Android split layouts keep their list filters. Priority stays in the normal paged list.

The Terminals button follows Machine so its position stays fixed when the thread-only project picker disappears. The project selection survives a round trip. Search opens thread results. `apps/mobile/src/features/workspace/ThreadsTerminalsView.tsx:21-46` shares one terminal subscription between the count and list. The plan audit identified that fleet peers can share a transport, so tests distinguish peers by node as well as environment. The running count includes starting sessions and excludes exited sessions, which can still be opened.

## Local verification

- Observed eight red assertions across six files before implementation. After the change, 134 focused tests passed across ten files, including the two dock modes, native and split routes, empty lists, retained row, search, live count and light/dark Chip styles.
- `pnpm --filter @goat/mobile test reactCompilerCoverage.test.ts` passed all 2,021 Metro checks. `node scripts/react-compiler-bailouts.ts --app mobile` reported zero on all eight changed production files when scoped to them. Across 3,108 files the standalone audit flagged only `apps/mobile/src/features/media-gen/MobileMediaViewer.tsx:99`, unchanged from the base (blob `5a3d0cf32537b0f360c85e6d47a01a27346e4d58`).
- Mobile typecheck, `pnpm lint:oxlint`, `pnpm check:i18n`, `python3 scripts/check-frontend-layers.py --changed origin/goat2` and `node scripts/check-discipline.ts origin/goat2 HEAD` passed. Removed stale import allowances and lowered the frontend ceiling to 1,926.
- `pnpm --filter @goat/mobile test` passed 10,403 tests across 1,106 files, with one opt-in measurement skipped. `GOAT2_FLEET_PERF=1 pnpm --filter @goat/mobile test fleet-perf.test.tsx` then passed all four tests including that measurement. `pnpm check:ratchets` passed with the lowered ceiling.

NOT RUN: Release Hermes simulator and visual captures. The coordinator owns light and dark evidence of both views before merge. This lane does not label or merge the PR.

## Integration with instant tab transitions

PR #6030 at `61c4a2e3ffdf3b00456f33ba317b9a138cae8e94` conflicted with #6029 at `4f72a825137c6f2f491436d0aaccce5eb2dcf8bd`. Both phone roots keep the cold `WorkspaceTabBody` boundary. Changing its key on a toggle would tear down the shared scroller, so the boundary now stays mounted. `apps/mobile/src/features/home/HomeScreen.tsx` defers the view switch below the controls and renders noninteractive transition rows while the selection settles. No outgoing list remains clickable or accessible during that commit. The live count subscription now defers inside `apps/mobile/src/features/workspace/ThreadsTerminalsView.tsx`. The button withholds its count until ready, including in its accessibility label.

The React Profiler probe in `apps/mobile/src/features/home/HomeSyncIndicator.test.tsx` first observed list content in the urgent commit. After the fix, both directions committed the selected control and transition rows first. The iPhone and Android root tests advance the cold frame callbacks explicitly and check that Home survives toggles. Observed 165 focused tests passing in 16 files, plus mobile typecheck, lint, i18n, frontend layers and zero compiler bailouts in the nine changed production files. These tests establish commit ordering. Device timing and visual evidence remain with the coordinator.
