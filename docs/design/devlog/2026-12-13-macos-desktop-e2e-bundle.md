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

- #5628: one reconciliation in `useThreadComposerState` tracks the chip ids this page asked to upload for the current
  draft key while uploads can start. A draft-key or availability change resets the set (no releases) and asks every
  chip, as today. Otherwise chips not yet asked are asked once, and asked ids no longer in the draft are released.
  The paste, replace, remove, inline, stash and send paths keep the set exact, so no chip is asked or released twice
  and sent chips are left to the caller's `clearSent`. The strip's tested contract stays.
- #5629: the reveal measures the rendered match: every match `<mark>` carries its row and start column, `#reveal`
  scrolls to the mark when it is already drawn, and a pending reveal is finished by the mark's ref callback when the
  row renders later. The ASCII width probe goes. Escape in the search field clears the query and puts focus on the
  list; a second Escape (on the list) closes the viewer. The existing browser test's final step changes accordingly,
  which is the behavior #5629 asks for.
- #5630: one `attachAppWindowLifecycle` helper (no Electron runtime import, unit-tested with fakes) wires scroll-end,
  will-prevent-unload, zoom-changed and, for popouts, the macOS button sync on load. The main window uses it for the
  same three listeners, so the two windows cannot drift again. A zoom re-syncs the buttons of every live app window.
- #5635: `extract_volumes_path` uses `extract_path_after`'s delimiter set. The recheck probes the folder of a
  recorded path that is an existing file.
- #5621: a `settings` deep-link kind for `<own scheme>://settings[/<page>]` and same-origin `/settings[/<page>]` app
  links, with lowercase `[a-z0-9-]` segments only. It rides the thread-link queue to the main window (cold start
  included) and the renderer opens Settings at that path; `resolveSettingsRoute` maps `/settings` to General. Only the
  app's own desktop scheme is accepted, so Nightly never takes Stable's links. Unsupported links are logged by scheme
  and host only.
- #5661: a press of the same pointer id proves the stored yielding press ended, and `pointercancel` clears it. With
  AppLock off the picture is view-only unless the person already holds the surface; Resume hands it back and the
  picture becomes view-only.
- #5662: the path is resolved through its deepest existing ancestor (so uncreated subpaths behind a symlink resolve),
  put in plain form (Windows), and a member holds it when the ancestor at the member's depth is the same folder by
  `paths::same_folder` (string, then case-insensitive with device and inode). Deepest member wins; no match still falls
  back to the primary.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/06891004` | macOS Desktop E2E bundle lane | this bundle | base `39158532b969` (2026-12-13) |

## Verification Proofs

Planned per issue: the regression test run on the base (fails) and on the fix (passes), named here with its command
once run. Gates: `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, `pnpm check:frontend --changed origin/goat2`,
`node scripts/check-discipline.ts origin/goat2`, touched web unit and browser tests, `apps/desktop` tests,
`cargo test -p goat2-engine-codex` and `-p goat2-host-projects`, `cargo clippy` on both crates.

## Open Gaps

- #5637 stays open (see above).
