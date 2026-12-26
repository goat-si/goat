# Android composer photo preview and one status pill above the composer

## Goal

Owner request 2026-12-26, from two iPhone screenshots: on Android, (1) tapping a staged photo in any composer opens it full
screen with the draft kept, and only the corner x removes it; (2) the thread's browser tabs, devices, computer use (with a
one-tap Emergency stop at the end), background work and the status line become one compact pill above the composer that
opens one sheet to inspect and control each part.

## Baseline & Audit Evidence

Baseline `origin/goat2` at `eaf226a1ed`. Branch `fix/android-composer-photo-and-pill`.

Observed (code read at baseline):
- `ComposerAttachmentStrip.kt` `AttachmentRemoveBadge`: a 36 dp clickable box in the 72 dp tile's top end corner. Compose
  widens a target under 48 dp to 48 dp, so its touch bounds were x 30..78, y -6..42 of the tile and covered the middle.
  Fail-first: `ComposerAttachmentTapTargetsTest` on the baseline strip removed the photo on a tap 8 dp up and right of the
  middle, and reported remove touch bounds `Rect(32, -6, 80, 42)` over the middle.
- Callers without `onOpen`: `GoatBotComposerBar.kt`, `QuestionAttachments.kt`, the fallback in
  `ThreadComposerComponents.kt`. `ThreadDraftAttachmentStrip.kt` wrapped each tile in its own clickable and opened
  `DraftAttachmentPreviewDialog`, a bottom sheet without zoom. New task already opened its attachment route.
- Thread detail drew up to five controls for what runs: `Wave11FAutomationStripSlot` (one-tap stop strip under the header),
  `ThreadComputerUseGrantSlot` (confirm-first card above the composer), `ThreadStatusLineSlot`, the preview chips bar, and
  the browser picture card. Force stop was only in the status sheet behind `/status`.
- Bot Chat has no browser, computer use or background bars above its composer, so only its photo preview changed.

## Decisions

- Photos open in `ImageLightboxView` (pinch zoom, the draft's other photos beside it) through
  `rememberComposerAttachmentViewer`; videos in `InlineVideoFullscreenDialog`; other files in the preview sheet.
- The remove target is 28 dp in the corner (the 22 dp x and its 4 dp inset), and it no longer grows to 48 dp. This is under
  the 48 dp guideline on purpose: a larger corner target reaches the middle of a 72 dp tile.
- The status line became the pill (`ThreadStatusLine`, `ThreadActivityPill.kt`). Trailing actions: Force stop while a run
  ignores Stop, the one-tap Emergency stop while the agent uses the computer, otherwise the line's own Stop. The removed
  card asked for confirmation first; the owner asked for one tap, as on iOS `ThreadComputerUseStopStrip.swift`.
- A stop holds until the run ends or another starts, a later computer use call runs, or the computer says it resumed
  (`ComputerUseStopMark`, after the review P1 below).
- The browser picture card below the feed stays. Its close still closes the remote tab. Owner coordinator: picture-in-picture
  hide and collapse get their own iOS and Android lane.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/android-composer-photo-and-pill` | Android composer and pill lane | apps/mobile-android | see the final report (2026-12-26) |

## Verification Proofs

- Targeted Robolectric classes on `07b264aa1e`: 185 tests, 0 failures (one existing `assumeTrue` skip in
  `Beta32GoalControlsTest`).
- `node scripts/check-native-mobile-ratchets.ts --android`: 3 of 3 PASS.
- Review (gpt-6.1-terra, high): one P1, the stop notice never cleared for a computer reached through a hub. Fixed with
  `ComputerUseStopMark` and a regression test.
- NOT RUN: `:app:assemblePreviewDebug` (needs Android NDK 27.1, not installed on the lane machine; toolchains are
  owner-only).
- NOT RUN: a live emulator pass through Phone Use (no emulator on the lane machine). Headless Light and Dark renders come from
  `B40ActivityPillRenderTest`.

## Open Gaps

- Browser picture card hide and collapse: the coordinator's own lane.
- iOS keeps three separate bars (the owner's screenshot); this entry covers Android only.
