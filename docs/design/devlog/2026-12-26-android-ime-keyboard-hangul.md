# Android keyboard and Hangul IME (P0-20, P0-21, P0-22)

## Goal

On Android, the keyboard never hides the field a person types in or the button that sends it, and touching a
control in a chat feed never ends a Korean syllable that is still being composed. Three P0 findings of the mobile UX
audit, fixed without touching `ComposerAttachmentStrip.kt`, `ThreadDetailScreen.kt` or `ThreadComposerSection.kt`.

## Baseline & Audit Evidence

Baseline `origin/goat2` 9ec4b97e2f (2026-12-26). Material3 1.3.1 (compose BOM 2024.12.01), activity in
`adjustResize` with edge-to-edge.

- P0-20, confirmed (observed). `GoatFloatingDockLayout` (`designsystem/components/GoatDockLayout.kt`) hides the dock for
  the keyboard, passes the keyboard height as content padding and marks it consumed (its own test
  `floatingDockLayoutHidesForTheKeyboardAndPadsForIt` asserts 300dp). `WorkspaceShell` dropped it and provided
  `workspaceDockClearance(..) = 16.dp`, so a nested `imePadding()` in a tab added nothing. Fail-first:
  `WorkspaceDockKeyboardTest` put Submit at 887dp against a keyboard top of 591dp (891dp window, 300dp keyboard).
- P0-21, mostly not reproduced (observed). Material3 1.3.1 `BottomSheetDefaults.windowInsets` is
  `safeDrawing.only(Bottom)` (read from the 1.3.1 classes), which includes the keyboard. Measured with a 300dp keyboard
  (field bottom / keyboard top 591dp): new bot 244, fleet switcher 195, projects picker 230, diff comment 499 (button
  563), bot profile 591 (in its scroll), QR approval 504 (button 584), PR inline comment **611 (button 675)**. Only the
  PR inline comment sheet hid its input: it opened half way (`skipPartiallyExpanded = false`). `GoatBotHomeSheet` has
  no text field. `PullRequestForgeSheet` keeps its inputs in its last child, a `LazyColumn` that shrinks above the
  keyboard (inferred from code, not measured).
- P0-22, confirmed (observed). `dismissKeyboardOnTouch` and `dismissKeyboardOnChatTouch` read
  `PointerEventPass.Initial`. Fail-first in `ChatTouchKeyboardTest` (bot chat modifiers): after a tap in an inline
  answer, the keyboard's next `setComposingText("한")` on the same connection was lost (field stayed "하"); a tap on a
  feed button cleared the composer's focus; a long press and drag in an inline field cleared its focus.

## Decisions

- P0-20: pad the tab panes by the keyboard (`WorkspaceDockedContent`, `workspaceBottomSpace`) and keep 16dp list
  clearance above it. Larger list padding alone would leave fields "visible" inside a full-height scroll container
  while the keyboard covers them.
- P0-21: change only the sheet that measurably hid its input (PR inline comment, now `GoatModalSheet` fully open), and
  rename the QR sheet's private `GoatModalSheet` to `QrApprovalModalSheet` built on the design-system one. The other
  sheets keep their chrome: moving them gains nothing for the keyboard. Visual change: the PR comment sheet radius goes
  28dp -> `GoatRadius.Sheet` (20dp); the QR sheet takes `colors.sheet` and `GoatSheetGrabber`.
- P0-22: one watcher (`watchChatTouches`) on the Final pass. A tap dismisses only when no control consumed it; a drag
  dismisses when it passes touch slop before the long-press timeout.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/android-ime-keyboard-hangul` | IME lane | P0-20, P0-21, P0-22 | 03b8ed0a0c, 252137d990, 23d0efb34a and the test and devlog commit on top (2026-12-26), not merged |

## Verification Proofs

- `./gradlew :app:testPreviewDebugUnitTest --tests 'si.goat.mobile.ime.*' --tests '...WorkspaceShellRulesTest' --tests
  '...Beta33InlineSelectionTest'` -> ChatTouchKeyboardTest 6/6, SheetKeyboardTest 1/1, WorkspaceDockKeyboardTest 1/1,
  WorkspaceShellRulesTest 9/9, Beta33InlineSelectionTest 22/22, 0 failures.
- Targeted shared-JVM batch (tests naming the changed files, `*GoatBot*`, `*GenUi*`; isolated Compose classes run
  separately) -> only `Wave12FGoatBotFullTest.b2_dayLabelUsesLocaleUsAndUtc` fails, and it fails the same way on the
  baseline.
- `./gradlew :app:testPreviewDebugComposeUnitTest` for the isolated classes touched (GenUi cards, LiveTF3 GoatBot parity,
  Wave12G final review and QR launcher UI, bot chat, PR parity, thread detail and bots wiring, threads keyboard
  selection, Wave11F mount) -> 114 tests, 0 failures.
- `node scripts/check-native-mobile-ratchets.ts --android` -> 3 PASS, exit 0.
- Independent review (Codex `gpt-6.1-terra`, high, review thread on 23d0efb34a) -> PASS, 0 P0/P1, four P2. Fixed
  forward: the Hangul test also asserts that the composing range survives the tap. Answered: the projects picker probe
  is the `ThreadsFilterRow.kt` sheet, `GoatBotHomeSheet` has no field, and link versus long press is covered by
  `Beta33InlineSelectionTest.aTapOpensALinkAndALongPressSelectsIt`. Left open: gaps 4 and 5 below.
- NOT RUN: a live device or emulator check (no emulator on the Linux build host); full `testPreviewDebugUnitTest`;
  `ci:mobile`; Light/Dark native screenshots for the PR evidence check (no PR opened).

## Open Gaps

1. Live check on the `goat-dev` emulator with a Korean keyboard (Gboard, Samsung) through Phone Use: inline answer in
   Bot Chat, Inbox answer field, PR inline comment sheet.
2. Other `GoatModalSheet` callers with fields open half way by default (`ThreadBranchEditSheet`, `ReportAiOutput`,
   `ThreadWorktreeSetupCard`, `SecretProvidersScreen`): measure with `SheetKeyboardTest` and open them fully if they
   hide their input.
3. `GoatBotHomeSheet`'s task-peek `BackHandler` sits in the sheet without `GoatSheetBack`, so the sheet's own Back hides
   the sheet instead of closing the peek (inferred from code, not tested).
4. `WorkspaceDockKeyboardTest` composes `WorkspaceDockedContent` directly: a test through `WorkspacePhoneHome` would also
   prove the shell wires it (review P2).
5. No test yet for a pull-to-refresh gesture or a long-press menu with the Final-pass watcher (review P2).
