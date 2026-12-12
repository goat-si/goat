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
- Rows: a line longer than 1,000 UTF-16 units continues on the next fixed-height rows, cut between code points (A-gate
  P1: a cap that hid the rest of a 5 MB one-line body). Line numbers show on a line's first row, `↳` on the rows that
  continue it. A body of short lines (the usual paste) gets one row per line and no extra index.
- Inline edit is per row (double-click or Enter on the list, Enter commits, Shift+Enter inserts a line break, Escape
  cancels; a short line is one row, so this is a line edit). Each committed edit becomes a revision chip with id
  `paste-rev-<cyrb53>` and swaps in place in composer state (`replaceLargePaste`), which releases the old upload and
  uploads the revision. Undo/redo history lives with the open viewer (bounded at 32M chars) and ends when it closes. A
  search re-run after an edit, undo or redo keeps the view where it is; only a typed query scrolls to its first match.
- Paste uploads are idempotent per chip id and no longer deduplicated by content hash: chips are already unique by
  content in their draft, and a hash match on another chip's entry left a chip with no upload and no badge (A-gate P2).
- Copy copies the worker's current body whatever document is showing (never dropped behind an edit), and a clipboard
  write that finishes after the viewer closed starts no timer (A-gate P2). Send to main from a side chat checks the
  inline limit too (A-gate P2).
- The viewer file is in `apps/web/v1-lift-manifest.json` `seam`: Tailwind scans only manifest files
  (`apps/web/postcss.config.js`), and `node apps/web/scripts/check-web-flat.mjs` named the viewer's missing utilities.
- Deliberate difference from GOAT 1 (pinned `916b5ccc1b2`, `apps/web/src/components/chat/useComposerAttachmentIntake.ts`
  as cited by the A-gate): GOAT 1 checks attachment slots and staging size before folding a paste and toasts at once;
  here the chip is made and a chip whose upload cannot be staged says "Sent inline" or "Too large to send inline" on
  the chip right away, and the send refuses with the reason. Not lifted: the inline fallback replaces GOAT 1's block.

## PABCD record
- P: this entry (plan, audit evidence, decisions above), class C3.
- A: independent A-gate on `41e5670357fa..70fc62532e` (Codex `gpt-6.1-terra` xhigh, read-only): REQUEST_CHANGES,
  1 P1 (rows cut at 4,096 chars) and 4 P2 (Send to main limit, content-hash dedup, copy during edit, timer after
  close). All five fixed in `70143c7c12` with tests.
- B: commits `6c275aa412` .. `70143c7c12` on `feat/p15-2-txt-chip-viewer`.
- C-gate round 1 on `41e5670357fa..ae5ab791ff` (two independent reviewers, read-only):
  - Codex `xai/grok-4.7` xhigh: REQUEST_CHANGES. P1: closing the viewer while a row edit was on its way dropped the
    revision (the close cleanup terminated the worker and resolved the edit to nothing). P2: a search still scanning
    landed on match 0 instead of the first match at or after the view. P3: px literals in two class names.
  - Codex `anthropic/claude-opus-5-5` xhigh: PASS (no P0/P1). P2: the same close drop. P3: undo or redo of a wrapped
    body reset the row count; editing could start on a chunk still showing the previous revision; the inline-limit
    check ran before comments, annotations and SnapShot context were appended; the limit message assumed a failed
    upload and formatted the number in the default locale; past-tense "Sent inline" translations; the edit hint was not
    tied to the list.
  - Fixed: a closed viewer keeps its worker until an in-flight edit answers (at most 10 s), then the revision is
    swapped in and the worker ends; landing is `pastedTextSearchLanding` (first match at or after the view, wrapping
    only once the run is done); `h-[80vh] max-h-190` and `rounded-xs`; `load()` keeps the row count until the worker's
    meta; edits start only on chunks the worker gave for the current body (the first screen counts); the limit is
    checked on the final outgoing text (ThreadColumn `submitText`, BotChat after `quoteOutgoing`); new limit copy in 9
    locales and the number in the app's locale; present-tense badge in de, es, fr, pt-BR and ru; `aria-describedby`.
  - RED before the fix (`pnpm exec vitest run --project unit src/composer/pastedTextViewerModel.test.ts` with the model
    and viewer of `ae5ab791ff`): "hands an edit sent just before the close to the composer" and "edits a row only once
    the worker has given it" failed; both pass after. The Chromium close test passes on both (the dialog's exit outlasts
    the worker's answer there), so it is an end-to-end check, not the RED proof.
  - Kept open (P3, recorded below): no automatic retry of a failed paste upload when uploads return; Enter edits the
    active match's row or the first row on screen; an edit or a chip removal during BotChat's `dock.beforeSend` wait
    can release an upload that send holds (the removal race predates this slice).
