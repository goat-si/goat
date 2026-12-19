# iOS thread feed, parity pass 5 follow-up

Lane S7, branch `goat2_nt_ios_s7_feed_pass5` from #6555's head `b7ccba87c0`, against `goat2_native_ios_trunk`. One commit per
row, except the three media rows, which share one viewer file and land in one commit.

| Row | RN | Native |
|---|---|---|
| P5A1-01 empty placeholder | Tests the presented feed (`ThreadFeed.tsx:965-969`) | Based on the resolved feed source, not `messages` |
| P5A1-02 diff stat checkpoint | `setReviewSelectedSectionId(turn:<checkpointTurnCount>)` then `ThreadReview` with the thread only (`ThreadFeed.tsx:159-170`, `reviewModel.ts:506-510`) | `ThreadFeedCheckpoint.turnCount`; `ThreadReviewSelection` per thread; route unchanged, as in RN |
| Biometric gate (in-thread) | None: `onRespondToApproval` sends the decision (`use-selected-thread-requests.ts:335-362`); biometrics only in `features/qr-approval` | Gate removed from `resolveInlineApproval`; `requiresBiometricApproval` kept on the model |
| P5B1-04 workspace media | Images and video open the media viewer; only other files the file screen (`useThreadFeedMarkdown.tsx:196-206`) | `loadWorkspaceMedia(threadID:path:)` + `canLoadWorkspaceMedia` (throwing default; preview draws a PNG); alt text without a tap when no loader; prose media links open the viewer; the inline parser keeps schemeless and file: workspace links |
| P5B1-05 gallery | Viewer pages every image of the message, images only, each source once, the tapped one kept (`MessageImageGalleryScope.tsx:17-40` mounted per row at `renderThreadFeedRow.tsx:93`, `lib/messageImageGallery.ts`, `lib/filePreviewGallery.ts:38-51`); "n / total" (`MediaImagePreview.tsx:25-83`) | `ThreadMarkdownImage.all(in:)` collects the message's images outside fenced code; `ThreadMediaItem.viewerGallery` builds the pages; the loader caches by source so a page and its thumbnail load once; a video opens alone |
| P5B1-06 media actions, swipe | Actions in viewer and thumbnail; swipe to close (`state/mediaActions.ts:168-236`) | Copy URL or Copy relative path, Copy image, Save or share; thumbnail long-press; downward swipe closes |
| P5B1-01 Mermaid tap | Exports a PNG, opens the media viewer (`MermaidCodeBlock.tsx:153-198`) | Renders the drawn diagram to a PNG and opens `ThreadMediaViewer` |
| P5B1-02 kept-output chips | Fetches the kept item (`TurnArtifactChip.tsx:14-24`) | `loadKeptItemOutput(threadID:itemID:)` (throwing default; preview resolves the demo chip) wired to the chip's `resolveOutput` |
| P5B1-03 artifact template | `::artifact-template{…}` card with Use template (`codexArtifactTemplates.ts:60-139`, `AssistantMarkdownBlocks.tsx:57-113`) | `ThreadArtifactTemplate` + card; Use template appends RN's prompt to the draft |
| Files lane: soft breaks | FileMarkdownPreview omits `preserveSoftBreaks` | `parseCached(_:preserveSoftBreaks:)`, `ThreadMarkdownRendererView(markdown:preserveSoftBreaks:)`; feed default unchanged |

## Hooks and limits

- Composer focus after Use template needs a composer-lane hook; the draft is set.
- `loadKeptItemOutput` omits RN's `revision` argument; `loadWorkspaceMedia` and `loadKeptItemOutput` need FFI bindings.
- The file route line: GoatRoute.threadFile gains a line in #6561; this branch passes it once #6561 is on the trunk.
- `ThreadReviewSelection` is read by the review screen when it registers.
- The gallery holds the message text's images. RN also adds the message's image attachments; native message items carry
  no attachments yet. Reference-style images (`![a][ref]`) are not drawn by the native feed, so they are not collected.
- The paged viewer cannot be drawn headless (`ImageRenderer` cannot host its `TabView`); the evidence render composes its
  header over a page loaded through the preview client.

## Verification

Independent review (codex gpt-6.1-terra xhigh, macbookpro2) on `e573f8c508de`: PASS, no P0/P1. P2 dispositions:

- A labelled template directive (`::artifact-template[label]{…}`) was rejected before parsing: fixed, with a test.
- A checkpoint without a turn count kept the previous review section: now cleared, with a test (RN always has the count,
  `reviewModel.ts:506-510`).
- Overlapping media loads for one source each made a request: the loader now shares the in-flight request, with a test.
- A pre-rendered Mermaid SVG is not tappable (`MermaidDiagramView.swift`, the `preRenderedSVG` branch): no feed caller passes
  one (`ThreadRichFenceRoute.swift:72` passes the source only), so the feed's diagrams take the tappable branch. Left as is.
- `ThreadReviewSelection` has no reader until the review screen registers; listed under hooks.

- `swift build --build-tests -Xswiftc -warnings-as-errors` exit 0; `swift test -j 4` exit 0: XCTest 713 tests, 13 skipped, 0 failures;
  Swift Testing 125 passed; `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD` 0 findings.
- `xcodebuild -scheme GoatMobileiOS -destination 'generic/platform=iOS Simulator'`: BUILD SUCCEEDED; with
  `-warnings-as-errors` it fails only in `SettingsSuite/About/SettingsLegalPage.swift` (4) and
  `SettingsSuite/Pages/SettingsMicrophoneAudio.swift` (1), trunk files from #6542; no file in this branch has an iOS SDK warning.
- NOT RUN: simulator or device runs, VoiceOver, live client bindings.

