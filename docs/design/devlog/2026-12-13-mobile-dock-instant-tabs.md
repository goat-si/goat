# Mobile bottom dock: instant tab feedback on the UI thread (NAV-01)

## Goal
Owner report (2026-12-13, iPhone screen recording next to Muse): tapping a bottom tab in GOAT Mobile
feels locked for about half a second before anything moves, while Muse answers each tap at once with
an animation and never queues rapid taps. Make the dock answer on the press, natively animated, and
let rapid taps interrupt each other, on iPhone and Android (both draw `WorkspaceMuseDock`).

## Baseline & Audit Evidence
Base `origin/goat2` `fea601f50c86`.

- Observed: the dock highlight was plain React state from the workspace provider. It repainted only
  in the same commit that rendered the newly selected tab, and the press handler itself runs on the
  JS thread, so any JS work in flight (live updates, streaming, a first tab mount) delayed both the
  handler and the highlight.
- Observed: on iPhone, `WorkspaceNativeTabs.ios.tsx` keeps one retained `WorkspaceRootScreen` per
  native tab slot, so a revisited tab is not remounted; the dock lives inside each slot. Android keeps
  visited panes in `WorkspaceTabPanes` (`<Activity>`). P12-1 already skips the equal root-stack reset.
- Observed: NAV-01 (tab switch tap-to-paint) had no call site.
- Measured (Release Hermes, `GOAT Dev iPhone` simulator, 60 Hz, paired scratch GOAT Dev host with the
  seeded data, base `fea601f50c86` plus only the NAV-01 marks): first visits 32-82 ms (4 samples),
  warm switches about 32 ms (12 samples; the two-frame end point's floor at 60 Hz). With this light data
  set the commit takes about one frame, so the owner's half second is inferred to come from a busy JS
  thread on a phone with live data, which a JS-only fix cannot cover.

## Decisions
- `workspace-dock-indicator.ts`: the selection pill's state (position, target, the slot a touch went
  down in, a tap count) lives in Reanimated values created on first use and shared by every dock
  instance. iOS keeps one dock per retained native slot, so the pill keeps moving across the native
  slot switch. Every decision runs on the UI thread: a running spring is retargeted with its velocity,
  the first placement and Reduce Motion jump.
- UI-thread tap path: `Gesture.Manual()` around the tab row records the slot under touch-down and, on
  a touch-up inside the row on that same slot, moves the pill and counts the tap; then it fails, so it
  never activates and cancels no Pressable touch. The pill moves on touch-up even while JS is blocked.
- JS press path: every Pressable press is numbered on the same count and sent to the UI thread
  (`scheduleOnUI`), where it moves the pill only if the UI thread did not already handle that tap
  (screen reader activation, a finger that slid off its tab). A JS thread replaying queued taps never
  pulls the pill backwards.
- Only the dock in the visible native slot drives the pill (`NativeWorkspaceTabActivityContext`;
  Android has one dock and no context). Hidden slots keep rendering their own older tab and would
  otherwise pull the pill back (A-Gate P1).
- JS path: the Pressable still selects the tab and carries accessibility. The selection runs in
  `startTransition` with `useOptimistic`: the dock paints the tapped tab in an urgent render before
  the tab content, and a later tap interrupts a switch that is still rendering. The re-tap guard
  compares with the shown tab, so going back to the committed tab during a pending switch counts.
- A layout effect moves the pill for tab changes that do not come from the dock (deep link, Android
  Back), only while no press is pending.
- Leaving Settings selects the tab without a transition: React Navigation keeps its state in
  `useSyncExternalStore`, which React renders at once even inside a transition, so a transition there
  would split Settings closing and the tab opening into two commits.
- iPhone compact prewarm stays out of scope: prewarmed iOS slots run their effects (for example the
  1-hop connection tab), so prewarming them needs effect gating first.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `perf/mobile-dock-instant-tabs` | this lane | `apps/mobile/src/features/workspace` dock, indicator, NAV-01 marks | see PR (2026-12-13) |

## Verification Proofs
- A-Gate round 1 (Opus 5.5, two reviewers, source-only): FAIL with P1 "hidden iOS slot docks pull
  the shared pill back" (both) and P1 "UI-thread and JS targets drift" (slide-off touch-up, zigzag
  under a busy JS thread), P2 Settings exit split, P3 gesture rebuilt every render. All fixed as above;
  the hidden-slot and Settings regression tests fail with their fix removed and pass with it.
- RED on the base dock: the three new `WorkspaceMuseDock.test.tsx` cases (tapped tab selected and pill
  moving while the tab render is still pending; Inbox -> Library -> Bots during a pending switch
  reaches each tab; Reduce Motion jumps) failed 3/5; GREEN 5/5 after the change.
- `vp test run src/features/workspace src/features/layout` plus `reactCompilerCoverage`,
  `startupModuleGraph` and `colorClassCoverage`: 41 files, 2241 tests passed.
- `pnpm --filter @goat/mobile typecheck` exit 0; `pnpm lint:oxlint` exit 0.
- After the change (same simulator, build and data): first visits 31-165 ms, warm switches about
  31 ms. The content commit is unchanged by design; the dock answers before it.
- JS-thread stall (Release Hermes, `GOAT Dev iPhone`, a measurement-only build that blocks the JS thread
  for 20 s on a trigger; the hook is not in the branch): on Library, block JS, tap Bots. Screenshot during
  the block: the content and the tab labels still show Library, and the pill already sits under Bots.
  After the block the content catches up to Bots and the pill stays there (the Library -> Bots order that
  the A-Gate P1 broke). The base build's highlight cannot move before JS renders.
- A-Gate round 2 (same two reviewers): PASS-WITH-FIXES, no P0/P1. Fixed forward: a commit-time sync no
  longer pulls the pill back while the UI thread is ahead of JS (bounded to 1 s, then it realigns the tap
  count), a second finger cannot end a tap, a cancelled touch clears the tap, the row size update skips
  equal sizes.
- NOT RUN: physical iPhone and Android device or emulator runs (Android builds only on lidge); VoiceOver and
  TalkBack activation on a device; 120 Hz timing (the simulator ran at 60 Hz).

## Open Gaps
- P3 (A-Gate R2): a sync skipped while the UI thread was ahead is not replayed. A re-tap of the shown tab
  followed within the JS lag by a Back or deep link to another tab leaves the pill on the old tab until the
  next commit. Replaying it naively brings back the backward pull, so it stays open.
- iPhone compact native tabs still mount a tab on its first visit (P12-1 gap). Prewarming them needs the
  slot effects (1-hop connection tab, header options) gated first.
- The owner's half second was not reproduced on the simulator; a Hermes profile on a phone with live data
  would show how much of it is the first mount against queued JS work.
