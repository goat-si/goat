# Mobile hidden workspace tabs: frozen store reads and paused clocks

## Goal

On a phone paired with many computers, switching between the bottom tabs (Bots, Threads, Inbox,
Library) should respond at once, and a tab nobody can see should do no React work while threads
stream and clocks tick. A hidden tab keeps its state and shows the latest data, rendered once, when
it is selected again.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` at `63f13bd116` (18 December 2026).
- Reported by the owner (18 December 2026), measured on an iPhone 15 Pro Max paired with 20
  computers. A tap on a bottom tab took 6.6 to 13.3 s to respond and 9.5 to 17.8 s to settle, and
  Library froze for more than 30 s. Relative times kept changing in visible and offscreen thread
  rows while idle. Offscreen tabs kept reconciling live store updates.
- Inferred from code at `63f13bd116`:
  - iPhone uses compact native tabs (`apps/mobile/src/features/workspace/workspace-tabs-state.ts:301`).
    Every tab slot is mounted on its first visit or one idle period later
    (`apps/mobile/src/features/workspace/WorkspaceNativeTabs.ios.tsx:283`, `:356`) and retained
    while hidden (`RetainedWorkspaceTab`, `:76`). There is no `<Activity>` around a hidden slot, so
    each hidden tab keeps every store subscription, clock and animation it had.
  - The retained slot already freezes the workspace context and its render function, so a hidden
    tab does not re-render from navigation or context changes above it. No tab body remounts on a
    switch. What still reaches a hidden tab is its own store subscriptions and clocks.
  - Each slot renders the same routes (`apps/mobile/src/features/layout/createWorkspaceStackNavigator.ios.tsx:597`),
    so `useIsFocused` reads true in a hidden tab. Every gate built on focus stays open there:
    `useScreenActive` (`apps/mobile/src/lib/screenActivity.ts:52`), `useVisibleSecondClock`, and
    bot face motion (`apps/mobile/src/features/goat-bot/useMobileGoatBotFace.ts:133`).
  - `RelativeTime` (`apps/mobile/src/components/RelativeTime.tsx:9`) and `useNowMinuteMs`
    (`apps/mobile/src/lib/clock.ts:43`) stop only in the background, not in a hidden tab.
  - Inbox rows read thread shells with the default `visible = true`
    (`apps/mobile/src/features/workspace/InboxTabScreen.tsx:114`), and the decision inbox, its feed
    and the environment catalog are read with plain `useAtomValue`.

## Decisions

- One visibility signal per retained pane. `PaneVisibilityProvider` (`apps/mobile/src/lib/paneVisibility.tsx`)
  wraps each iOS tab slot (shown while selected or still presented) and each Android tab pane
  (outside its `<Activity>`, whose hidden mode runs no effects). It hides a pane in the commit that
  hides it and shows it in the passive effects of the returning commit.
- Store reads follow the pane through their subscription, so hiding or showing a pane re-renders
  nothing by itself. A "drop" gate unsubscribes while hidden and checks the store once on show. A
  "hold" gate stays subscribed and reports once on show if anything changed. Only components whose
  value changed render on return.
- Drop is used for clocks, module stores, and `useAtomValueWhileVisible`, whose callers already
  accept `visible = false`. Hold is used for `useFrameAtomValue` and the new
  `useAtomValueHeldWhileHidden` (decision inbox session, its feed, the inbox summary, the
  environment catalog), where dropping the last subscriber could dispose an atom and restart its
  work on every return. The app registry has no idle TTL, so an unsubscribed atom is removed at once.
- A pane-scoped wrapper of the atom registry was built and rejected before commit. Many modules key
  state on the registry object (for example `apps/mobile/src/features/goat-bot/poolHomeSummary.ts:45`
  and `packages/client-runtime/src/state/runtime.ts:210`), and a second registry object would have
  split that state.
- `<Activity>` around iOS slots was not used. A hidden Activity hides its host views, and the iOS slots
  hold native stack controllers that must stay attached. This is inferred from code, not measured.

## Changes

- New `apps/mobile/src/lib/paneVisibility.tsx` (`PaneVisibilityProvider`, `usePaneVisible`,
  `usePaneGate`) and `apps/mobile/src/lib/useSyncExternalStoreWhileVisible.ts`.
- Wired into `WorkspaceNativeTabs.ios.tsx` and `WorkspaceTabPanes.tsx`.
- Clocks that stop in a hidden pane: `useNowMinuteMs`, `RelativeTime`, `useLiveClock` (which now
  also stops when the app is not active), `useScreenActive`, `useVisibleSecondClock`,
  `useMobileRowTime`, `useVisibleNowMinuteMs`, and bot face motion.
- Store reads that freeze in a hidden pane: `useAtomValueWhileVisible` (and through it
  `useThreadShell`, `useProjects`, `useWorkspaceState`, `useBotRowShell`, the fleet hooks),
  `useFrameAtomValue`, `useDecisionInbox`, the Inbox summary and pending-feed reads,
  `useEnvironments`, `useSavedRemoteConnections`, `useFleetUiState`, `useMobileBotPinnedIds`, and the
  bot roster preview.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/bcf50d15` | mobile hidden-tab lane | `apps/mobile` TypeScript only | see the pull request head |

