# GOAT 2 Recessed Precision — Phase 09 + 10: Work-Log 6 Micro-Glyphs, Same-Kind Run Mid-Dot Deduplication, Command Label Cleanup & Trailing Meta Alignment

## Goal

Ship Wave 1 · Lane C (Phases 09 + 10) of the GOAT 2 **Recessed Precision** overhaul as a stacked PR on `origin/goat/3246e04a` (`b1c1d8a38f83`, PR #6241):
1. **Phase 09 (`INV-09`, `INV-02`, `INV-10`)**: Replace all work-log `⌘` (`solar.command`), squished `11.5px` `GoatWordmark` horn marks, anatomical `solar.brain`, and repeated `solar.toolbox` / `solar.settingsMinimalistic` glyphs in `TimelineToolActivityIcon.tsx` with 6 dedicated crisp `14px / 1.5px` stroke local SVGs (`command`, `thought`, `orchestration`, `file`, `edit`, `search`) plus minimal `14px / 1.5px` status/Needs-you prompt glyphs; deduplicate consecutive same-kind runs with a centered `3px` mid-dot (`opacity: 0.55`, forced-colors `CanvasText` fallback, zero vertical left accent stripes); keep `24px` crisp rhythm and eliminate the `background-position` `live-tool-shine` loop.
2. **Phase 10**: Strip shell wrappers (`/bin/zsh -lc "`, `/bin/bash -lc "`, nested wrappers, PowerShell wrappers) and leading shell safety flags (`set -e`, `set -euo pipefail`, `setopt pipefail`), move leading static `cd <dir> &&` (including chained relative `cd a && cd b`) into a subtle secondary `in <dir>` suffix (omitting workspace-root `.` / `/repo/./`, preserving `/`), and align trailing metadata cleanly on the right edge (always-visible header timestamp, hover/focus child timestamp, duration shown strictly when `>= 5s`, chevron only on expandable rows).

## Decisions & Scope Boundaries

- **Exclusive Write Scope (Zero Sibling-Lane Overlap)**: All work-log CSS lives in dedicated [`apps/web/src/components/chat/TimelineWorkLog.css`](../../../apps/web/src/components/chat/TimelineWorkLog.css) imported by `TimelineWorkGroupRows.tsx` and `TimelineWorkEntryRow.tsx` (zero edits to `app.css`, `index.css`, `WorkLog.tsx`, `TimelineRowParts.tsx`, `MessagesTimeline.tsx`, `solar/index.tsx`, or `packages/client-runtime/*`).
- **Display-Only Command Cleanup vs Copy Fidelity**: Kept `commandDisplayText()` in `packages/goat2-client/src/work-log/commandLabel.ts` untouched for `V2ItemInspector` Copy and `ShellCommandBlock` fidelity (so copying a command never loses its `cd` directory or `set -e`). Added pure [`packages/goat2-client/src/work-log/commandRowLabel.ts`](../../../packages/goat2-client/src/work-log/commandRowLabel.ts) (`parseCommandRowLabel`, exported from `@goat2/client/work-log`) for compact work-log row labels, preserving broken-quote redacted wrappers, `set -- ...` positional assignments, `cd -`, `cd ||`, dynamic `cd $(...)`/`cd ${...}`, and heredocs, while joining chained relative `cd` segments (`cd apps && cd web && ...` -> `apps/web`).
- **Lone Command `workspaceRoot` Resolution**: Updated `apps/web/src/timeline/messages-timeline/deriveRows.ts` so lone `command_execution` entries omit pre-formatted `displayLabel` (matching lone `edit` entries) and resolve workspace-relative `in <dir>` inside `TimelineWorkEntryRow.tsx` (omitting redundant workspace-root `cd`). The `in <dir>` span uses `min-w-0 shrink truncate` + `.work-log-dir-suffix { flex: 0 2 auto; max-width: 40%; }` so long outside-workspace paths never starve the primary command label in narrow panes.
- **Virtualized Same-Kind Run Deduplication**: `computeDeduplicatedWorkEntryIds()` in `TimelineWorkEntryRow.logic.ts` accounts for screen decorations, custom/computed tool icons, failures, warnings, Needs-you prompts (`approval_request` / `user_input_request`), `session_cleared`, and expanded predecessors, and passes a stable invalidation signature through `LegendList`'s `extraData` so recycled rows never hold stale mid-dots.
- **Compositor-Only Active Pulse (`INV-10`)**: Removed `live-tool-shine` (`background-position` keyframes) from `TimelineWorkGroupRows.tsx` and replaced it with `.work-log-active-glyph` (`opacity`-only pulse on the active icon, honoring `var(--visible-animation-state, paused)`, `html[data-motion-rest="true"]`, `html[data-reduced-motion="true"]`, `prefers-reduced-motion: reduce`, and `forced-colors: active`).
- **Trailing Metadata & `>= 5s` Duration Gate**: Added optional `durationMs` on `work-toggle` (compared in `rowStability.ts`) and decoded Effect `DateTime` / ISO timestamps via `workEntryDurationMs` / `workGroupDurationMs`, thresholding strictly at `WORK_LOG_MIN_DURATION_MS = 5_000` before formatting (omitting sub-5s noise, running rows, and `screenMeta` rows whose inline summary already renders screen receipts).
- **V1 Adaptation Hash & File-Size Ratchet**: Kept `TimelineWorkEntryRow.tsx` at `951` lines (`<= 1000`) and recorded exact inverse pairs in `apps/web/src/timeline/timelineWorkEntryRowAdaptation.test.ts`.

## Active Branches / SHAs

- Base branch: `origin/goat/3246e04a` (`b1c1d8a38f83ddb2b2e19221c081b4e8650b2f76`, PR #6241)
- Working branch: `goat/43a01003` (stacked PR targeting `base: "goat/3246e04a"`)

## Audits & Verification Proofs

### Pre-Build A-Gate (Parallel Read-Only Audits at `b1c1d8a38f83`)
- **Astra (`gpt-6.3-astra`, `high`, `full-access`)**: 0 P0, 3 P1, 5 P2 — flagged `LegendList` `extraData` invalidation for predecessor-only changes, lone command pre-formatting in `deriveRows.ts`, and `rowStability.ts` `durationMs` comparison. All resolved before Build.
- **Opus (`anthropic/claude-opus-5-5`, `high`, `full-access`)**: 0 P0, 8 P1, 7 P2 — flagged `commandDisplayText` Copy fidelity vs dedicated `commandRowLabel.ts`, `stroke-2` call-site override, full 21-icon mapping (`message-circle` Needs-you separation), `timelineWorkEntryRowAdaptation.test.ts` & 1000-line ratchet, and `TimelineWorkLog.css` animation/reduced-motion gates. All resolved before Build.

### Post-Build C-Gate (Parallel Diff Reviews on Final Diff)
- **Astra (`gpt-6.3-astra`, `high`, `full-access`)**: **APPROVE** (0 P0/P1; 4 P2s noted, 3 addressed in Round 2 polish).
- **Opus (`anthropic/claude-opus-5-5`, `high`, `full-access`)**: Round 1 `REQUEST_CHANGES` (1 P1: `shrink-0` on `[data-work-command-dir]` could starve command label on long outside-workspace paths); fixed with `min-w-0 shrink truncate` + `max-width: 40%` plus forced-colors `CanvasText` mid-dot, chained `cd` path joining, `/repo/./` normalization, and single `rowDuration` calculation -> **Round 2 APPROVE (0 P0/P1)**.

### Verification Proofs (Fresh Runs on Final Tree)
- Red → green regression proof:
  - Before implementation: `packages/goat2-client/src/work-log/commandRowLabel.test.ts` failed (`exit 1`) and `apps/web/src/timeline/workLogPhase09_10.test.tsx` failed (`29/29 failed`, `exit 1`).
  - After implementation:
    - `pnpm --filter @goat2/client exec tsc --noEmit` -> exit `0`.
    - `pnpm --filter @goat2/client exec vitest run src/work-log/` -> `9` files, `133/133` passed, exit `0`.
    - `pnpm --filter @goat2/web exec vitest run --project unit src/timeline/workLogPhase09_10.test.tsx src/timeline/timelineWorkEntryRowAdaptation.test.ts src/timeline/TimelineToolActivityIcon.test.tsx src/components/chat/TimelineWorkEntryRow.outputCap.test.tsx src/timeline/toolCallDisplay.test.ts src/timeline/messages-timeline/turnFolds.test.ts src/timeline/workGroupRows.generatedImage.test.ts` -> `7` files, `62/62` passed, exit `0`.
    - Additional timeline unit regression runs (`TimelineSurfaces.i18n.test.tsx`, `partThreeItems.test.ts`, `rowsFilter.test.ts`, `uxClosures.test.tsx`, `workSummary.runtime.test.ts`, `surfaceActivityChips.test.tsx`, `toolRowDecorations.test.ts`, `screenCellRow.test.ts`, `timestampFormat.test.tsx`, `timelineFollow.test.tsx`, `motionCss.test.ts`, `timelineEmbeds.test.tsx`, `turnDiffSummaries.test.tsx`, `threadView.i18n.test.tsx`, `runningThreadTimeline.test.tsx`) -> `15` files, `141/141` passed, exit `0`.
    - `pnpm --filter @goat2/web typecheck` -> exit `0`.
    - `pnpm --filter @goat2/web build` -> exit `0` (`vite v8.4.0`, `8963` modules).
    - `pnpm --filter @goat2/web check:entry-bundle` -> exit `0`.
    - `node scripts/audit-unwired-seams.ts` -> exit `0` (`ts-orphan-exports-and-stubs` `218 / 219`, 0 new orphans).
    - `node scripts/check-discipline.ts origin/goat/3246e04a HEAD` -> exit `0` (`discipline: 0 finding(s)`).
    - `pnpm check:ratchets` -> our diff introduced **0** ratchet regressions (`file-lines-over-1000`: `0/0`, `manual-memo-hooks`: `25/25`, `web-components-dir-files`: `711/711`, `frontend-layer-violations`: `0/0`; the 2 non-null assertions initially flagged in `commandRowLabel.ts` were removed; the remaining 11 `non-null-assertions` are pre-existing on base branch `origin/goat/3246e04a` in `apps/web/src/appearancePaletteScope.ts`, outside Lane C's exclusive write scope).
    - Headless Playwright Light & Dark Before vs After captures (`1440x900` @ 2x, `/?fake=v1-toolcalls` with expanded work group; Vite terminated in `finally`, `pgrep -l vite` confirmed `0` lingering processes) visually inspected and uploaded to the PR via `scripts/pr-evidence-upload.sh` (0 PNGs committed).

`NOT RUN:` `cargo test` / `cargo check` (zero Rust files modified), `apps/mobile` Release Hermes iOS Simulator build (zero `apps/mobile` files modified), full `apps/web` Playwright E2E suite (targeted Light/Dark `/?fake=v1-toolcalls` captures run instead; CI `ci:web` runs the full web checks), and narrow-pane / Windows forced-colors live browser probe.

## Open Follow-Ups (Non-Blocking P2/P3)

1. **P2 — Localized `in <dir>` preposition**: `apps/web/src/i18n/translations/*/ux.json` is outside Lane C's write scope; follow up with an i18n key (`ux.runtime.commandInDir`) across all 10 locales so Korean/Japanese word order matches naturally.
2. **P2 — Group header single-command `workspaceRoot` shortening**: `singleToolCallLabel` (`apps/web/src/timeline/messages-timeline/workEntryLabels.ts:62`) has no `workspaceRoot` parameter when building a collapsed single-command group summary; thread `workspaceRoot` into `deriveRows` if single-command groups should also omit workspace-root `cd` in headers.
3. **P3 — `LegendList` virtualized expansion integration test**: Add a browser test exercising `ExpandedWorkGroupEntries` live toggle + predecessor-only mutation in `LegendList`.
