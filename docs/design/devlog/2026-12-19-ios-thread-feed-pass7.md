# iOS thread feed, parity pass 7 follow-up

Lane S7, branch `goat2_nt_ios_s7_feed_pass7` against `goat2_native_ios_trunk` (`362978e101`, which holds #6604). RN reference:
`origin/goat2` `apps/mobile/src/**`.

## The intermittent "Index out of range"

- Found by running the full `swift test` in a loop on a snapshot of `e086bd00361` with every run's log kept: run 2 crashed in
  `HostMemoryBrowserModelTests.testADisconnectDuringAReconnectKeepsTheReaderPlace` (`Swift/ContiguousArrayBuffer.swift:695`).
- Cause: the test client `ScriptedMemoryClient` (`Tests/GoatMobileiOSTests/HostMemoryTests.swift`) records a listing request in an
  unstructured task, and `waitForListings` gave up after 2,000 `Task.yield()` turns. On a loaded machine the request arrived
  later, so `answerListing(1, …)` indexed an array of one. Test-only: the model under test is not involved.
- Fix: `waitForListings` waits on wall time (up to 10 s, polling every 5 ms); answering or failing a request that never arrived is
  an `XCTFail`, not a crash. Red first: `testWaitingForAListingOutlastsASlowRequest` (a request that arrives 300 ms late) failed
  with the old wait and passes with the new one.
- The same bounded spin was in this lane's own `ThreadMediaViewerTests.testOverlappingLoadsShareOneRequest`; it now waits on wall
  time too. Other suites still spin a fixed number of turns before reading state (`S13aLiveSurfaceSnapshotTests.swift:18`,
  `S13aLiveSurfaceWiringTests.swift:176`, `Wave11BDevicePreviewSnapshotTests.swift:29`, `S13aRemoteBrowserSessionTests.swift:20,51,56`);
  they belong to other lanes and are listed for them.

## Rows

| Row | RN | Native |
|---|---|---|
| P7C-01 / P7T1b-02 (P0) direct web media | A direct image or video URL opens the in-app preview (`lib/markdownMedia.ts:58-120,158-185`, `useThreadFeedMarkdown.tsx:196-239`) | `ThreadMediaItem.webPreview(for:)`; the prose link opens `ThreadMediaViewer`. PDF, audio, SVG and pages stay web links (no native viewer for those kinds). |
| P7T1b-01 (P0) artifact chip without an environment | RN always has the environment (`TurnArtifactChip.tsx:20-23`) | The feed uses the screen's machine, else the loaded thread's; `ThreadFeedNavigation.openArtifact` returns nil without one, so no chip shows. |
| P7T1b-07 (P2) machine label | `machineLabel` is the environment label, "Machine" when unknown | The thread summary's machine name, "Machine" when empty. |
| P7C-04 (P1) prose media loader | One preview state per link press | The prose viewer's loader is a `@StateObject` in `ThreadProseMediaPreview`, so a row re-render keeps it. |
| P7C-05 (P2) actions before load, `.webm-audio` | Actions stay listed, disabled while media cannot be read (`mediaActions.ts:217-232`); `.webm-audio` is audio (`mediaPreview.ts:68`) | Copy image and Save or share are listed disabled until the media loads; `.webm-audio` is audio. |
| P5B1-07 (P1) Tap to retry | "Image unavailable · Tap to retry", "Retrying image…"; a retry re-signs or adds `retry=<time>-<n>` to an http(s) URL (`MarkdownImage.tsx:152-238`) | `ThreadMediaLoader.retry`: a workspace image is fetched again, a web image gets the cache-busting URL; the failed thumbnail taps to retry. |
| P5B1-08 (P1) link menus | Thread link: Open thread, Copy link; file link: Copy full path, Copy relative path, Open in file viewer, Save or share (`useThreadFeedMarkdown.tsx:298-380`, `fileChipMenu.ts:28-87`) | `ThreadFeedLinkMenu`. Standalone thread chips get their own menu. A prose paragraph gets one menu with a section per link, because SwiftUI text has no per-link menu. |
| P2 from #6604 review | | A failed share copy or Mermaid write removes its folder; a share with nothing to present on discards its copy. |
| P5A1-02 | | Closed end to end on the trunk: `ThreadReviewViewModel` reads `ThreadReviewSelection` (`Features/Review/ThreadReviewViewModel.swift:50`); test `testTheDiffStatOpensTheReviewAtItsTurn`. |

## Not in RN parity yet

- RN's file "Save or share" in the link menu needs a workspace file download the native client does not have; RN skill links
  (View instructions, Copy skill) have no native counterpart.
- In a prose paragraph with a file or thread link, a long-press opens the link menu, so the paragraph's text selection is not
  reachable by long-press there; the message's Copy button still copies the text.

## Verification

Code checks on the head before this devlog-only commit (`145cc3b894e`):

- `swift build --build-tests -Xswiftc -warnings-as-errors` exit 0.
- `swift test` exit 0: XCTest 1345 tests, 31 skipped, 0 failures; Swift Testing 182 passed.
- `xcodebuild -scheme GoatMobileiOS -destination 'generic/platform=iOS Simulator' SWIFT_TREAT_WARNINGS_AS_ERRORS=YES build`: BUILD
  SUCCEEDED.
- `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD`: 0 findings.
- Red first: the memory-script test failed with the old wait; the pass-7 tests did not compile against the trunk.
- NOT RUN: the 50-run load proof for the changed wait (AGENTS.md forbids load proofs on this machine, and no other Mac had both
  room and idle cores); simulator or device runs (link menus, retry, viewer from a web link); live client bindings.
