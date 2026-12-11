# Mobile Opt 4B: GPU occlusion, hidden WebViews, unfocused timers and hidden-list re-renders

## Goal

Long phone sessions stop paying for work nobody sees:

1. The iOS terminal's Ghostty Metal surface stops rendering while it is off the window (a covering route, a closed
   tab), hidden, or the app is in the background, and redraws once when it shows again.
2. WebViews under a covering route or in a backgrounded app stop their timers or release their slot without losing
   state.
3. Repeating timers and polls stop while their screen is covered or the app is not active; a hidden Android split
   sidebar and a covered Library tab stop re-rendering on every streaming tick and catch up when shown.
4. Endless shimmer and pulse animations stop off screen, in the background and under reduced motion.

## Baseline & Audit Evidence

Baseline `ab80fa28d5` (goat2, 2026-12-11). Linux lane machine: no Xcode, no swiftc, no simulator.

Inferred from code at the baseline:

- `apps/mobile/modules/goat-terminal/ios/GoatTerminalView.swift` set occlusion only inside `resizeSurface()` from
  `window != nil`, never on `didMoveToWindow` or app background, and `feedData` drew on every output chunk, so a
  terminal streaming in the background kept submitting Metal work.
- `NoteLiveEditor.tsx` ran its 1 s resync retry and its 10 s ready give-up regardless of focus or app state; a note
  opened and then backgrounded could fall back to markdown source because the page could not boot in the background.
- `McpAppWebView.tsx` (inline MCP apps) fed the WebView LRU pool feed visibility and app state, but not route focus,
  so an inline MCP app under a pushed route kept its WebView.
- `HomeScreen.tsx` minute clock used `useFocusEffect` (kept ticking in the background; stopped in an iPad pane that
  is visible without focus). `ThreadNavigationSidebar.tsx` gated its clock on app state only, and read
  `useNavigationThreadShells()` even while hidden. `SettingsScheduledTasksRouteScreen.tsx` kept its 60 s interval in
  the background. `LibraryTabScreen.tsx` subscribed to thread shells, projects and the hot shell snapshot while a
  Thread covered it.
- `WorkspaceRootScreen.tsx` polls the showcase scene file every 300 ms in dev and `EXPO_PUBLIC_SHOWCASE=1` builds
  (`isMobilePreviewDemoAllowed`, `features/showcase/mobilePreviewDemo.ts`); production builds never start it.
  `ShowcaseCaptureCoordinator.tsx` polls at 1 s and 250 ms in showcase builds only.
- `ShimmerSkeleton.tsx`, `MobileBotActiveWorkPill.tsx`, `MobileBotLiveStatusFooter.tsx` and
  `GoatBotConnectionSweep.tsx` already stop on background and reduced motion; the bot ones also take `inView` from
  `GoatBotScreen` (visible, foreground, not covered). The thread list skeleton had no off-screen input.
- `packages/v1/client-runtime/src/goatBot/activity.ts` `observeResidentAtom` keeps a 5 s ownership check while a bot
  screen observes a worker thread another view holds.

## Decisions

- `apps/mobile/src/lib/screenActivity.ts`: `useRouteFocused()` (true outside a navigator) and `useScreenActive()`
  (focused and `AppState` active). It imports `@react-navigation/native`, which does not load in vitest suites that do
  not mock it, so shared leaf components take an `animated`/visible input from their screen instead of calling it.
- Terminal: the pure-Swift `TerminalSurfaceVisibility.swift` tracker (in window, hidden, app background) reports each
  real transition once; the view sends it to `ghostty_surface_set_occlusion` from `didMoveToWindow`, an `isHidden`
  override and block observers for `didEnterBackground`/`willEnterForeground` (removed in `deinit`). Draws while
  occluded only mark a pending draw, which runs when the surface shows; output still feeds the terminal. A new surface
  always gets the current visibility.
- Note editor: the WebView stays mounted (it can hold edits React Native has not received). The resync retry and the
  ready give-up run only while the note screen is active; returning asks for the text once at once and restarts the
  give-up wait. The editor page loader moved to `note-editor-page-uri.ts` with a lazy `require` (the page is generated
  for Metro only), so the editor itself can be tested.
- Inline MCP apps: route focus joins the LRU slot's visibility; the pool's existing release/re-mount path applies.
  Fullscreen keeps its lifecycle.
- Clocks: `apps/mobile/src/lib/useLiveClock.ts` ticks only while live and reads once on return. Home is live while its
  list is on screen (`paneVisible`, which covers the iPad pane) and the app is active; the sidebar while `visible` and
  active; scheduled tasks while focused and active.
- Hidden lists: the sidebar and Library read through the existing `useAtomValueWhileVisible`
  (`features/home/home-route-visibility.ts`), the mechanism Home already uses. Library takes visibility from
  `useHomeRouteVisibility()`, which turns visible at the start of a reveal, so a swipe back shows current data.
