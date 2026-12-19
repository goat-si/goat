# 2026-12-19 · goat2_nt_android_a12_renderers_artifacts

Lane A12 of the GOAT 2 native Android port: rich rendering and artifacts. Base `origin/goat2_native_android_trunk`
(67b5a7b11) with lane A1's navigator (`origin/goat2_nt_android_a1_shell_nav`, 98ae355bd) merged in.

## Scope

Pass-2 rows U2-30, U3-24, U3-25, U3-26, U3-27, U3-41 (pass-1 TICKET-47, TICKET-48, the artifacts half of
TICKET-11 and the attachment/lightbox half of TICKET-46).

## Plan

| Step | Owner | Files | RN truth |
|---|---|---|---|
| Host calls + preview data | coordinator | core/GoatRichContentHost.kt, RichContentModels.kt, PreviewRichContentHost.kt, PreviewArtifactFixtures.kt | artifactsClient.ts, turnArtifactCards.logic.ts, MessageAttachments.tsx, McpAppWebView.tsx |
| Markdown document, fence dispatch, artifact chips, routes, sharing | coordinator | features/richcontent/{markdown/*, TurnArtifactChips.kt, RichContentDestinations.kt, RichContentSharing.kt, RichContentScope.kt} | AssistantMarkdownBlocks.tsx, EnrichedMarkdownText.tsx, TurnArtifactChip.tsx, Stack.tsx:667, 963, 972 |
| Artifacts browser + viewer | worker W1 | features/artifacts/* | ArtifactsBrowser.tsx, ArtifactViewerScreen.tsx, artifactsModel.ts, artifactsCache.ts |
| live-html visual + expand sheet + error banner | worker W2 | features/richcontent/livehtml/* | liveVisualBlocks.ts, LiveVisualWebView.tsx |
| chart-json card | worker W3 | features/richcontent/chart/* | NativeChartCard.tsx, @goat2/shared chartJson |
| code fence colour + mermaid | worker W4 | features/richcontent/code/*, mermaid/* | codeBlockMarkdown.ts, CodeBlockFrame.tsx, HighlightedCodeBlock.tsx, MermaidCodeBlock.tsx |
| markdown images, attachments, gallery, PDF, attachment screen | worker W5 | features/richcontent/media/* | useThreadFeedMarkdown.tsx:396-470, MessageAttachments.tsx, MessageAttachmentImage.tsx, AttachmentFileScreen.tsx |
| MCP app full screen | worker W6 | features/mcpapp/* | McpAppFullscreenScreen.tsx, McpAppWebView.tsx |
| Evidence, review, PR | coordinator | testPreviewDebug/.../contactsheet/RichContentEvidenceTest.kt | |

## Results

Code head `fcfb3403ac`: the work below with `origin/goat2_native_android_trunk` (`866c382c38`) merged in.

- Built as planned: the coordinator's base layer and six worker slices (Antigravity `gemini-4-neon`), then fix
  slices from review and from the Android parity audits (pass 5 and pass 6), and coordinator fixes.
- Parity rows closed: N6-202 (`790054d3d8`, `eb4c3a2d0d`, `8ac34b3bc5`), N6-203, N6-205 and N6-208 (`bde4436e42`),
  N6-204 (`32edcfb405`), N6-206 on the A12 side (`5d6545d4c4`, ZIP and media fixes after review), N6-207
  (`78099ed570`, `569e09eda0`), N6-210 (`fb1495bc94`, `32edcfb405`), N7-401 (`f45e47bbc4`). N6-201 is the mounting
  by lanes A2, A3 and A9, with the hooks in the PR body. N6-209 is ruled by the owner.
- Reviews: Codex `gpt-6.1-terra` (high) reviewers, one per area, none of which wrote code. Final PASS for
  artifacts, markdown and host at `c551491353`, live-html and MCP app at `8ac34b3bc5`, chart, code, mermaid and
  media with the ZIP overflow fix at `7a152856ed`.
- Review fixes, each with a regression test that failed first where the bug was in logic:
  - mermaid: nodes and edges capped at mermaid's defaults (500 edges) before the grouped product is built,
    parse and layout on `Dispatchers.Default` with a 64-entry cache like RN.
  - PDF: page bitmaps capped per side and in total, one structured owner for renderer, descriptor and temp
    file, close serialized with page rendering, zoom, links (platform API on 35+, a bounded reader below 35, a
    notice when that reader could not read the whole file), links as TalkBack buttons.
  - artifacts: a late answer for an artifact that is no longer open changes only data, never the open one's
    action state or text read (RN has the same races, ArtifactsBrowser.tsx:457-527, fixed here on purpose).
  - sharing: each shared file stays readable for an hour (at most eight kept).
  - ZIP: central directory and EOCD checked before reading, directory entries read through the same bounded
    loop, per-entry UTF-8 or CP437 names, CRC checked against both headers, ZIP64 offsets checked without
    overflow.
  - audio and video: temp files owned until handed over, released once, partial files deleted.
  - MCP app: CSP `frameDomains` allowed the way RN does on Android, inline apps in the shared WebView pool
    with RN's restore placeholder, a renderer-gone WebView destroyed once.
  - markdown: display math found in one pass, `goat2://` links tappable only when their route has a screen.
- Test isolation: the A12 Robolectric classes run the main looper after each test. A message Compose posts
  for its main dispatcher could otherwise be dropped by Robolectric's reset, and later Compose classes in the
  same SDK sandbox (the trunk's `Wave11FParity4N5203Test` and `N5205Test`) got no frames.
- Decisions:
  - `ArtifactNoticeOverlay` is drawn once over the stack in `WorkspaceShell`, as RN mounts `ArtifactNotice`
    in `AdaptiveWorkspaceLayout` (Stack.tsx:587), 96dp above the bottom.
  - Host calls default to "not attached": the trunk has no bound core client (`UnboundGoatCoreClient` for every
    surface); `PreviewRichContentHost` answers them on demo data.
  - The delete prompt keeps RN's copy "Delete {title} and its {count} versions?" also for one version.
- Proof (observed at `fcfb3403ac`): the hosted job's command `:app:assemblePreviewDebug
  :app:testPreviewDebugUnitTest :app:testDevDebugUnitTest :app:testProductionDebugUnitTest` passed, 1,338
  tests per variant, 0 failed, 6 skipped (the trunk's headless render tests).
  `:app:contactSheetPreviewDebug --tests '*RichContentEvidenceTest'` passed (32 PNGs and two contact sheets,
  Light and Dark, build/outputs/a12-evidence). `node scripts/check-discipline.ts` 0 findings.
- Emulator (goat-dev, Android 15): an earlier preview debug APK installed and the demo launch ran. No A12
  screen has an in-app entry yet (Library body is A2, the feed is A3, and `MainActivity` does not open launch
  links), so the A12 screens are headless only. Phone Use could not drive the emulator: ref taps on the Library tab
  returned `unknown_outcome` (`unknown_action_effect`) with the screen unchanged, and a coordinate tap was refused
  unsent (`phone_refused`, `unimplemented`); no adb input was used instead.
  WebViews do not draw under Robolectric, so live-html, sandboxed HTML/SVG artifacts and the MCP app are
  covered by unit tests only, and the live-html shot shows only the card chrome.
- Open:
  - Hooks for lanes A1, A2, A3 and A9, listed in the PR body.
  - Below API 35, files the built-in PDF link reader cannot read whole show the "some links can't be opened
    here" notice. Full parity needs a PDF engine dependency, which is with the owner.
  - Workspace file links in artifact markdown render as plain text (the artifact viewer has no thread).
