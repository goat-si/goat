# P12-1 bottom-tab fast path (NAV-01)

## Goal
Switching between the Bots, Threads, Inbox and Library bottom tabs should not rebuild the root
navigation stack when the tab shows the routes already on screen. Threads and Bots should open
ready on their first Android visit.

## Baseline & Audit Evidence
Baseline `origin/goat2` `fb8783cac077` (2026-12-12).

- Observed: every tab selection ran `useSelectWorkspaceTab` -> `openWorkspaceTab`
  (`apps/mobile/src/features/layout/AdaptiveWorkspaceLayout.tsx:468-490` at the baseline) ->
  `workspaceTabNavigationState` -> `dispatchRootStackReset`, even when the next routes were the
  same objects. On phones and Android every tab is a pane of `Home`, so the stack is
  `[Home, ...sheets]` before and after.
- Inferred from React Navigation 7.6.5 (`BaseRouter` RESET with `stale: false`, `useOnAction`):
  an equal RESET still makes a new state object, so the container re-renders and emits `state`.
  Every `onStateChange` consumer in `apps/mobile/src/App.tsx` derives its output from the state
  alone, so skipping an equal reset changes no result.
- Observed: RN 0.88 `Keyboard.dismiss()` is `blurTextInput(currentlyFocusedInput())`, already a
  no-op with nothing focused. A `Keyboard.isVisible()` guard would skip the blur that iPad
  hardware keyboards need, so `useSelectWorkspaceTab` keeps its dismiss.

## Decisions
- `openWorkspaceTabOnRootStack` (`apps/mobile/src/features/workspace/workspace-tab-switch.ts`)
  carries the old flow and skips the reset when `sameRootStackRoutes` holds: the same index and
  routes equal by identity, or by key, name and own fields with params one level deep and nested
  `state` by identity. Anything else still resets: a detail page that opens or closes, a split
  view change, a sheet change, routes past the focused one, Settings.
- A monotonic tab-selection generation (`beginWorkspaceTabSelection` in `useSelectWorkspaceTab`).
  `handleSelectDetail` wraps its held action in `unlessTabSelectedSince`. A chat held while a
  new task's branch checkout runs is dropped if the person picks a tab first, so the later choice
  wins. Deep links and the iOS split expand do not bump the generation.
- Android `WorkspaceTabPanes` takes `prewarm`. One tab per idle period (`requestIdleCallback`,
  2 s timeout) mounts hidden in `<Activity>`, so it runs no effects and is not a visit. A theme
  reset evicts it and it prewarms again. iOS keeps its native tab slots and split view prewarm.
  There is no global `freezeOnBlur`.
- Reviews: Grok 4.7 A-Gate PASS (no P0/P1) on `291c16b78339`. An Opus 5.5 advisor suggested
  one pane per idle commit, applied in `12c988dc44ab`. Grok 4.7 C-Gate PASS (no P0/P1) on
  `12c988dc44ab`: the extraction in `175110040ec` preserves behavior, and the one-per-idle logic
  has no loop or missed tab. The C-Gate advisor found no false "equal" result.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `perf/p12-1-bottom-tab-fast-path` | P12-1 lane | `apps/mobile/src/features/workspace`, `AdaptiveWorkspaceLayout.tsx` | see PR (2026-12-12) |

## Verification Proofs
- RED on `175110040ec` (origin flow extracted unchanged): `workspace-tab-switch.test.ts`
  "doesn't reset the root stack..." failed with `reset: true` against `false`; 3 other tests passed.
- GREEN on `291c16b78339`: `vp test run src/features/workspace src/features/layout` plus
  `reactCompilerCoverage`, `colorClassCoverage` and `startupModuleGraph` -> 39 files, 2128 tests passed.
- On `12c988dc44ab`: the two changed test files plus the three coverage tests -> 5 files, 1921
  passed. `pnpm --filter @goat/mobile typecheck` exit 0, `pnpm check:ratchets` exit 0,
  `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- NOT RUN: Hermes simulator boot and screenshot (the shared `GOAT Dev iPhone` was booted by
  another lane); on-device tab-switch timing; Android emulator run.

## Open Gaps
- P3: a hidden Bots pane still renders its minute tick (`useNowMinuteMs(useIsFocused())`), as
  visited hidden panes already did. Next step: pass pane visibility into that hook.
- iOS compact (phone) native tabs prewarm nothing; only split view prewarms. Needs a simulator
  measurement before widening.
- A prewarmed pane runs no effects and its list measures nothing while hidden, so how many rows
  are ready on the first visit depends on what the list renders without layout. Not measured on
  a device.
- No timing capture of the saved re-render yet; a Hermes profile of a warm tab switch would
  confirm the gain.
