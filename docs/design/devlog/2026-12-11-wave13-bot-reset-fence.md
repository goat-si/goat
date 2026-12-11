# Wave 13 audit: a refused bot memory reset no longer fences the bot

Status: fix ready for review (branch `goat2_wave13-bot-reset-fence`, base `origin/goat2` `f1fd78a2ce`).

## Audit

Wave 13 covered the seven PRs merged since Wave 12 (`b3c136faac..f1fd78a2ce`: #5207, #5210, #5211, #5212, #5213,
#5214, #5215) with four read-only Terra (high) slices, each candidate checked against the source.

- #5207, #5210, #5212, #5213: no P0/P1.
- #5211: no P0/P1 (archive stand-ins and retired-switch refusal present).
- #5214: two flags for the owner, not regressions: idle reclaim (120 s) drops the state of stateful stdio servers and
  the lazy tool-list cache is refreshed only after a real start. Both are the documented Perf-R5 tradeoff
  (`2026-12-11-perf-r5-mcp-lazy-scan-loop.md`, "Tradeoff"), which PERF-P0-09's plan audit had rejected as a
  host-wide default.
- #5215: one P1, fixed here.

## P1 (#5215)

`reset_bot_memory` persists `in_progress = true` in `<dataDir>/bots/<botId>/memory_reset.json` before the memory
store runs its preflight. When the preflight refuses (an ambiguous legacy conflict or history slug, a symlink, an I/O
error), the command returns an error but nothing lifts the fence. While it is up, `invalidates_ref` rejects every
engine ref, so each turn for that bot starts a provider session, `started.rs` shuts it down as fenced and
`maybe_start` starts the next one at once: 505 fake-engine starts in 3 s on the unfixed tree, with the turn still
queued. Startup recovery repeats the same refused wipe, so a restart does not help. A withdrawal failure after the
fence was written left it up the same way.

## Fix

- `bot_reset_fence::abort_reset` lifts `in_progress` for one epoch (keeps `reset_epoch` and `invalidated_refs`).
- `complete_bot_memory_wipe` (live reset and startup recovery): on a memory error with no pending reset journal
  (`goat2_memory::bot_reset::bot_reset_journal_pending`; the journal is written after the preflight passes and
  before any change) the fence is lifted. With a journal the fence stays and recovery completes the wipe.
- `begin_bot_memory_reset_fence`: a withdrawal failure lifts the fence; an actor that ended before answering counts
  as withdrawn when no session is registered for its thread.
- `on_checked_permit`: a bot whose reset is in progress starts no engine; the start waits (1 s `not_before`, the
  worktree-cleanup pattern) and runs once the fence lifts.

## Verification

RED on the unfixed tree, GREEN with the fix (`crates/goat2-host-core/src/core/clear_session_tests.rs`):
`reset_bot_memory_refused_before_wipe_lifts_fence_and_bot_keeps_working`,
`bot_turn_waits_without_starting_engines_while_reset_in_progress`.
