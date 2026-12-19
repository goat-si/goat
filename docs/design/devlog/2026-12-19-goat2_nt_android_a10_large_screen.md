# 2026-12-19: Android lane A10, large screens and the hardware keyboard

## Goal

Port the React Native app's Android large-screen behaviour to the native Android app (`apps/mobile-android`): the
600-839dp split and the 480dp height rule, the rail and its menu, the detail stack in the split, Back and predictive
Back, folding, rotation, hinge and tabletop posture, the soft keyboard rule, hardware chords, the Ctrl+K command
palette, launcher shortcuts and the reading width. RN truth: `apps/mobile/src` on `origin/goat2`
(`features/layout/AdaptiveWorkspaceLayout.tsx`, `features/layout/createWorkspaceStackNavigator.android.tsx`,
`lib/layout.ts`, `lib/adaptive-viewport.ts`). Rows: pass-2 U6-01..U6-21 except U6-06 (lane 12F); pass-1 TICKET-69..77.

## Baseline

- Base: `origin/goat2_native_android_trunk` `67b5a7b11a`, with lane A1's navigator branch
  `origin/goat2_nt_android_a1_shell_nav` `98ae355bd1` merged first (the trunk did not contain it yet).
- Lane A1 owns `WorkspaceShell.kt` and the phone shell, so the adaptive layout lives in new files under
  `app/src/main/java/si/goat/mobile/ui/adaptive/` with one entry point, `AdaptiveWorkspaceRoot`, for A1 to mount.

## Plan (P) and audit (A)

| Unit | Rows | Owner | Files |
|---|---|---|---|
| Window math: split, rail and list widths, hinge, fold band, keyboard rule | U6-01, U6-02, U6-03, U6-16, U6-17 | lead | `AdaptiveWorkspaceMetrics.kt`, `AdaptiveWorkspacePanes.kt` |
| Split host: rail, list, detail stack, overlays, Back | U6-04, U6-05, U6-07..U6-15 | lead | `AdaptiveSplitHost.kt`, `AdaptiveSplitStack.kt`, `SplitBackRouter.kt`, `WorkspaceNavigationRail.kt`, `WorkspaceEmptyDetail.kt`, `AdaptiveWorkspaceLayout.kt` |
| Fold observer (Jetpack WindowManager) | U6-16 | lead | `WindowFoldObserver.kt` |
| Hardware chords | U6-18 | worker W2 | `keyboard/*` |
| Palette search and ranking | U6-19 | worker W1 | `palette/PaletteSearch*.kt`, `palette/PaletteThreadSearch.kt`, `palette/CommandPaletteItems.kt` |
| Palette screen and host calls | U6-19 | lead | `palette/CommandPalette*.kt`, `core/PaletteHostModels.kt` |
| Launcher shortcuts | U6-20 | worker W3 | `shortcuts/*` |
| Reading width | U6-21 | lead | `ChatColumn.kt` (applied by lane A3) |

Decisions:

- Fold input: RN reads Jetpack WindowManager (`apps/mobile/modules/goat-native-controls/android/build.gradle:46`,
  `androidx.window:window:1.5.1`). The lane rules forbid new dependencies, so the coordinator was asked and ruled
  (2026-12-19): add `androidx.window:window` at RN's 1.5.1 if it builds with AGP 8.7.3 and compileSdk 35. It does
  (compile and `:app:assemblePreviewDebug` with its AAR metadata check pass), so 1.5.1 is declared once in
  `gradle/libs.versions.toml` and `app/build.gradle.kts`, and only `WindowFoldObserver.kt` uses it, behind the
  `WindowFoldSource` interface; tests and renders pass a fixed fold through `LocalWindowFoldSource`.
- In a split, card routes up to the first sheet or modal render in the detail column, and sheets and modals over the
  whole window (RN `WorkspaceStackView`). A1's `GoatNavigationHost` draws every entry over Home, so the split has its
  own host and Back router; both read the same `GoatNavigationState`, so the open route survives fold, unfold and
  rotation.
- Hardware chords: Compose delivers key events only to a focused node, and with nothing focused Ctrl+K never arrived
  (observed in the Robolectric test). RN's root view intercepts in `dispatchKeyEvent` regardless of focus, so the
  host wraps the activity window's key dispatch while composed and restores it on dispose.
- The rail resets the root stack to Home (or the Settings list) on every selection, sheets included
  (`AndroidWorkspaceNavigation.android.tsx:173-186`), unlike the dock's `selectTab`, which keeps overlays.
- Controls whose screen is not registered stay hidden: rail Settings (lane 12F), the empty detail's Scan QR code
  (pairing page), palette rows for Notes, Add project, the Settings pages and project drafts.
- The palette leaves out "Open memory": RN shows it only when a host reports memory, and no native host call says so.
- Ctrl+Shift+C (copy PR link or thread) stays off: RN copies a composer-context thread chip
  (`packages/client-runtime/src/threadReference.ts`), a format the native app does not have yet.
- U6-17: "composer editing" is any focus inside the open thread's detail column; RN sets it from the composer alone.

## Build (B) and check (C)

Results are filled in below as they run.

