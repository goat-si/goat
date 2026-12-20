# iOS thread feed: PDF and audio open the Files lane's viewers

Lane S7, branch `goat2_nt_ios_s7_feed_pass9`, stacked on #6650 (`56a06914cce`) with `goat2_native_ios_trunk` merged after #6651
(`dce317f0cf0`, Files viewers PR 2). RN: `lib/markdownMedia.ts:26-36,71-120,187-205`, `thread-feed/useThreadFeedMarkdown.tsx:196-239`.

| Row | Native |
|---|---|
| P8A2-01 (P0) web PDF and audio | `ThreadFeedLinkTarget.web` sends PDF and audio to the media viewer; its page draws the Files lane's `FilePdfPreview(url:)` and `FileAudioPreview(url:onRetry:)`. Office and delimited documents (csv, tsv, doc(x), xls(x), ppt(x)) still have no native viewer in the feed and stay plain text in the app. |
| Workspace PDF and audio links | Open the same viewer through `loadWorkspaceMedia`; with no loader they stay text, never the file screen. A workspace Office document is a plain file in RN and opens the file screen, as before. |
| Embedded PDF, audio and video | A file row (glyph and name, RN `markdownFileEmbedLabel`) that opens the viewer alone; before, PDF and audio showed alt text and video tried to draw as an image. |
| P8A2-02 | Already in #6650: the menu's open action runs the tap routing; a PDF link now offers it. |
| #6650 review P2 (inert PDF had no menu in the selectable text) | Closed: PDF and audio links are live links now. |
| Demo client | Serves the Files lane's demo PDF and a one-second silent WAV for PDF and audio paths. |

Native look deviations: a standalone audio or video embed is a row that opens the player; RN plays it inline. The PDF page does not
swipe to close (it scrolls itself); Close does.

Tests updated: three earlier assertions expected PDF and audio to stay inert or show alt text (`ThreadMediaPass6Tests`,
`ThreadFeedPass7Tests`, `ThreadFeedPass8Tests`); they now expect the viewer.

## Parity pass 9 (appendix O2) and the live client run

Merged `goat2_native_ios_trunk` at `e0c1aa5567a` (with #6650). Red-first tests: `ThreadFeedPass9AuditTests`, `ThreadFeedEndFollowTests`,
`ThreadPendingQuestionsTests.testASubmittedAnswerStaysSelectedUntilTheRequestResolves`.

| Row | RN | Native |
|---|---|---|
| P9O2-04 (P1) direct documents and SVG | `lib/markdownMedia.ts:26-36,71-120,158-185`; iOS opens documents in Quick Look (`components/FilePreview.ios.tsx`) | `ThreadMediaKind.document` for a direct CSV, TSV, doc(x), xls(x), ppt(x); `ThreadMediaItem.page` picks the Files lane's view: `DelimitedTableView` over the first megabyte for CSV and TSV, `FileWebPreview` for Office files and for SVG and ICO images. Embedded ones are file rows. Still without a viewer: AVI, MKV and OGV video (text); a workspace SVG or ICO (`FileWebPreview` loads only http(s) URLs). A workspace document stays a plain file, as in RN. |
| P9O2-05 (P2) | Copy-path menus on every file link (`useThreadFeedMarkdown.tsx:298-380`) | With a loader, workspace PDF and audio links are live. Without one, a link that has a menu keeps it in the selectable text as plain text with no tap action (`ThreadSelectableLinkStyle.menuOnly`). |
| P9O2-06 (P2) | `SelectableMarkdownText` serves headings (`AssistantMarkdownBlocks.tsx:214-247`) | `selectableFontSpec` gives the text view the six heading sizes in bold. |
| P9O2-07 (P2) | `features/files/filePath.ts:37-46,68-117`, `goat2-client mediaPath.ts:30-67` | `ThreadWorkspacePath.resolve` expands `~/` from the home the root lies in (none: no path), treats drive and UNC paths as absolute, joins with backslashes under a Windows root and compares Windows paths without case. |
| Live run: feed opens partway up | `initialScrollAtEnd`, list key thread plus empty/filled, hidden while settling, end followed on data and layout changes (`ThreadFeed.tsx:330-334,381,407,767,808-825,855-856,871-890`) | `ThreadFeedEndFollow`: lands at the newest row when the list opens or fills, follows the end through any growth (the work log arriving after the messages) until the user scrolls away, find reveals a match or a fold opens; hidden until rows hold still (150 ms, at most 500 ms). The Latest button reads "following or at the end". |
| Live run: answered question | Accepted answer stays locked with its drafts until the projection drops it (`use-selected-thread-requests.ts:465-491`; drafts pruned on resolution `:94-108`) | Drafts are kept after an accepted answer and pruned when the request leaves the open list. The one-line "question: answer" row needs the client to set `answeredText` on resolution (L9-06, client lane). |

P8A2-03 remainder: file "Save or share" can use `loadWorkspaceMedia` (RN shares the same `media-file` resource) but needs a port of
RN's host preview type table (`goat2-client shared/filePreview.ts:212-225`); skill link menus need a client call that lists the thread's
skills.

Cost: following the end adds one `scrollTo` only when the content grew and the end left the viewport; a streamed token at the end costs
none.

NOT RUN: a simulator pass of the landing and the two-step load (the headless renderer does not draw scroll views); the CSV table page
image (`DelimitedTableView` scrolls); live client.

### Review round 1 (Codex gpt-6.1-terra xhigh, source only, `d9d1fd18931`): FAIL, fixed

- P1: pruning drafts on resolution dropped typed answers of a question that closed without our answer. Typed answers now go to the
  thread's draft first (RN `user-input-drafts.ts:115-160`, `userInputDraft.ts:20-32`). The native model has no request status: a request
  counts as answered only when this screen's answer was accepted or the host reports an answer. A question answered on another device
  whose answer the client does not report therefore returns its typed text instead of losing it. Red: the new test failed on the old code.
- P2: an accepted answer is no longer closed locally; the host's update closes it (RN `:471-473`).
- P2: Latest, a send and the load are told apart from find by a jump counter on the scroll state (`ThreadScrollAnchorState.latestJumps`),
  so a find on the newest message stays in view (RN `ThreadFeed.tsx:430-433`).
- P2: the CSV and TSV page reads at most the first megabyte.
- P2: a home path with no known home keeps its written form for media references (RN `mediaFileReference`); the file menu still
  needs a full path and shows none.
