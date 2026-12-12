# macOS Desktop and real-device E2E bug-fix bundle

## Goal

Fix six verified macOS / Desktop defects from real-device E2E runs in one PR to `goat2`, each with a regression that
fails on the base and passes after the fix:

| Issue | Severity | Area | Class |
|---|---|---|---|
| #5628 popout-synced and restored pasted-text chips never upload | P1 | `apps/web` composer | C2 |
| #5629 pasted-text viewer search short on CJK lines, Escape closes viewer | P2 | `apps/web` composer | C2 |
| #5630 thread popouts miss zoom button sync, scroll-end IPC, will-prevent-unload | P2 | `apps/desktop` windows | C2 |
| #5635 Codex volume diagnostics cut `/Volumes/<name with spaces>` and never auto-clear | P1 | `crates/goat2-engine-codex` | C2 |
| #5621 settings deep links launch the app but never open Settings | P2 | `apps/desktop` + `apps/web` | C3 |
| #5661 Stage Mode swallows the next pointerup and locks everyone out with AppLock off | P1 | `apps/web` stage | C2 |
| #5662 task-folder `member_for_path` misses members on case variants and uncreated subpaths | P1 | `crates/goat2-host-projects` | C4 (secrets) |

The bundle as a whole is C4 because of #5662 (which member's secrets a process gets).

## Baseline & Audit Evidence

Baseline `origin/goat2` `39158532b969` (2026-12-13). All findings below were read on that commit (inferred from
code unless marked observed).

- #5628: the upload bootstrap effect runs only on `[draftKey, pasteUploadsAvailable]`
  (`apps/web/src/composer/useThreadComposerState.ts:348-356`). Chips that arrive in an already mounted composer through
  another window's draft write (`composerDraftStore.ts` `adopt`) or `restoreAfterFailedSend` never get an upload. The
  strip deliberately shows nothing for "uploads available, no upload yet" (`LargePasteStrip.sendInline.test.tsx`), so
  the defect is the missing upload. Upload entries live in a per-window memory store and every ready entry is sent as an
  attachment (`useComposerAttachmentUploads.ts` `attachments`), so a window that uploads a synced chip must also release
  that upload when another window removes the chip, or a stray `pasted-text.txt` rides with its next message.
- #5629: `#reveal` multiplies the match column by an ASCII advance probed from `"0000000000"`
  (`pastedTextViewerModel.ts:72,126-127,350-353`); Hangul is about 1.4x wider, so the target lands ~1,800 px short.
  Setting `scrollLeft` before a not-yet-rendered row exists is also clamped by the current content width. The search
  input handles only Enter (`PastedTextViewer.tsx` search `onKeyDown`), so Escape reaches the Base UI dialog.
- #5630: `createThreadPopoutWindow` (`apps/desktop/src/window/threadPopouts.ts:70-122`) attaches none of the main
  window's `input-event` scroll-end forwarding, `will-prevent-unload` update-quit bypass, `zoom-changed` handling or
  macOS button sync on load (`apps/desktop/src/main.ts` `createWindow`). Chromium shares zoom per origin, so zooming
  one app window rescales the others too, and their traffic lights must follow.
- #5635: `extract_volumes_path` stops at the first whitespace (`state_volume.rs:570-578`); `extract_path_after` does
  not. Even with the full path recorded, `recheck_active_volume_issues` probes it with `inspect_state_path`, which
  reports an existing file (`state.sqlite`) as "not a directory", so the issue never clears.
- #5621: `classifyIncomingDeepLink` accepts thread, OAuth callback and same-origin app links only
  (`apps/desktop/src/app/deepLinks.ts:182-199`); `goat2-nightly://settings` is dropped. An app link to `/settings`
  reloads the page (`mainIpcHandlers.ts` `openAppLink`), and the renderer never reads its start path for Settings.
  The menu's `open-settings` send is lost on a cold renderer; the deep-link queue (`DEEP_LINK_READY`) is not.