- Red first: the window-math tests (`AdaptiveWorkspaceMetricsTest`, `AdaptiveWorkspacePanesTest`,
  `AdaptiveSplitStackTest`) were committed before the code and failed to compile against the trunk (observed).
- Workers (antigravity `gemini-4-neon`, thought level high, disjoint files, no Gradle): W1 palette search port,
  W2 hardware chords, W3 launcher shortcuts. Lead fixes after integration: `GoatDeepLink.parse(path)` resolved to the
  one-argument URL overload (shortcuts never opened); the chord host moved from `onPreviewKeyEvent` to the window
  callback (Ctrl+K never arrived with nothing focused).
- Pass-3 N1-02 (coordinator, 2026-12-19): the app-level test opens a thread at 700dp, widens to 1280dp, folds to
  400dp and unfolds, and asserts one thread screen and the same route each time.
- The Android and iOS string catalogs must keep one key set (`Wave8FLocalizationCompletenessTest`), so the 40 new
  keys are also in `apps/mobile-ios/Resources/Localizable.xcstrings` (additions only), with RN's translations from
  `apps/mobile/src/i18n/translations/*.json` in both.
- After the trunk moved to `5454b173fc` (A1 #6547, 12F #6545) the branch merged it without conflicts.

Proof (observed, head `704c6c3203`, `:app:testDebugUnitTest :app:assemblePreviewDebug --rerun-tasks`, exit 0):
preview 421 tests, dev 421, production 421, `contactSheetPreviewDebug` 3 (including
`AdaptiveWorkspaceRobolectricTest`), 0 failures; `:app:assemblePreviewDebug` passed (AAR metadata check included);
`node --experimental-strip-types scripts/check-discipline.ts origin/goat2_native_android_trunk HEAD`: 0 findings.
The Kotlin daemon ran out of heap on the first `--rerun-tasks` run (three flavors at once); the passing run used
`-Pkotlin.daemon.jvmargs=-Xmx4g` on the command line only.

Review: Codex `gpt-6.1-terra` xhigh, round 1 (read-only, no build). Three P1s, rebutted:
1. "Not mounted": by design. Lane A1 owns `WorkspaceShell.kt`; the mount hook is below, and the coordinator told A1
   to wait for it.
2. "Terminal capture unwired": the native terminal is a line-input text field (`features/terminal/TerminalScreen.kt`),
   not a key-capturing emulator, so app chords there behave as in any text field. `Modifier.capturesHardwareKeys`
   is the hook for whoever ships the emulator.
3. "Host calls not live": the lane rules give the live client to M3-INT (PR #6485); the calls are listed for it.
P2 (fix forward): two overlapping chord hosts disposed out of order could restore a stale window callback; only one
host is mounted.

NOT RUN: emulator or device (none on this host; evidence is headless Robolectric); a real foldable hinge (the fold
observer is covered by the fake fold source, the Jetpack path by compile only); IME visibility for U6-17 under
Robolectric (the rule is covered by `AdaptiveWorkspacePanesTest`).

## Hooks for other lanes

- A1 (`ui/workspace/WorkspaceShell.kt`, in `GoatWorkspaceApp`): replace the direct
  `GoatNavigationHost(navigator = navigator, modifier = modifier) { ... }` with
  `AdaptiveWorkspaceRoot(navigator, coreClient, inboxBadgeCount = snapshot.needsYouCount, onStartNewTask = <RN startNewTask, or null>,
  sidebar = { tab -> <Bots or Threads list with its header> }, homeContent = { tab -> <Bots, Inbox or Library page> },
  compactContent = { GoatNavigationHost(navigator) { <phone shell> } }, modifier = modifier)`; then delete the width-based
  rail and split (`AdaptiveRailWorkspace`, `WorkspaceWindowLayout`, `WorkspaceSideRail`, `SplitDetailEmptyPane`) and the
  second `ThreadDetailScreen` it composes (pass-3 N1-02).
- A3 (thread screen): `Modifier.goatChatColumn()` on the feed and composer (U6-21); open Diff, Files, Terminal and
  PRs through the navigator routes (`ThreadFiles`, `ThreadTerminal`, `ThreadReview`, `ThreadPullRequests`) and register
  them, so the split keeps them in the detail stack (U6-12); registering Thread drafts turns on the palette's project rows.
- A2 (lists): `HardwareKeyboardCommandEffect(THREAD_JUMP_COMMANDS)` in the thread list (Ctrl+1..9),
  `HardwareKeyboardCommandEffect(listOf(HardwareKeyboardCommand.FocusSearch))` in list toolbars, `CycleHost` in the
  machine pill.
- Terminal emulator owner: `Modifier.capturesHardwareKeys(registry)` on the emulator view.
- 12F: registering `Settings` and `SettingsEnvironmentNew` shows the rail Settings item and the Scan QR code button.
- A4: a shared plain screen title bar (RN AndroidScreenHeader); the Threads empty detail uses a private one meanwhile.
- M3-INT: implement `GoatCoreClient.loadPaletteProjects` (RN `useProjects`) and `searchThreadMessages` (RN `useThreadSearch`).