- C-gate round 2 (`xai/grok-4.7` xhigh, continuing its round 1) on `ae5ab791ff..86b1d893f3`: PASS, no P0/P1; its one
  P3 (French said "envoi" for an upload) is fixed in `f343c682a7`, with a type narrowing the workspace typecheck caught
  in the worker's landing. C-gate result: both reviewers at 0 P0/P1.
- Under load (reviewers running tests on the same Mac), `src/composerUploads.browser.test.tsx` "uploads image and file"
  timed out once at its 1 s poll on `86b1d893f3`; neither it nor `useComposerAttachmentUploads.ts` changed since
  `ae5ab791ff`, and three runs alone passed 15/15.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/p15-2-txt-chip-viewer` | P15-2 lane | apps/web composer paste chips, viewer, i18n | base `41e5670357fa`; tip in the PR (2026-12-12) |

## Verification Proofs
Observed on a macOS build host (Chromium from the repo's Playwright), base `41e5670357fa`:
- RED on the base: `cd apps/web && pnpm exec vitest run --project browser src/composer/pastedTextSend.browser.test.tsx`
  failed 3 of 4 (restored chip never uploaded; failed upload produced no "Sent inline" and blocked the send; no
  over-limit reason). The uploaded-chip case passed on the base (the omission already worked there). The C-gate's
  close-during-edit and stale-row fixes were RED on the model of `ae5ab791ff` (see the PABCD record).
- On `f343c682a7` (the code of the PR head; later commits change only this entry): that file 4/4;
  `pnpm check:ratchets` (0 regressions), `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings),
  `pnpm check:frontend --changed origin/goat2` (ok), `pnpm check:i18n` (9 languages, 0 missing, 0 problems),
  `pnpm check:parity` (ok), `pnpm -r --workspace-concurrency 4 typecheck` (ok), `cd apps/web && pnpm test` (1156 files,
  7834 tests passed, 1 skipped), `pnpm exec vitest run --project browser src/composer src/composerUploads.browser.test.tsx`
  (13 files, 47 tests passed), `node apps/web/scripts/check-entry-bundle.mjs` (passed).
- Entry bundle: entry closure 9,514,211 -> 9,519,343 B raw, 2,886,743 -> 2,887,986 B gzip (+5,132 / +1,243). The only
  viewer module in it is `composer/deferredPastedTextViewer.ts` (319 rendered bytes); `PastedTextViewer.tsx`, the model
  and the index are the `PastedTextViewer-*.js` chunk and the worker is `pastedText.worker-*.js`. The rest of the delta
  is the chip strip, composer state and upload wiring and 20 English strings.
- 5 MB gates (`pnpm exec vitest run --project browser-perf src/composer/PastedTextViewer.performance.browser.test.tsx`,
  timed with performance.now() inside the animation frame that has the rows): 5 MiB, 65,536 lines: open median 16.7 ms
  (max 17.2), first match median 17.8 ms (max 17.9) for needles across the body, 120-frame flick at 60.00 fps with 0
  long frames and at most 31 rows in the DOM, 0 workers after each close. 5 MiB on one line: open 19.4 ms, first match
  17.9 ms on row 5,242.
