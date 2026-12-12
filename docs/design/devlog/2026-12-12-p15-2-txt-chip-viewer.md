# P15-2: .txt long-paste chip viewer (worker, virtualized, search, inline edit) and the 0-byte inline guarantee

## Goal
A pasted-text `.txt` chip whose upload succeeds puts 0 bytes of its body into the sent message text (only the
attachment reference reaches the host). A chip whose upload fails, or that cannot upload, is sent inline instead and
says so on the chip ("Sent inline"); a body too large to send inline refuses the send with a reason. The chip opens a
viewer for pastes of 5 MB and more: a worker indexes it in 64-line chunks, rows are virtualized, Cmd+F searches in the
worker and highlights only the visible rows, Copy streams the text in chunks, and an inline line edit makes a new
content-addressed revision of the chip with Cmd+Z restoring the previous one. The viewer is a lazy chunk: no module of it
is in the entry closure.

## Baseline & Audit Evidence
Baseline `origin/goat2` `41e5670357fa` (2026-12-12). Unchanged thresholds (not touched by this slice):
`packages/goat2-client/src/composerPaste.ts` collapses at >= 5 KiB or >= 25 lines after CRLF/LF normalization, unwraps
inline up to 25,000 chars, and Shift+Mod+V bypasses the chip.

Send pipeline audit, inferred by reading code at the baseline:
- `apps/web/src/composer/largePaste.ts` `expandComposerPayload` omits a chip only when its id is in
  `uploadedPasteChipIds`, which `ThreadColumn.tsx` and `BotChat.tsx` build from the live ready uploads in the send's
  `sentAttachments` (`useComposerAttachmentUploads.ts` `readyPasteChipIdsFor`). That half is correct.
- A failed paste upload blocks the whole send: `uploads.hasFailed` counts paste entries and both submit paths return
  early on it (`ThreadColumn.tsx` submit, `BotChat.tsx` submit), with nothing on the chip saying why sending is off.
- A chip restored from the saved draft after a reload or restart never uploads (upload entries live only in memory and
  only `handleLargePaste` and `restoreStashEntry` start uploads), so its whole body is expanded inline; a body over the
  host's 120,000-char message limit (`PROVIDER_SEND_TURN_MAX_INPUT_CHARS`) cannot be sent at all.
- A chip pasted while uploads are unavailable (`addPastedText` returns null) never uploads when they come back.
- After a send, a failed paste upload entry that was not sent stays in the module store.
- The host side names a file attachment in the prompt by its saved path only
  (`crates/goat2-engine-codex/src/attachments.rs` `codex_input`): 0 bytes inline in the message text is 0 bytes of the
  body in the provider prompt.
- `apps/web/src/components/files/largeText.worker.ts` + `VirtualTablePreview.tsx` are the existing worker-indexed
  virtual text view (32-row pages, scaled scroll track for Chromium's height cap, no search or editing): the viewer
  follows its worker protocol and scaled-track pattern.
- Entry bundle on the baseline (`node apps/web/scripts/check-entry-bundle.mjs`): entry 9,514,211 B raw / 2,886,743 B
  gzip; first frame (threads) 9,923,712 B raw. `src/composer/` and the English catalog are in the entry closure.
- Ratchets on the baseline: `react-effect-hooks` 139/139 and `react-effect-hooks-justified` 397/397 (frozen),
  `manual-memo-hooks` 25/25, `use-render-phase-calls` 35/35, `react-compiler-bailouts` 0/0,
  `web-components-dir-files` 713/713, `file-lines-over-1000` 0/0. `BotChat.tsx` is at 971 lines and
  `ComposerPromptEditor.tsx` at 971.

## Decisions
- Inline fallback: a paste chip with a failed upload (or none while uploads are unavailable, or in a side chat) is
  sent inline and shows a "Sent inline" badge; `hasFailed` no longer counts paste uploads. When the inline payload
  would pass the 120,000-char limit, the send stops with a reason and the chip shows "Too large to send inline".
- After a send, paste uploads of the sent chips that went inline are released; uploads that were sent are only dropped
  locally as before (no `deletePendingUpload` race on host-queued sends).
- Chips without an upload in this page start one when the composer mounts, switches draft, or uploads become
  available; `addPastedText` is idempotent per chip id. This reuses the existing mount effect of
  `useThreadComposerState` (no new effect hook; the effect ratchets are frozen).
- Viewer: new files under `apps/web/src/composer/` (not `components/`), loaded through `deferredDialog` (the house lazy
  dialog) and listed in `ENTRY_FORBIDDEN_MODULES` so a static import into the entry fails the build. Worker lifetime
  is tied to the viewer element with a React 19 ref callback cleanup, so closing terminates it. Rows are fixed-height
  monospace lines with a scaled track (VirtualTablePreview pattern). Search runs in the worker (time-sliced, one
  generation at a time, first match posted at once); visible rows compute their own highlights.
- Inline edit is per line (double-click or Enter on a row, Enter commits, Shift+Enter inserts a line break, Escape
  cancels). Each committed edit becomes a revision chip with id `paste-rev-<cyrb53>` and swaps in place in composer
  state (`replaceLargePaste`), which releases the old upload and uploads the revision. Undo/redo history lives with the
  open viewer (bounded by total chars) and ends when it closes.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/p15-2-txt-chip-viewer` | P15-2 lane | apps/web composer paste chips, viewer, i18n | base `41e5670357fa`; tip in the PR (2026-12-12) |

## Verification Proofs
Pending.

## Open Gaps
Pending.