## Verification Proofs

All on the branch tip, run in `apps/mobile` unless noted.

- Fail-first. With the two new library modules kept and every other production change reverted to
  `63f13bd116`, the new tests fail on their assertions (8 failed, 1 passed). Examples are
  "hidden Bots during 40 updates: expected 44 to be 4", "no relative-time timer in a hidden pane:
  expected 1 to be +0" and "no interval in the background: expected 1 to be +0".
- `pnpm exec vp test run --maxWorkers 4` over the 136 test files that import a changed module or are
  new -> 136 files, 1642 tests passed.
- `pnpm exec vp test run src/hermesRuntimeSafety.test.ts src/navigation/nativeHeaderTopInset.test.ts`
  -> 2 files, 9 tests passed. The Hermes test timed out once when run beside 132 other files on the
  same laptop and passed alone.
- `pnpm typecheck` -> exit 0.
- Repository root: `pnpm lint:oxlint` -> exit 0, `pnpm check:ratchets` -> exit 0,
  `node scripts/check-discipline.ts` -> 0 findings, `git diff --check` -> clean.

NOT RUN: iOS Simulator or device run of this branch (the coordinator runs the Release Hermes
simulator check and screenshot), on-device timing of tab switches against the reported numbers,
Android emulator run, the full `apps/mobile` test suite.

Independent review (Codex `gpt-6.3-astra`, high effort, default tier) of `63f13bd116..7a5c15714d`
-> 0 P0, 0 P1. Fixed before the pull request: a blank line at the end of this file, a removed
subscription that a pane could revive while showing (regression test in
`apps/mobile/src/lib/paneVisibility.test.tsx`), hidden bot faces still following the shared motion
owner, and comments that promised the catch-up runs after paint (it runs in passive effects, which
React does not guarantee run after paint). Left as follow-ups (P2/P3): hidden
`useAtomValueWhileVisible` readers still react to the background and resume coordinator, and the
atom tests cover neither scheduled node disposal nor frame batching.

## Open Gaps

1. No device timing yet. The reported 6.6 to 13.3 s needs a before and after measurement on the
   same phone and fleet. Next step is a tab-switch trace on the paired device.
2. Plain `useAtomValue` reads deeper in the tab trees (for example some goat-bot and Settings
   memory screens) still update while hidden. Next step is to move the hot ones to
   `useAtomValueWhileVisible` or `useAtomValueHeldWhileHidden` after a device trace names them.
3. The list under a pushed thread inside the selected tab is not a hidden pane. Home already stops
   its own work there with `useHomeRouteVisibility`, but the other tabs do not.