- Showcase polls (`WorkspaceRootScreen`, `ShowcaseCaptureCoordinator`) stop while the app is not active. They are not
  focus-gated: the capture runner can request a scene while another route is open. The deep-link listener moved to its
  own effect, and the last applied scene survives a pause so a return does not re-apply it.
- Thread list skeleton: `ThreadListSkeleton animated` passes through to each block; Home passes its clock liveness.
- Not changed: `activity.ts` is a verbatim GOAT 1 lift (`scripts/v1-lift.py --check`); its 5 s check is a cheap
  ownership test, not a render or animation loop. Gating it in `useMobileGoatBotSession.ts` would have pulled
  `react-native` into four suites that do not mock it, for negligible saving. The bot animations already stop when
  covered, backgrounded or reduced.
- Review: one Codex `gpt-6.1-terra` (high) round on `ab80fa28d5..ac263ed26f`. P1: Library in a presented iPad primary column would hold stale data while the detail route had the focus. Fixed by deciding on the column's presentation there, as Home's `paneVisible` does, with a RED-then-GREEN test. No other P0/P1.
- Delegation: two Codex `gpt-6.1-terra` (high) lanes. Lane W changed `NoteLiveEditor.tsx` and `McpAppWebView.tsx` (MCP
  blur test RED then GREEN); the lead narrowed its resync change to ask only on resume and wrote the editor test. Lane L
  reported its audit (poll scope, Library ranking by `updatedAt`) and stopped without changes; the lead did its files.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_mobile-opt-4b` | Mobile-Opt-4B lead (Opus 5.5) | all of the above | see the PR head (2026-12-11) |
| lane W (shared worktree) | Codex `gpt-6.1-terra` high | WebViews | taken into `4086d730c9` |
| lane L (shared worktree) | Codex `gpt-6.1-terra` high | audit only | no commits |

## Verification Proofs

RED before GREEN (observed; RED by restoring the old file or removing the gate, then the same test):

- `LibraryTabScreen.test.tsx` covered-route case: 1 failed on the old component; 16/16 after.
- `ShimmerSkeleton.test.tsx` covered skeleton: `expected "vi.fn()" to not be called at all, but actually been called 8
  times`; 4/4 after.
- `NoteLiveEditor.test.tsx` with the screen gate removed: `timers while covered or backgrounded: expected 1 to be +0`
  and the backgrounded boot gave up; 2/2 after.
- `WorkspaceRootScreen.i18n.test.tsx` scene poll on the old screen: `scene reads in the background: expected 104 to be
  4`; 9/9 workspace root tests after.
- `McpAppWebView.test.tsx` route blur (lane W): `expected <div data-testid="mcp-webview"> to be null`, then green.
- New behaviour tests: `lib/screenActivity.test.tsx` (blur, focus, background, unsubscribe), `lib/useLiveClock.test.tsx`
  (0 timers while not live, one read on return), `home/home-route-visibility.hold.test.tsx` (0 re-renders of a hidden
  list across 5 store ticks, latest value on reveal).

Gates (observed on the branch head):

- `pnpm --filter @goat/mobile test` (`vp test run --project unit --project react`): 930 files; the only failures are 4
  files / 6 tests (`SecretTextInput.android`, `SecretRequestCard`, `threadActivity`, `thread-settings-sheet-state`),
  which fail identically on `ab80fa28d5` (same command, base `apps/mobile`). `startupModuleGraph`,
  `hermesRuntimeSafety`, `freezeGuard` and `reactCompilerCoverage` pass.
- `NODE_OPTIONS=--max-old-space-size=6144 pnpm -r --workspace-concurrency=1 typecheck`, `pnpm check:ratchets`, `pnpm check:parity` (0 findings), `pnpm check:i18n` (0 problems), `python3 scripts/v1-lift.py --check` (0 problems) and `node scripts/check-discipline.ts ab80fa28d5 HEAD` (0 findings): all exit 0.

NOT RUN: `apps/mobile/modules/goat-terminal/scripts/test-ios-input-mirror.sh` and any Swift compile (no swiftc on this
machine; the tracker checks are in `ios-tests/main.swift`), iOS simulator build and the `GOAT Dev iPhone` screenshot
for the PR Evidence check, Android emulator, on-device energy or GPU measurement, oxlint (no oxlint binary or config in
this checkout).

## Open Gaps

1. Swift compile, `test-ios-input-mirror.sh` and a simulator run of the terminal on a Mac with Xcode, plus the PR
   evidence screenshot.
2. Other WebViews outside the LRU pool (lane W audit, unverified impact): `components/PdfPreview.tsx`,
   `features/browser/PreviewStreamWebView.tsx`, `features/devices/DeviceStreamWebView.tsx`,
   `features/files/SourceFileSurface.tsx`, `features/files/WorkspaceFileWebPreview.tsx`,
   `features/settings/components/SettingsLegalDocumentRouteScreen.tsx`.
3. `ShimmerBlock` uses outside Home (`LoadingScreen`, `thread-route-fallback`) still animate under a covering route;
   they are short-lived loading states.
