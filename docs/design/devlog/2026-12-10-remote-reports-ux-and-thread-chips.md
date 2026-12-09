# Remote reports UX, first-class Copy thread and pasted thread chips (web + mobile)

## Goal

Owner directive 2026-12-10 (with a phone screenshot of a raw `<remote_reports>` bubble): a report from a launched
thread reads as a clean, visually distinct card on web and mobile, naming its source thread and machine, with no raw
frame text; "Copy thread" is a top-level action in every thread menu; pasting thread links into the web or mobile
composer stacks removable thread chips that send as thread references; thread actions behave the same whether the
thread is local, on a linked machine over Pen 2, or behind a hub.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` at `3fa5fbeaa6` (2026-12-10).
- Observed (screenshot, reported by owner): the phone drew a launched thread's report as a folded "Sent from another
  thread" bubble whose summary and body were the host frame: `<remote_reports>`, the preamble, `Report 1 from thread
  "thr_…" on "cc-05" ["corr_…"]: progress`, the remote-data notice and `> `-quoted text.
- Inferred from code: the frame is written for the agent by `crates/goat2-host-core/src/mcp/remote_dispatch/framing.rs`
  (`frame_remote_report_block`, one report per frame with the thread id) and
  `crates/goat2-host-core/src/core/instructions.rs` (`frame_remote_reports`, several reports, machine only). Neither
  client parsed it: web `TimelineUserMessageRow.tsx` and mobile `renderMessageEntry.tsx` folded it as an agent message.
- Inferred: web "Copy > Thread" sat inside the Copy submenu (`threadActionMenu.logic.ts`, a verbatim GOAT 1 lift). The
  mobile header "…" menu had no copy action and showed nothing at all for a thread on another machine
  (`ThreadHeader.tsx` dropped every action when `remoteManagementReason` was set). Mobile remote rows offered only
  Stop, Mark read and Copy even when the paired host forwards pin/settle/rename (`commandMethod.ts`
  `REMOTE_FORWARDED_COMMANDS`, host status `remoteThreadCommands`).
- Inferred: both composers already had thread chips (web `composer-thread` TipTap node, mobile `thread` context
  records) but only from the `@` picker or GOAT's rich clipboard; pasted `goat-thread://` text stayed raw.
- Inferred: web local "Copy thread" wrote the title unescaped (`[Fix [the] build](goat-thread://…)`), which is broken
  markdown.

## Decisions

- One pure parser shared by both apps: `packages/v1/client-runtime/src/remoteReports.ts`
  (`@goat/client-runtime/remote-reports`): both header shapes, several reports per frame, several frames per message,
  the legacy `Thread <id> (<status>): text` line, and a text-only frame. Frame tags count only at a line start or at the
  end of the message, so a forged `</remote_reports>` inside quoted remote text (always `> `-prefixed by the host)
  cannot end the frame. No imports (Hermes-safe). `findRemoteReportSource` picks the held thread with the report's id
  on the named machine, else the single holder, else none.
- Card design (web `seam/components/chat/RemoteReportsCard.tsx`, mobile `features/threads/RemoteReportCard.tsx`):
  full-width neutral tinted surface, distinct from the right-aligned user bubble; a status dot plus a quiet status pill
  in the semantic colors (completed green, progress blue with a motion-safe pulse, needs input amber, failed red); title
  opens the source thread; machine pill; chevron; collapsed by default with a two-line preview. No side stripes.
- Opening the source thread: a held card opens on its machine; otherwise web asks the host's `locate_thread` (the same
  path chat links use, over Pen 2 with or without a hub) and mobile follows `resolveMobileThreadLink`.
- Copy thread: promoted in the GOAT 2 seam (`threadMenu.ts promoteCopyThread`) so the GOAT 1 lift stays verbatim; it
  feeds the sidebar menu and the header/palette menu. Web keeps the existing link format (`goat-thread://v1/<id>` here,
  machine-scoped `thread:<node>:<id>` for another machine), now through `formatThreadLink`. Mobile copies its chip
  fragment as before. 9 locales on both apps.
- Paste-to-chip: shared `threadLinkPaste.ts` finds GOAT links (also `<…>`-wrapped and bracketed titles),
  machine-scoped chip links and bare links. Web converts in TipTap `handlePaste` (Cmd/Ctrl+Shift+V keeps text); chips get
  a one-click remove button. Mobile converts only links inside the span a single edit inserted, so typing a link by hand
  stays text; the records are the same `thread` records the `@` picker makes.
