# iOS thread feed, parity pass 6 follow-up

Lane S7, branch `goat2_nt_ios_s7_feed_pass6` from `goat2_native_ios_trunk` at `e535fb231f` (with #6534, #6551, #6555 and #6569
merged). RN reference: `origin/goat2` `apps/mobile/src/**`.

| Row | RN | Native |
|---|---|---|
| P6G2-10 (P0) PDF and audio links | Workspace PDF and audio are preview kinds, never `file` (`lib/markdownMedia.ts:71-86`, extension lists `packages/goat2-client/src/shared/mediaPreview.ts:27-70`, `video.ts:3-11`); only `file` opens `ThreadFile`, and any link with a line is a file link (`markdownMedia.ts:57`, `useThreadFeedMarkdown.tsx:196-260`) | `ThreadMediaKind` gains `.pdf` and `.audio` with RN's extension lists; `ThreadFeedLinkTarget.resolve` sends media to the viewer, plain files and lined links to `ThreadFile`, and keeps a media kind the native viewer cannot show as plain text. Missing viewers: PDF and audio (Files lane PR 2); SVG and ICO images and AVI/MKV/OGV video are RN media kinds the native viewer cannot draw, so they stay text too. An embedded PDF or audio image shows its alt text. |
| P6G2-11 (P1) media actions and caption | Copy full path, Copy relative path, Copy URL, Open in file viewer, Copy image, Save or share (`state/mediaActions.ts:163-236`); paths from `mediaReference.ts:33-58` and `markdownImages.ts:26-31,80-84`; the source caption under the header (`MediaImagePreview.tsx:64`, `MediaSourceCaption.tsx`); share downloads the media and shares the file | `ThreadMediaItem.actions(workspaceRoot:canOpenFile:)` in RN's order; "Open in file viewer" closes the viewer and opens `ThreadFile` at the relative path; the header shows the full path or URL; "Save or share" copies or downloads the media into a file named like it and shares that file; failures show RN's "Could not share file" / "Could not copy image" alerts. |
| P6G2-12 (P1) Mermaid actions | The exported diagram has no reference: Copy image and Save or share only, shared as "Mermaid diagram.png", no caption (`MermaidCodeBlock.tsx:194-205`) | `ThreadMediaItem.Source.localExport`; the export is written as "Mermaid diagram.png" in a fresh temporary folder. |

## The five pass-5 claims the audit marked partial

| Claim | Real gap? | Where it stands on `e535fb231f` |
|---|---|---|
| P5B1-04 workspace media | Yes, two parts | PDF and audio: fixed here (P6G2-10). `loadWorkspaceMedia` has no production binding, so workspace media shows alt text outside the preview client: needs the FFI owner. |
| P5B1-06 media actions, swipe | Yes | Fixed here (P6G2-11, P6G2-12). Swipe to close and the thumbnail long-press were already in place. |
| P5A1-02 diff stat section | Yes, outside the feed | The feed stores `turn:<n>`, but `.threadReview` is still unregistered and no screen reads `ThreadReviewSelection`: review lane. |
| P5B1-02 kept-output chips | Partly | `.artifactViewer` is now registered (`GoatAppDestinations.swift:72`), so that part is closed. `loadKeptItemOutput` has no production binding, and RN's query also passes `revision` (`state/queries.ts:549-565`, from the turn item) and the row's `sourceThreadId`, which the native activity does not carry: core contract owner. |
| P5B1-03 artifact template | Yes, outside the feed | The prompt is appended; RN also focuses the composer (`ThreadDetailScreen.tsx:1372-1381`). No composer focus hook exists: composer lane. |

## Hooks and limits

- `threadWorkspaceRoot` (environment) is nil until the thread screen supplies the thread's workspace root; until then a relative
  workspace path offers Copy relative path and no Copy full path, and its caption is the relative path.
- The caption stops at five lines with the middle elided; RN scrolls a longer caption.
- Windows host paths are not split into full and relative paths.

## Verification

Independent review (codex gpt-6.1-terra xhigh, macbookpro2) on `088fde72a12f`: FAIL with two P1s, both fixed red-first:

- A decoded `?` in a file name (`report%3Ffinal.pdf`) cut the extension, so the PDF went to `ThreadFile`: the kind now reads the
  literal extension of the decoded path, as RN does (`mediaPreview.ts:77-84`).
- A relative path with a leading `..` lost it, so "Open in file viewer" named a file inside the root: the full path is now the
  root joined to the path as written, and the relative path exists only when the normalized full path stays inside the root
  (`markdownImages.ts:26-31`, `mediaReference.ts:33-58`).
- P2, fixed: share copies are removed when the share sheet finishes, and a Mermaid export when its viewer closes.

Round 2 (source only, on `28a634b8bd30`): PASS, both P1s closed. Open P2: a share or export that fails after making its folder,
or a share with no view controller to present on, leaves the temporary folder behind.

Checks on `28a634b8bd30` (the trunk at `8ed13cbd311` merged in):

- Red first: `ThreadMediaPass6Tests` did not compile against the trunk; the two review tests failed before their fix. Two
  existing tests that encoded the old actions ("Copy URL" on a Mermaid export, "Copy relative path" only) now assert RN's list.
- `swift build --build-tests -Xswiftc -warnings-as-errors` exit 0.
- `swift test -j 4`, nothing skipped: seven of eight full runs exit 0 with XCTest 1313 tests, 28 skipped, 0 failures and Swift
  Testing 178 passed. One run crashed the XCTest process with "Index out of range" (`ContiguousArrayBuffer.swift:695`); its log
  did not keep the test name and the next seven runs did not reproduce it.
- The signal 11 in `ThreadsViewModelTests` on the trunk base `e535fb231f` is gone after the trunk's `8ed13cbd311`; the suite
  passes (19 tests).
- `xcodebuild -scheme GoatMobileiOS -destination 'generic/platform=iOS Simulator' SWIFT_TREAT_WARNINGS_AS_ERRORS=YES build`: BUILD
  SUCCEEDED.
- `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD`: 0 findings.
- NOT RUN: simulator or device runs (share sheet, file screen navigation from the viewer), VoiceOver, live client bindings.
