# Part 5: stopped-run diff anchor and in-place terminal clear (2026-12-10)

Branch `goat2_part5_stopped_diff_and_terminal_clear`, based on `origin/goat2` `32c2eb4c6e`. TS/web only; no Rust change.

Follows [2026-12-09-part5-interrupted-diff-terminal-parity.md](./2026-12-09-part5-interrupted-diff-terminal-parity.md)
(#4709), which found the host side of both items done and added regression tests.

## Audit (on `32c2eb4c6e`)

1. **A stopped run with no assistant text loses its changed-files card.** `deriveTurnDiffSummaries`
   (`apps/web/src/v1/seam/goat2/timeline/turnDiffSummaries.ts`) anchors a run's summary on an assistant
   message, and `deriveRows.ts` attaches it only to that message row. A run stopped (or settled
   `unknown` after a host loss) after editing files but before it wrote any assistant text has
   `assistantMessageId: null`, so its card is drawn nowhere in the timeline; only the right-panel Diff
   turn list (host index) still has it. GOAT 1 has the same anchor rule
   (`916b5ccc1b2` `packages/client-runtime/src/state/threadCheckpoints.ts:52-63`) but no run-end row to
   fall back on; GOAT 2 draws `run_interrupt_result` / a host `error` row (`run-end:<runId>`) for these runs.
2. **A failed run anchors only on a final answer.** Non-interrupted runs use `assistantIdByRun`
   (final answer or no phase). A run that failed after commentary has no card. v1 uses the run's last
   assistant message for every checkpoint; GOAT 2 applied that only to `interrupted`.
3. **Host `terminal_clear` resets the web emulator.** The host sends a clear as
   `terminal_output {reset: true, data: ""}` under a new epoch (`crates/goat2-host-ports/src/terminal/ws.rs`
   `a_clear_resets_every_open_view_then_output_continues`). `packages/v1/client-runtime/src/goat2/terminalMethods.ts`
   maps that to v1's `cleared` event (erase in place, keep the modes the program negotiated, no resize), but the web
   drawer's own watch (`apps/web/src/v1/seam/state/terminal.ts`) treats every reset as a new attach: a full
   libghostty-vt reset (`resetAndWrite`), a new output generation (the drawer then resends its grid,
   `writableSessionGeneration`), and status forced to `running` even for an ended terminal (host clear works on
   live or ended terminals, `service.rs` `clear`).
4. Terminal `restart` and UI controls: no gap. The GOAT 1 drawer has no clear/restart button (Ctrl+L sends a
   form feed, an exited terminal closes); `restartIfNotRunning` attach and the remote/MCP `terminal.restart`
   reach `terminal_restart`. The client-runtime `clear`/`restart` atoms are unused in both v1 and GOAT 2 web.
5. `statusForHostTurn` maps host `pending`/`running`/`cancelled` to `ready` (#4709 follow-up). The only reader
   of summary status is `sessionRevert.ts` (`!== "stale"`) and revert targets come from host-ready turns, so this
   has no visible effect; map `pending`/`running` to `stale` and `cancelled` to `missing` for honesty.

## Plan

- wp1 diff: in `deriveTurnDiffSummaries`, use the last completed assistant message for every finished run whose
  outcome is not `completed`/null (interrupted, failed, unknown). In `deriveRows.ts`, give an `event` row of a
  run-end item (`run_interrupt_result`, or the host's `error` with id `run-end:<runId>`) an optional
  `turnDiffSummary` when that run's summary has no assistant anchor; `MessagesTimeline.tsx` draws
  `AssistantChangedFilesSection` under it (same card, same host read, same Diff panel open); `rowStability.ts`
  compares the new field. Fix `statusForHostTurn`.
- wp2 terminal: in `seam/state/terminal.ts`, an empty `reset` on the current subscription (`subId` unchanged, not
  waiting for an attach, buffer already attached, no gap) applies v1's `cleared` event: status, grid and generation stay.
  A reset on a new subscription or after a core loss stays a new attach.
- Tests red first: `turnDiffSummaries.test.tsx` (failed run anchors on commentary), `projectThread.test.ts`
  (stopped run with only an edit draws the card on its run-end row; a run with an answer keeps it on the answer),
  `seam/state/terminal.test.ts` (clear keeps status `exited`, generation, and replays the pre-clear modes).

## Build notes

- A-gate: Codex `xai/grok-4.7` xhigh, VERDICT PASS, no P0/P1. Its P2s are in: the terminal handler reads `subId` and `waitingForAttach` before they move, and the run-end row is matched by item type and run (fork history rewrites `run-end:<runId>` ids).
- A failed run's end is an `error` work-log entry, so the card attaches to the `work` row holding it as well as to `event` rows (`attachRunEndTurnDiffSummaries` in `deriveRows.ts`).
- The card component lives in a GOAT 2 seam file (`apps/web/src/v1/seam/components/chat/RunEndChangedFilesRow.tsx`); the lifted `MessagesTimeline.tsx` gains one import and one render line, stripped by `rowsFilter.test.ts` and re-pinned in `scripts/v1-lift.d/timeline.txt` and `timeline_render.txt` (plus the `messages-timeline` split digest).

## Verification

- Red first on `32c2eb4c6e`: 5 new cases failed (failed/unknown anchor, host status mapping, run-end card for stopped and failed runs, in-place clear); the core-loss attach control passed.
- Web vitest (seam/state, seam/goat2/timeline, components/chat, seam/components/chat): 943 passed, 2 failed, both `seam/state/queries.test.tsx` scoped search, which fails the same on the unchanged base. `@goat2/client` vitest 685 passed.
- `pnpm -r typecheck` exit 0; `pnpm --filter @goat2/web typecheck` exit 0 after the final layout; `pnpm check:i18n` 0 problems; `pnpm check:ratchets` exit 0; `python3 scripts/v1-lift.py --check` 0 problems.
- Playwright fake-host e2e `apps/web/e2e/stopped-run-changed-files.spec.ts` (Light and Dark): the card sits under "Run interrupted" with "2 files changed"; with the base `deriveRows.ts` the same run shows no card (before shot).
- NOT RUN: cargo (no Rust change; lane rule), full web browser suite.


## C-gate

Codex `xai/grok-4.7` xhigh on `0511f16c1e`: VERDICT PASS, no P0/P1 (targeted vitest 123 passed in its run). P3, fix forward:

- A completed run whose only text is commentary still has no card (GOAT 2 keeps its final-answer anchor for completed
  runs; v1 anchors on the last assistant message, `threadCheckpoints.ts:52-63`). An Esc emergency stop emits no
  `run_interrupt_result` (`projectThread.ts`), so a textless Esc stop has no row for the card.
- Any `error` work item of the run counts as its end and the last one wins, so a later tool error can carry the card.
- `turnDiffSummary` is compared by reference in `rowStability.ts`, as `assistantTurnDiffSummary` already is.
- Not covered by tests: a fork-qualified run-end row, a failed run with commentary (one card), a clear while hidden.
  The exited-clear test's trailing output is not something the host sends after clearing an ended terminal.