- Parity: a `remoteThreadCommands` capability flag (client-runtime `remotePanelCapability.ts`, set from host status in
  `goat2/session.ts`) gates Pin/Unpin, Settle/Un-settle and Rename on mobile remote rows; Copy thread is first on every
  row and in the header menu, also for remote threads.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_remote-reports-ux-and-thread-chips` | remote-reports-ux lane | this entry | see PR (2026-12-10) |

## Verification Proofs

On `996fdd9281` unless noted (merge base `3fa5fbeaa6`):

- client-runtime `vp test run` remoteReports + threadLinkPaste: 13 passed; with `src/goat2` and threadReference (on `e184e067ac`): 75 files, 594 passed.
- web `vitest --project unit`: RemoteReportsCard, pastedThreadChips, ComposerPromptEditor, threadMenu, palette parity, ComposerQueuedMessages, inlineThreadChip: all passed. Full `pnpm run test` on `e184e067ac`: 6346 passed, 2 failed (inlineThreadChip, fixed in `7568b1e7ce`; timelineEmbeds, passes alone: load flake).
- mobile `vp test run`: RemoteReportCard, pastedThreadChips, ThreadHeader.memory, threadListV2.remotePriority, i18n catalogs: all passed. Full `pnpm run test` on `e184e067ac`: 8103 passed, 2 failed (remote menu order and header mocks, both updated in `7568b1e7ce`).
- Red first: the forged-closer parser test failed before the line-start rule; the composer paste test fails on the base `ComposerPromptEditor.tsx` (raw link kept) and passes on the branch.
- `apps/web` `pnpm run typecheck` (tsc + tsc-v1): 0 errors. `apps/mobile` `pnpm run typecheck`: 0 errors. client-runtime typecheck: 0 errors.
- `pnpm check:i18n`: 9 languages, 0 missing, 0 new hard-coded text. `python3 scripts/v1-lift.py --check`: 0 problems. `node scripts/check-discipline.ts`: 0 findings.
- `pnpm check:ratchets`: only `file-lines-over-1000` (6/4) fails, on files this branch does not touch (`apps/desktop/src/main.ts`, `AutomationPorts.ts`, `ScreenTabOps.ts`, `apps/web/src/paper/parts.tsx`, `RightPanelTabs.tsx`, `GeneralSettingsScreen.tsx`); `native-title-tooltips` from this branch was fixed.
- Playwright `apps/web/e2e/remote-reports-ux.spec.ts` (Chromium, fake host), light and dark: 2 passed; before frames from the same spec with the base row and queue files.
- A-Gate (codex xai/grok-4.7 xhigh) on `e184e067ac`: FAIL, 3 P1 (unheld report opened on a guessed machine on mobile; ambiguous pasted id chipped as local on web; mobile caret inside the new chip), all fixed in `996fdd9281` with tests, plus P2 single-holder machine check, remote snooze/auto-settle, P3 closer rule.

- C-Gate (codex xai/grok-4.7 xhigh) on `996fdd9281`: PASS, no P0/P1. Its P2 (a thread on this machine matched a report naming another machine, also through `locate_thread`'s local answer) was already fixed in `815e0f8a00` (`findRemoteReportSource` takes this machine's names; `remoteReportNamesOtherMachine`). P3 taken: remote mobile rows offer Snooze only when the row can snooze. P3 left: the phone header for a remote thread keeps only Copy thread (row menu has the forwarded actions); `contextThreadId: null` on phone paste.

- 2026-12-10 merge of `origin/goat2` (after #4866, #4880) into the branch, no rebase: conflicts in `TimelineUserMessageRow.tsx` (kept upstream's PR-watch event row, report cards after it), `composerChipNodes.tsx` (upstream's surface-icon imports plus `XIcon`), `scripts/v1-lift.d/timeline.txt` (hash recomputed) and the mobile catalogs (both key sets). After the merge: `pnpm -r typecheck` 0 errors, `pnpm check:ratchets` exit 0, `v1-lift --check` 0 problems, `check:i18n` 0 missing, client-runtime 591 passed, mobile targeted 21 passed, web targeted 771/772 (`projectSettingsMenu` lazy-load test passes alone), Playwright spec 2 passed.
- Found while re-running the spec: the web "this machine" label is a platform word ("This Mac"), not the host's name, so matching a report against it refused real local reports. `findRemoteReportSource` now refuses a thread here only when the report names a machine the client knows as another one (any machine its remote cards or shells run on, plus an optional list); `remoteReportNamesOtherMachine` takes those names for web's `locate_thread` local answer.

NOT RUN: targeted Rust tests (this branch changes no Rust; the merged Rust is goat2's). NOT RUN: Hermes iOS Simulator screenshot (this Mac has no Xcode; a Mac with Xcode must boot `GOAT Dev iPhone` on the PR head and upload it with `scripts/pr-evidence-upload.sh`). NOT RUN: mobile paste on a device. NOT RUN: `pnpm -r typecheck` across every package (web, mobile and client-runtime ran).

## Open Gaps

- Completed and failed use green and red accents because the owner's brief asked for them; DESIGN.md FE-COLOR-RESTRAINT-01 would draw both in neutral ink. Owner call.
- The phone composer resolves pasted bare links with no context thread (P2, fix forward): a link held both here and on the composing thread's machine resolves to this machine.
- Mobile chips have no on-chip remove button (they are drawn by the native iOS/Android editor); Backspace removes them.
