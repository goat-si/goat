# iOS thread feed, pull request 3: live visuals, links, images and prompt links

Lane S7 (native iOS thread feed), branch `goat2_nt_ios_s7_feed_pr3`, stacked on pull request 2 (#6551,
`goat2_nt_ios_s7_thread_feed_rest`). RN reference: `origin/goat2` `apps/mobile/src/**`.

## Rows

| Row | RN | Native |
|---|---|---|
| U3-28 live visual Expand | Always shown; page sheet with Done (`LiveVisualWebView.tsx:1779-1794, 1862-1882`) | Always shown; `.sheet` + NavigationStack Done, page sizing; caller `onExpand` still overrides |
| U3-29 live visual error | Script errors and rejections post `goat/error` (500 characters, ResizeObserver noise dropped); banner "Visual error: …" with Fix only when `onRequestFix` exists, and Dismiss; a crashed process reloads up to 3 times, then the banner (`:192-201, 561-574, 1491-1510, 1831-1858`) | Isolated bridge posts to `goatVisualError` (secret-checked); `LiveHtmlErrorBanner`; `LiveHtmlCrashRecovery`; "Unable to render" replacement removed |
| U3-25 Copy prompt link | Long-press on the user copy button when the prompt fits 8,000 UTF-16 units after context references become labels; `goat2://new?prompt=` (`UserMessageCopyButton.tsx:30-45`, `promptLinks.ts:5, 169-186, 213-216`) | `ThreadPromptLink` + context menu on the user footer copy button |
| U3-21 images | Image press opens the media preview (`MarkdownImage.tsx:244-262`) | A paragraph of only images draws them; web images open a full-screen preview with pinch zoom; workspace images open their file |
| U3-20 file links | File links push `ThreadFile` at path and line (`useThreadFeedMarkdown.tsx:196-260`) | `ThreadFeedLink` ports RN's classification (32 RN vectors); opens `.threadFile` when registered, plain text otherwise |

## Limits

- `GoatRoute.threadFile` has no line parameter; the line is parsed and dropped (navigation-lane hook).
- Classification keeps the line only (RN column and end line dropped) and uses Foundation URL parsing, which is not
  WHATWG URL; the ported RN vectors all pass.
- Images inside running prose stay text; workspace images do not preview (no client call serves workspace files).
- Fence detection for prompt links reads fence lines; RN parses markdown, which differs for fences in lists or quotes.
- Script errors are caught from the isolated content world; not yet observed in a live web view.

## Delivery

Workers (Codex gpt-6.1-terra high, macbookpro2) delivered the `LiveHtmlWebView.swift` split, the file-route wiring and
the classifier port with its vectors; the lane lead built U3-28, U3-29, U3-25 and U3-21 and merged the branches.

## Verification

- Head before evidence: `swift build --build-tests -Xswiftc -warnings-as-errors` exit 0; `swift test -j 4` exit 0,
  XCTest 696 tests, 13 skipped (opt-in snapshot writers and two simulator-only accessibility tests), 0 failures;
  `node scripts/check-discipline.ts origin/goat2_nt_ios_s7_thread_feed_rest HEAD` 0 findings.
- NOT RUN: simulator or device runs, a live web view error, VoiceOver.

