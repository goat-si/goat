# iOS P0 UX audit: media zoom, browser float, dictation, chart and terminal gestures, artifact machine name

## Goal

Fix six verified iOS P0 findings from the UX audit on `origin/goat2`:

- P0-07: every sent photo and generated image opened a viewer that could not zoom.
- P0-2 / P0-4: the browser float's close mark closed the tab on the computer, the float listed the person's own tabs, stacked
  several cards and showed an empty white card before the first frame.
- P0-03: dictation Cancel and Confirm touched (0 pt apart), so a small slip discarded a recording.
- P0-16: inline charts took every touch, so a vertical swipe that landed on a chart froze the transcript scroll.
- P0-17: the terminal's scroll pan took the left-edge swipe, so iOS swipe back did not work from a terminal.
- P0-12: the artifact viewer showed the raw machine id as its subtitle and in its version line.

## Baseline

Branch `fix/ios-media-zoom-pip-and-gestures` from `origin/goat2` 9ec4b97e2f. Findings were reported by the
coordinator's audit and re-read in code (inferred from reading code at 9ec4b97e2f):

- `ThreadMessageAttachmentsView.swift` and `ThreadMediaGenCardView.swift` opened `SentMediaGallery`, a
  paged `TabView` of `SentAttachmentContent` whose image was `resizable().scaledToFit()` only, with no share in the
  gallery. `SentAttachmentDestination.swift` drew the pushed attachment screen the same way.
- `RemoteBrowserThreadFloat.swift` showed one card per shown tab (person tabs included) and its close mark called
  `LiveBrowserFloatFeeder.close`, which called `service.closeTab`. `RemoteBrowserScreenView.swift` closed the active tab from the
  tabs menu with no confirmation and for any owner.
- `ComposerDictationControl.swift` laid Cancel and Confirm in `HStack(spacing: 0)` with the same icon tint.
- `NativeChartCardView.swift`, `+Plots.swift` and `+Scatter.swift` used `.gesture(DragGesture(minimumDistance: 0))`.
- `GoatTerminalCoreView.swift`'s `scrollPanGesture` had no delegate.
- `GoatBotRouteScreen.swift` passed `artifact.machineLabel`, which `GoatBotPageProjection+Helpers.swift` filled with
  the machine id when the payload had no label.

## Decisions

- P0-07 reuses `ThreadMediaViewer` (pinch, double tap, pan while zoomed, swipe down to close, paging, Copy image and Save
  or share). Sent images become `.deferred` items read through the same byte cache as the thumbnail
  (`ThreadToolImageMedia.attachmentSource`, shared with tool screenshots). The zoom gestures moved out of the private
  `ThreadZoomableImage` into `ThreadZoomableContent`, which the pushed attachment screen now uses too; at 1x its drag is
  masked off so swipe back still works. `SentMediaGallery` stays for documents.
- P0-2 / P0-4: the float's mark hides the preview on this phone. Hidden tabs are kept per thread for the app session in
  `RemoteBrowserFloatDismissals`, so reopening the thread does not bring them back. The float lists agent tabs only,
  shows one card with a "+N" badge, and streams frames only for that card. Before the first frame the card shows a recessed
  fill with a globe (lock when curtained). Close tab in the live view is offered only for agent tabs, asks in a
  confirmation dialog, and `closeTab` refuses a non-agent tab.
- P0-03: 12 pt between the two 44 pt touch areas; Cancel is a muted mark and Confirm a filled ink disc.
- P0-16: charts select on tap and on a drag that starts sideways. On iOS the drag is a UIKit pan whose
  `gestureRecognizerShouldBegin` refuses vertical movement (the same approach as `MediaDismissPanGesture`); the donut
  selects on tap only.
- P0-17: `scrollPanGesture` refuses to begin when the touch started within 24 pt of the leading window edge (trailing
  edge in right-to-left layouts).
- P0-12: the route screen passes the resolved machine's name; the payload decoder no longer uses the machine id as a label,
  and the version line drops the machine part when the label is empty.

## Verification

Observed on the branch (macOS `swift test`, iOS Simulator `xcodebuild`), 2026-12-26:

- Fail first: with the new and updated tests on baseline sources (9ec4b97e2f), `swift build --build-tests` fails to
  compile `IOSP0AuditFixTests.swift` (no `viewerItems`, `viewerIndex`, `visibleCard`, `overflowCount`,
  `hidden`, `RemoteBrowserFloatDismissals`, `isAgentTab`, `ComposerDictationLayout`, `NativeChartScrub`,
  `GoatTerminalEdgeSwipe`, `artifactMachineLabel`) and `S13aRemoteBrowserFloatTests.swift` (`onHide`).
- Focused suites on the final head (IOSP0AuditFixTests, S13a float and feeder, Build27UseControlsTests,
  Build21WorktreesQueueGitBrowserTests, ParityPassSevenTests, ThreadMediaViewerTests, I08SentMediaTests,
  Build19DevicePreviewTests, LiveWave2DBotAndMediaPerfTests, Build20ComposerQueueOutboxTests,
  Build26McpAppFullscreenTests): 120 tests, 0 failures, 1 skipped (the float snapshot test without `GOAT_SNAPSHOT_DIR`).
  With `GOAT_SNAPSHOT_DIR` set, the float renders its placeholder card in Light and Dark.
- Whole macOS suite: run in pieces because window-hosted tests stall in this session. Classes up to
  `Build26McpAppFullscreenTests` passed in a sequential run at 0d7d5323d3 except the known failures below (later commits change tests and the hide button style only); the remaining 899 classes ran at d039a90a95
  in 40-class chunks (5,653 passing cases). Failures seen, all reproduced on baseline 9ec4b97e2f or reported there by the
  coordinator: `Build19HapticsOverridesDriversTests`, `Wave12DCoordinatorTests`, `Build29KoreanTextTests` (the
  `LiveQrApprovalClient` string only), and `QuotedReply*` plus `SavedThreadsTests` (46 tests, 20 failures on both
  baseline and head). `Build20ComposerQueueOutboxTests` failed once in a full run and passes alone on head and baseline.
- iOS Simulator: `xcodebuild -scheme GoatMobileiOS -destination 'generic/platform=iOS Simulator'` BUILD SUCCEEDED with
  0 warnings; the log shows the UIKit-only files (terminal edge gate, chart pan) compiled.
- `node scripts/check-native-mobile-ratchets.ts --ios`: PASS, 0 / 0 files over 800 lines.
- Review: Codex gpt-6.1-terra (high). Round 1 FAIL with one P1 (the feeder tests still expected two frame subscriptions),
  fixed in 1a6fc80201. Round 2 PASS; its P2 (assert a fresh frame after foregrounding) fixed in d039a90a95.

NOT RUN: `Build26NewTaskListInboxTests` (its link tests stall in a window here; one of them also stalls on baseline).
NOT RUN: live UI on the GOAT Dev iPhone simulator through Phone Use (pinch, swipe back, chart scroll, dictation).
NOT RUN: `ci:mobile` CI and the native screenshot upload; no pull request was opened (push only, by request).

## Open

- Live device pass for the gesture changes (P0-07, P0-16, P0-17) on the shared simulator.
- A hidden float preview comes back only when the app restarts; there is no in-app "show again" control.
