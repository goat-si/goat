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


## Pass-4 follow-up (branch `goat2_nt_android_a10_pass4_fixes`)

Coordinator request 2026-12-19 after #6565 landed (trunk `24a069cba7`): rows N5-106, N5-108, N5-109, N5-110, N5-111
of Android parity pass 4 and the P2 left open by round-1 review, one commit per row with red-first tests.

| Row | Commit | Red (observed before the fix) | Fix |
|---|---|---|---|
| N5-106 P1 | `7e6ab15ec5` | `AdaptiveAddConnectionRobolectricTest`: no Scan QR code button | Gate on `SettingsEnvironmentNew` and open it with `openAddEnvironment()`; extended FABs use the content slot so TalkBack reads their labels (the text/icon form did not merge its label) |
| N5-108 P1 | `32f6d18bf7` | `AdaptiveFoldBandRobolectricTest`: compact content past the crease; 244dp instead of 220dp with a 24dp status bar (control without a fold moved by 24dp, so insets reach Compose); composer editing true for the "Custom answer" field | `Modifier.foldBand` (padding plus `consumeWindowInsets`) on compact and split windows over the painted background; composer editing only from `Modifier.adaptiveComposerInput()` |
| N5-111 P2 | `dd541e728f` | `SplitBackRouterTest`: progress 0.0 for a ConnectionsNew sheet | The router tracks progress for any top entry; the overlay layer passes it to the top sheet or modal |
| N5-110 P1 | `492782a711` | `CommandPaletteModelTest` did not compile (no memory or copy rows) | "Open memory" after the Settings pages when the host serves memory (new `GoatCoreClient.hostMemoryAvailable`, not attached by default, Preview answers), "Copy PR link or thread" last among thread actions |
| N5-109 P1 | `dd2e93a4d8` | `AdaptiveBackChordRobolectricTest`: Ctrl+[ left the rail menu open; `ThreadReferenceCopyTest` did not compile | Ctrl+[ through the activity `OnBackPressedDispatcher`; Ctrl+Shift+C copies RN's composer-context chip and shows RN's 3-second toast |
| review P2 | `7e8870d36e` | `WindowKeyInterceptorsTest` did not compile | One interceptor per window, hosts in installation order, the window's own callback restored when the last host leaves |

Decisions:

- Hidden GOAT Bot threads stay in the palette. The audit asked to exclude them, but RN's `paletteListedThreads`
  (`packages/client-runtime/src/state/launchFold.ts:434-456`) uses the hidden keys only to keep those threads out of
  launch grouping, and the RN setting says "Search finds them either way".
- Live projects and message search on `UnboundGoatCoreClient` are not added: that client has no host transport and
  returns Unavailable for every call by design; the live client (M3-INT) implements the three palette calls.
- "Thread copied", "Failed to copy thread", "PR link copied", "Failed to copy PR link" and "Try again." are English
  in every locale, as RN shows them.
- Commits that share files (`AdaptiveSplitHost.kt`, `HardwareKeyboardCommandHost.kt`, `AdaptiveWorkspaceRoot.kt`) were
  staged by hunk; for N5-110 and N5-109 the shared file was committed in an intermediate form so each commit compiles
  (the N5-109 state was compiled and its tests run before committing).

Proof (observed, all fixes in the tree, `:app:testDebugUnitTest :app:assemblePreviewDebug --rerun-tasks`, exit 0):
preview 664, dev 664, production 664 (1 skipped each: the trunk's `Wave12GHeadlessRenderTest`), `contactSheetPreviewDebug`
7, 0 failures; `assemblePreviewDebug` passed. NOT RUN: emulator (off on this host until #6553), a real fold.

### Review round 1 of the follow-up (Codex `gpt-6.1-terra` xhigh, static)

Four P1 findings. Outcome per finding:

| Finding | Outcome | Commit | Red (observed before the fix) |
|---|---|---|---|
| `adaptiveComposerInput()` defined but no composer applied it | Fixed: `ThreadComposerBar`'s text field carries it; the test focuses the real composer in an open thread instead of a stand-in field | `3eac1d9eea` | `AdaptiveFoldBandRobolectricTest:74`: `composerEditing` false after focusing the composer |
| Ctrl+Shift+C wrote plain text without RN's context fragment | Fixed: `ClipData.newHtmlText` with the chip as text and `<pre data-goat-context-fragment="...">` as HTML, in the format `GoatComposerClipboard.write` produces (same encoder and escaping); the test decodes it the way RN's `decodeComposerContextClipboardHtml` does | `ecebd898ea` | `AdaptiveBackChordRobolectricTest:70`: the chip clip had no HTML |
| A thread with a pull request copied the chip | Fixed: `resolveThreadCopyTarget` takes the thread's current PR link first (new optional `ThreadSummary.pullRequestUrl`), copied as plain text with "PR link copied"; the palette row runs the same callback | `ecebd898ea` | `AdaptiveBackChordRobolectricTest:90`: copied the chip, expected the PR URL |
| "Open memory" unreachable in a live build | Kept as is, with reasons below | none | n/a |

"Open memory" stays gated. On this trunk nothing registers `Settings` or `SettingsMemory` (only the pairing and
workspace destinations are registered), and the only `GoatCoreClient` implementations are Preview and
`UnboundGoatCoreClient`, which has no host transport and never invents host answers. The coordinator's rule for
N5-110 is that commands whose route is unregistered stay hidden. The row appears as soon as the Settings lane
registers both routes and the live client answers `hostMemoryAvailable`; `CommandPaletteModelTest` already covers
the row, its order and its `environmentId`/`threadId` route parameters with both conditions met.

Toast titles follow the copied target: "Thread copied" for the chip (RN `threadChipCopyTarget.successTitle`) and
"PR link copied" for a link. RN's provider shows "Thread ID copied" with the thread id when it copies a chip, because
it takes the title from the unconverted target; the native app names what was actually copied.

Hooks outside lane A10's files that this round touches or needs:

- `core/GoatModels.kt`: optional `ThreadSummary.pullRequestUrl` (default null). The live client (M3-INT) fills it with
  RN `resolveThreadCurrentPullRequestLink` or the linked or branch pull request URL.
- `ui/features/thread/ThreadComposerComponents.kt`: `.adaptiveComposerInput()` on the composer field (one line).
- Settings lane: register `Settings` and `SettingsMemory`; live client: `hostMemoryAvailable`.

The two new toast keys are also in the shared iOS catalog (`apps/mobile-ios/Resources/Localizable.xcstrings`), as
`Wave8FLocalizationCompletenessTest` requires one key set on both platforms (the first gate run failed on that).

Review round 2 (Codex `gpt-6.1-terra` xhigh, static, final round): no P0 or P1. Its P3, that RN plays a light haptic
after a successful thread or PR copy (`apps/mobile/src/lib/copyThreadReference.ts:19-24`), is fixed in this branch:
the root plays `GoatHapticCue.LIGHT_TAP` through `LocalGoatHaptics` when one is provided, else the system-backed
`rememberGoatHaptics()` (no screen provides `LocalGoatHaptics` yet), and `AdaptiveBackChordRobolectricTest` checks the
cue for both copies. It also notes the native side consumes one pre-resolved PR URL where RN picks among the current,
linked and branch pull requests; that choice belongs to the live client that fills `pullRequestUrl`.

Rebased on trunk `c711dea5a4` before the PR (the branch was not pushed yet; one conflict in `core/GoatCoreClient.kt`,
where lane A13's usage calls and `hostMemoryAvailable` were both added). The SHAs above are the rebased ones; the
haptic fix is `7999d8b403`.

Proof on the rebased head `6715b57d38` (observed, `:app:testDebugUnitTest :app:contactSheetPreviewDebug
:app:assemblePreviewDebug --rerun-tasks`, exit 0): preview, dev and production 715 tests each, 0 failures, 1 skipped
each (the trunk's `Wave12GHeadlessRenderTest`); `contactSheetPreviewDebug` 13 classes, 0 failures;
`assemblePreviewDebug` built. Discipline check: 0 findings. NOT RUN: emulator (off on this host until #6553), a real
fold, a paste into the RN composer on a device.
