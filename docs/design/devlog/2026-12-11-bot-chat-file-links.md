# Bot Chat file and folder links

## Goal
In Bot Chat, a bot's link to a folder or file outside its workspace (for example a folder of lecture notes, its
`INDEX.md`, a PDF and a `.hwp`) opens in the bot thread's right panel: a folder as a Files listing, Markdown
rendered, a file with no preview as an honest card that can be saved. Back returns to the bot overview. The file chip
regains its desktop actions: Cmd/Ctrl+click reveals in the file manager, and a right click offers Open in sidebar,
Reveal, Open in the editor and Copy full path. A thread on another machine never offers this machine's file manager.

## Baseline & Audit Evidence
Baseline `origin/goat2` 552e2015e1 (2026-12-11). Owner report: clicking such links did nothing.

Inferred from code at the baseline:
- `apps/web/src/app/Workspace.tsx:535` mounted `V1ThreadRightPanel` in the bot layout only for a turn diff, so
  `rightPanelStore.openFile` (called by `ChatMarkdown` for a file link) changed state nothing showed.
- `apps/web/src/components/chat/MarkdownFileLink.tsx:16-102` dropped `onReveal`, `revealLabel`, `openInEditorMenuLabel` and
  `resolveCopyPaths` that `ChatMarkdown.tsx:791-841` passes.
- `apps/web/src/timeline/V1ThreadTimeline.tsx:466` built a remote bot's thread ref from its raw id, so its file links
  wrote to a panel key no panel read and `ChatMarkdown`'s remote check did not see the thread as remote.
- The host already reads and lists absolute non-secret paths outside the workspace (v1 parity):
  `crates/goat2-host-assets/src/files/file_io.rs:601` (ExternalDocumentRead) and `files/list.rs:170`
  (`folder_for_listing`), with tests in `files/tests.rs:1804` and `:2835`. Only
  `workspace_asset_url` refused a non-media file outside the workspace (`assets/host_media.rs:621-629` accepts media and
  PDF only), so a `.hwp` or office file there could not be downloaded or previewed.

## Decisions
- Host (C4): a new download path for `workspace_asset_url` with a `threadId`, used only after the media path refuses.
  The file or a folder holding it must be named in the thread's own assistant or tool items (the person's own messages
  do not count), scanned newest first within 20,000 lines and 32 MiB of text. Pure matching lives in
  `crates/goat2-host-assets/src/files/thread_refs.rs` (layer 2); wiring in `assets/thread_referenced.rs`. Fail-closed:
  strict secret policy and the host data guard on the path as asked and as resolved, no `..`, no `.git` entry, no
  network or device path, the resolved file inside the resolved referenced folder, no folder at or above the home folder
  or with fewer than two parts, a regular file opened without following links and pinned by device and inode, served as
  `application/octet-stream` under `nosniff`. Same code serves the Pen 2 remote path (`mint_peer_workspace_asset`).
- Reads and listings keep their v1 rules; they were not narrowed to referenced paths (that would regress the Files
  viewer's existing host-file reads). Saves stay confined to the thread's workspace (unchanged; covered by the new test).
- Review round 1 (Codex gpt-6.1-terra, high) on 119abb1f28: BLOCK with two P1 and one P2, all fixed.
  P1 matching: whitespace ended a match inside a longer path, so `/a/Reports 2026/notes.pdf` named `/a/Reports`.
  `thread_refs::path_references` now takes each reference whole (a link destination, `<...>`, code or quotes up to
  its closing mark; a bare path up to whitespace, dropped when the next word may continue it) and compares it exactly,
  percent-decoding the reference itself. P1 Windows: no stable file identity to pin between mint and serve, so the
  download path refuses on non-Unix hosts. P2: every log line counts toward the line limit, and the text limit is
  checked before each string is searched.
- Review round 2 on 230b5fb4ec: BLOCK on one P1 (a bare path with several space-separated words,
  `/a/Reports 2026 course/notes.pdf`, still named `/a/Reports`). Fixed: a bare reference counts only when no later word
  on its line holds a separator or an inner dot; delimited references (links, `<...>`, code, quotes) are unchanged.
  Both multiword cases are in `a_longer_path_with_a_space_never_names_a_shorter_folder`. The review limit is two rounds, so
  this fix landed without a third.
- Review round 3 (asked for by the coordinator) on 9890d022e4: BLOCK on two P1. A bare path with any word after it
  (`saved /a/Reports 2026`) still named `/a/Reports`, and trimming a `:digits` line suffix turned
  `(/a/Reports:2026)` into `/a/Reports`. Fixed with one strict rule in place of heuristics: a reference is compared
  exactly with only a trailing `/` removed (no line suffix, no punctuation), and a bare path counts only when it is
  the last thing on its line. Delimited links, `<...>`, code and quotes still carry paths with spaces. Cost: a
  bare path mid-sentence or followed by a dot or `:12` no longer authorizes a download (fail closed).
- Review round 4 on 5a7a54f073: APPROVE, 0 P0 / 0 P1; both round-3 scenarios confirmed closed. One P2 fixed forward:
  overlapping references (`(/a(/a…` with no closing mark, a long line of bare paths) rescanned the rest of the text per
  reference. Each lookahead is now remembered and only moves forward (linear), a reference is at most 4096 bytes, and
  at most 1024 are kept per text. `overlapping_references_are_read_once` hit a 60 s timeout on the round-3 parser and
  passes in under a second now.
- Web: `bot-home/botPanelFileOpens.ts` subscribes to the bot thread's panel and swaps the thread's panel in for a file or
  Files open; the existing Back bar returns to the overview. Markdown outside the workspace opens in the rendered
  Preview mode: host files are read-only, so the editable WYSIWYG mode is not offered there.
- The right-click menu uses the in-app context menu (`components/ui/menu.tsx` `ContextMenu`) inside a `display: contents`
  trigger, so the chip keeps its place on the text line.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix-bot-file-links-wysiwyg-and-finder | lead lane | host gate, bot panel, file chip actions | see PR (2026-12-11) |

## Verification Proofs
- `cargo test -p goat2-host --test workspace_files` -> 9 passed, including
  `thread_referenced_host_paths_open_read_only_and_secrets_stay_refused`. RED first: with the new fallback disabled the
  same test failed on the `.hwp` mint with `workspace_path_outside_root`.
- `cargo test -p goat2-host-assets --lib thread_refs` -> 4 passed.
- `vitest --project browser MarkdownFileLinkActions.browser.test.tsx MarkdownFileLink.browser.test.tsx` -> 13 passed;
  RED first: the 3 new action tests failed against the baseline component.
- `vitest --project unit src/bot-home/botPanelFileOpens.test.ts` -> 2 passed.
- `playwright test e2e/bot-file-links.spec.ts` (fake host scene `bot-file-links`) -> 2 passed (light, dark).
- `pnpm check:ratchets`, `pnpm run check:i18n` (9 languages, 0 problems), `python3 scripts/check-layers.py --manifests`,
  `node scripts/check-discipline.ts origin/goat2 HEAD` -> clean.

## Open Gaps
- A folder link's chip draws the file icon (its path has no trailing slash, so the icon cannot tell it is a folder).
- Cmd/Ctrl+click reveal and the Reveal menu item are proved in the browser test with stubs; a packaged Desktop run is
  the owner's check.