- `node apps/web/scripts/check-web-flat.mjs` exits 1 for four files this slice does not touch
  (`components/files/NewFolderField.tsx`, `composer/ComposerSuggestionGhost.tsx`, `fleet/FleetMachineSshRecovery.tsx`,
  `forge/ForgeListViewSwitch.tsx`); none is in the base manifest either (inferred: same files, same manifest entries).

NOT RUN: the Electron desktop app by hand; mobile (no `apps/mobile` change); the full web browser project beyond the
composer and upload files (CI `lane=web` on the PR head covers it).

2026-12-13, PR #5562 conflicted with `goat2`: merged `origin/goat2` `ddd2e4384429` once (`9dbc68ee41`; the only conflict
was `apps/web/entryIsolation.ts`, both lists kept; P14-4b's lazy English catalog keeps `composer.json` in the core
catalog). On `9dbc68ee41`: ratchets, discipline, check:frontend, check:i18n (10,279 keys, 0 problems), check:parity,
`pnpm -r typecheck` and the entry check pass; browser composer and upload files 13/47 pass; 5 MB gates: open median
16.8 ms (max 22.8), first match median 17.7 ms, 60.00 fps, one-line open 16.4 ms / first match 17.9 ms. Entry against
`ddd2e4384429`: 8,058,511 -> 8,063,634 B raw, 2,442,165 -> 2,443,225 B gzip (+5,123 / +1,060), the same modules as
before. `cd apps/web && pnpm test`: 7,884 passed, 2 failed in `timeline/minimapLift.test.ts` and
`timeline/timelineWorkEntryRowAdaptation.test.ts`, which hash `components/chat/TimelineMinimap.tsx` and
`TimelineWorkEntryRow.tsx`; those files and tests are identical to `ddd2e4384429`'s, so they fail on `goat2` itself.

2026-12-13, after #5556 (ci:full fixes, timeline test pins) and #5565 (opt-in jobs on lidge) landed: merged
`origin/goat2` `c7b8b1fd6d42` once (`2a0d253c2c`, no conflicts; the merge touches no file of this slice). On
`2a0d253c2c`: ratchets (0 regressions), discipline (0 findings), check:frontend --changed (ok), check:i18n (10,279 keys,
0 problems), `pnpm --filter @goat2/web typecheck` (ok), entry check (passed; entry 8,063,634 B raw / 2,443,225 B gzip);
unit projects over `src/composer`, `src/threads`, the upload hook and the two timeline tests: 117 files, 795 passed,
1 skipped (both timeline tests now pass); browser `src/composer` (with `composerUploads`): 47/47 in three runs
after one run with 46/47, where `composerUploads.browser.test.tsx:41` (`expect.poll`, default 1 s) timed out while
the 117-file unit run shared the CPU; that file alone 15/15. 5 MB gates: open median 16.7 ms (max 17.5), first match
median 17.9 ms, 60.00 fps, 0 long frames, 31 rows max; one-line open 13.6 ms / first match 17.9 ms on row 5,242.
Affected opt-in CI: `ci:web` on the PR head (run linked in PR #5562).

## Open Gaps
1. Revision undo history lives with the open viewer; closing it ends the history (the chip keeps its latest revision).
   Next step if wanted: keep the last revisions per chip in memory for the page's lifetime.
2. Very long single-line bodies wrap at a fixed 1,000 characters, not at the viewer's width.
3. A search match that crosses a 1,000-character row cut is found and selected, but other (inactive) matches are
   highlighted only within one row.
4. A failed paste upload is not retried when uploads come back; the chip says "Sent inline" with Retry.
5. Keyboard editing reaches the active search match's row or the first row on screen (rows are not focusable one by one).
6. Editing or removing a chip while BotChat's send waits in `dock.beforeSend` can release the upload that send holds.