- #5661: `yieldingPointer` is cleared only by a `pointerup` that reaches the viewport
  (`apps/web/src/features/stage/StageViewport.tsx` `onPointerUpCapture`); a release outside leaves pointer id 1 stored
  and the next click's `pointerup` is swallowed. `inert={!appLock}` ignores a surface the person already holds.
- #5662: `member_for_path` canonicalizes (fails for uncreated paths) and compares with a case-sensitive
  `Path::starts_with` (`crates/goat2-host-projects/src/projects/task_folder.rs:292-300`), then falls back to the primary
  member, whose secrets and scripts the process gets. On Windows the canonical `\\?\C:\...` form never starts with
  the stored plain root, so every path falls back to the primary there.

#5637 (Screen Recording after helper grant) was dropped from this bundle by the coordinator: desktop and host parse
the grant correctly and a live repro needs a signed Nightly on macOS 26; a technical comment is on the issue.

## Decisions

A-gate round 1 (Terra xhigh, read-only, on `796dedcff3`): FAIL with one P1 (#5628) and P2s; dispositions below.

- #5628 (A-gate P1 folded): the composer reconciles the draft's chips against the paste entries actually staged for
  that draft (the upload hook's items with a `pasteChipId`), which outlive a disconnect or an unmounted composer in
  the module store. A staged entry whose chip is no longer in the draft is released (another window removed or sent
  it, also while this one was offline or unmounted); a chip with no staged entry starts its upload while uploads can
  start. The send path clears chips and their entries in one task (`clearAfterSend` then `clearSent`), so the
  reconciliation never releases a sent upload. Callers that pass no staged ids keep today's mount bootstrap. The
  strip's tested contract stays.
- #5629: the reveal measures the rendered match: every match `<mark>` carries its row and start column, `#reveal`
  scrolls to the mark when it is already drawn, and a pending reveal is finished by the mark's ref callback when the
  row renders later; a new search, an edit or the close drops a pending reveal (A-gate P2). The ASCII width probe
  goes. Escape in the search field clears the query and puts focus on the list; a second Escape (on the list) closes
  the viewer. The existing browser test's final step changes accordingly, which is the behavior #5629 asks for.
- #5630: one `attachAppWindowLifecycle` helper (no Electron runtime import, unit-tested with fakes) wires scroll-end,
  will-prevent-unload, zoom-changed and, for popouts, the macOS button sync on load. The main window uses it for the
  same three listeners, so the two windows cannot drift again. A wheel or pinch zoom zooms the window it happened in
  (GOAT 1 `DesktopWindow.ts` zooms the originating window); menu zoom keeps the front window. Every zoom re-syncs the
  buttons of the main window and every popout (A-gate P2: `appWindows` holds no popouts). GOAT 1 also forwards
  scroll begin; GOAT 2's main window never did, so that stays out of this parity fix.
- #5635: `extract_volumes_path` stops at `extract_path_after`'s delimiters, or at the closing quote of a quoted path.
  The recheck checks a recorded path that is an existing file through its folder and by opening the file, so a denial
  on the file alone stays (A-gate P2).
- #5621: a `settings` deep-link kind for `<own scheme>://settings[/<page>]` and same-origin `/settings[/<page>]` app
  links with no query or fragment, with at most three `[a-z0-9-]` page segments, matched case-insensitively and
  opened lowercased (C-gate P2: the plain-segment rule is case-insensitive on purpose). An app link with a query or fragment
  (OAuth's `/settings/channels#state=...` resume) stays a page load as today, and OAuth callbacks are classified first.
  The link rides main's deep-link queue to the main window (cold start included); preload and renderer accept the new
  kind, and the renderer opens Settings at that path (`resolveSettingsRoute` maps `/settings` to General) at once,
  before the host's cards caught up, when nothing is queued before it, and behind queued links or files in their order
  otherwise (C-gate P2s: Settings needs no cards; no queued open-file is dropped). Only the
  app's own desktop scheme is accepted, so Nightly never takes Stable's links. Unsupported links are logged by scheme
  and host only.
- #5661: a press of the same pointer id proves the stored yielding press ended, and `pointercancel` clears it. With
  AppLock off the picture is view-only unless the person holds the surface (`yieldMode` `hold`, confirmed); a paused
  co-driven phone stays view-only. Resume hands it back and the picture becomes view-only.
- #5662 (A-gate round 2 P1 folded): the path is resolved through its deepest existing ancestor, stepping only over
  parts that do not exist at all; any other failure (an unreadable folder, a symlink loop, a dangling symlink) leaves
  the folder unresolved. The resolved path is put in plain form (Windows), and a member holds it when the ancestor at
  the member's depth is the same folder by `paths::same_folder` (string, then case-insensitive with device and inode).
  Deepest member wins; a folder outside every member is the primary's; an unresolved folder has no member at all, and
  every caller (secrets, run script, settle scripts, observed check) refuses or skips it. Single-folder projects resolve
  nothing.

C-gate round 1 on `50b71adf3a` (Terra xhigh, read-only): FAIL with two P1s, both folded. #5662: a member folder that
is gone and a folder spelled in other letter case cannot be compared by device and inode, and `same_folder` answered
"another folder", so the primary's secrets applied: member matching is now three-way and "cannot tell" fails closed
(`a_case_variant_of_a_member_folder_that_is_gone_has_no_member`, which answered `Ok(Some("api"))` before). #5628: the
remove, inline, replace and stash handlers still released uploads during an in-flight send: they now defer to the
reconciliation once the send settles (`lets go of an upload removed, inlined, replaced or stashed during a send only
once the send settles`, which released three uploads at once before). GOAT 1 also forwards trackpad scroll begin
(`DesktopWindow.ts`); GOAT 2's main window never did, so it stays out of this parity fix.

C-gate round 2 on `e4dd5169c2`: Opus PASS. Terra FAIL with one remaining #5628 P1: BotChat let a second Enter start a
second dock wait whose `finally` ended the first send's hold. BotChat then admitted one send at a time with a
component hook. Both C-gate P2s on the settings link were folded as described above.

`origin/goat2` moved to `65621485a3` and was merged into the branch (`edd269859f`); the conflicts were imports only
(upstream's `createInitialWindowReveal` and protocol registration in `mainReady.ts` against this branch's `zoomAppWindow`).
That base is at 119811 production lines in `crates/goat2-host-core/src`, one over the `host-core-src-lines` ceiling;
this branch's three function-local `task_folder` imports in `projects/scripts.rs` became one module import (two
lines fewer), so `pnpm check:ratchets` passes without touching the ceiling.

C-gate round 3 on `edd269859f`: Opus PASS (merge resolution, settings queue order and the BotChat guard confirmed).
Terra FAIL with one #5628 P1: the hold was component state while a waiting send outlives its composer, so opening another
chat and coming back mounted a composer that saw no hold, released the upload the waiting send names when its chip was
removed, and could start a second send. ThreadColumn had the same shape. The hold now lives per host client and draft
beside the staged uploads (`composerAttachmentDrafts.ts` `beginComposerAttachmentSend`, exposed as `uploads.beginSend`
and `uploads.sendInFlight`): it covers the whole send through `sendMessage` and `clearSent`, a second send from the
draft is refused while it holds, and Send is disabled meanwhile (GOAT 1 disables the primary action while a send is busy,
`origin/dev` `apps/web/src/components/chat/ChatComposer.tsx`). A waiting send always settles: the host answers or the
client answers every pending command when the connection drops (`packages/goat2-client/src/connectionLifecycle.ts`
`failPendingCommands`). On a refused send a thread puts its draft back with the chip, so the upload stays with it; the bot chat
keeps the draft as edited and lets the upload go. Opus P3 kept as is: on a cold start the main process flushes queued
links before queued files, so a file opened before a settings link can end on the file view.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/06891004` | macOS Desktop E2E bundle lane | this bundle | code head `83311d00ab`, base `39158532b969` merged with `65621485a3` (2026-12-13) |

## Verification Proofs

Regression tests, run before and after each fix (before = base `39158532b969` sources unless noted):

| Issue | Test | Before | After |
|---|---|---|---|
| #5628 | `apps/web/src/composer/useThreadComposerState.crossWindow.test.tsx` | 4 failed, 1 passed | 5 passed |
| #5628 (C-gate round 3) | `apps/web/src/composerPasteSendHold.test.tsx` (real BotChat and ThreadMode) | bot: 2 failed on `edd269859f`; thread: 2 failed with the previous `ThreadColumn.tsx` | 4 passed |
| #5629 | `apps/web/src/composer/PastedTextViewer.browser.test.tsx` | 2 failed, 4 passed | 6 passed |
| #5630 | live Electron probe on real `BrowserWindow`s, popouts made by `installThreadPopouts` (PR body table) | no lifecycle listeners, stale traffic lights | all four listeners, lights re-centred |
| #5635 | `cargo test -p goat2-engine-codex state_volume` | 2 failed, 7 passed | 10 passed |
| #5621 | `apps/web/src/desktop/useDesktopBridges.test.ts`; `apps/desktop/src/app/deepLinks.test.ts` and `preload.deepLinks.test.ts` | web 1 failed of 14; desktop 3 failed of 7 | 14 passed; 10 passed |
| #5661 | `apps/web/src/features/stage/StageViewport.browser.test.tsx` | 2 failed, 8 passed | 10 passed |
| #5662 | `cargo test -p goat2-host-projects task_folder` | 3 failed, 8 passed | 11 passed |

Gates on code head `83311d00ab` (2026-12-13, worktree clean), all exit 0 unless noted: `pnpm -r typecheck`;
`pnpm check:ratchets` (`host-core-src-lines` 119809 / 119810); `pnpm check:i18n`; `pnpm check:frontend --changed origin/goat2`;
`node scripts/check-discipline.ts origin/goat2` (0 findings); `pnpm lint:oxlint`; `pnpm check:parity` (0 findings);
`pnpm -C apps/desktop test` (1790 passed, 6 skipped); `pnpm -C apps/web test` (1189 files, 8084 passed, 1 skipped);
`pnpm -C apps/web test:browser` (195 files, 980 passed); `cargo fmt --check`;
`cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo test --locked -p goat2-engine-codex -p goat2-host-projects`
(618 passed, 6 ignored); `cargo test --locked -p goat2-host --lib` (110 passed); `node scripts/react-compiler-bailouts.ts` on
`BotChat.tsx`, `ThreadColumn.tsx` and `useComposerAttachmentUploads.ts` (CLEAN).

Known failures, not from this bundle:

- `cargo test --locked -p goat2-host-core`: 808 passed, 5 failed, all in `worktree::host_tests::removal_tests`, where a
  worktree the test backdated is kept as "made less than an hour ago". The same filter fails 4 of 40 on the merged base
  sources (`65621485a3`) and 4 of 40 on this head, with a set that changes between runs.
- The first `test:browser` run, beside a Rust build, failed 5 tests in 5 files this bundle does not touch; with the machine
  idle those files passed 27 of 27 twice and the full suite passed 980 of 980.

NOT RUN: `apps/mobile` tests and the iOS Simulator (`apps/mobile` unchanged). NOT RUN: Pen (Go) and the `ci:*` opt-in
jobs (no `pen/` change; Fast CI only by owner policy, local runs above instead). NOT RUN: a Windows or Linux run of the
desktop and Rust changes (#5662's Windows path form is covered by unit tests only). NOT RUN: the OS opening
`goat2-nightly://settings` on a signed Nightly build (#5621 is proven in the main-process, preload and renderer tests).
NOT RUN: #5661 with a real co-driven phone (browser test only).

## Open Gaps

- #5637 stays open (see above).
- C-gate round 4 P2 (fix forward): when a held send settles while no composer shows its draft, an upload whose chip
  left the draft is let go only when that draft's composer mounts again.
- C-gate P3s kept: on a cold start the main process flushes queued links before queued files; holds are per window, so
  a second window on the same draft can still send its own copy; GOAT 1 forwards trackpad scroll begin, GOAT 2 only end.
