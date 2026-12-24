# Oversized log payloads and per-thread fence recovery (#7241)

## Goal

A command, tool call, diff or message of any size never stops a thread. When a log write really
fails, only that thread stops, and it carries on in the same host process once its log can be
written again. Other agents keep running.

## Baseline & Audit Evidence

Baseline `6e566d5b856a` (2026-12-24). Paths are at that commit.

- Observed: `cargo test -p goat2-thread-store --test oversized_payloads` on the baseline code fails 3 of 4.
  18 of 25 item shapes are refused with `PayloadTooLarge`. `run.finished`, `user.notified` and
  `request.opened` with an inline item are refused too.
- Inferred: `blob.rs:51-126` `prepare_item` moves one main text per item to one blob. A tool's blob slot is
  taken by its output, and tool input, search results, questions, checkpoints and errors have no
  field that can move.
- Inferred: `store/write.rs:29-38` refuses any other event over 64 KB.
- Inferred: `actor/writes.rs:38-50` (`append`) and `writes.rs:126-138` (`write_failed` with `OnRefused::Fence`)
  fence on every error, a refused size included.
- Observed: a value past a contract bound (`request.opened.context` over 4000 characters) fails to
  serialize as `StoreError::Json`, which `is_refused_write` does not cover although nothing was written.
- Inferred: `store/write.rs:124` and `store/create.rs:58` poison a slot until the store is reopened, so a
  transient I/O error needs a host restart.

- Observed: once a write really fails, the store refuses to read that thread's card, so the notice
  that it is fenced was never sent to clients (fixed in `writes.rs` `trip_fence`).

## Decisions

An independent plan audit (Opus 5.6, high) found no P0 and six P1s; decisions 5 to 8 include its fixes.

1. **Items.** `ItemCompleted` gets one optional field, `fullItem`: a blob with the whole item as JSON,
   without what `blob` holds. `blob` keeps its meaning for every existing reader. `fullItem` is written
   only when the line had to be cut.
2. **The cut** (`blob/fit.rs`). Free text keeps its start and end around a marker that names the bytes
   left out, on UTF-8 boundaries. Lists keep their first entries. The secret rules read each text
   whole before it is cut. The matches over events and items are exhaustive, so a new kind has to
   decide. Ids, statuses, decisions and option values are never cut. Answers over the limit are refused
   before they are logged; the cut covers their copy in `request.resolved` as a last resort.
3. **Other events.** Cut the same way: `goal.updated`, `thread.changed` (the report), `request.opened`,
   `request.resolved`, `run.finished`, `child.started`, `child.reported`, `user.notified`. Never cut, and
   refused before any effect: `input.accepted`, `input.changed`, `thread.created`, `provider.switched`,
   `branch.switched`. The rest hold ids and small values. `checkpoint` stays exempt: it is the store's
   own fold snapshot and readers accept its size.
4. **No fence on size.** `PayloadTooLarge` never fences. A value past a contract bound is
   `InvalidEvent`. Commands with no earlier effect (organize, promote, checked admission) refuse
   instead of fencing when the store refused. An engine request that could not be logged is declined.
5. **Recovery drops the failed write.** `Store::recover_thread` cuts the log back to the last length a
   writer was told is durable, so a send that was reported as failed cannot run twice. It rewrites and
   syncs any bytes whose sync failed, syncs the folder, checks the tail and settles a cut-off run
   with the code startup uses. After its own unfinished swap it trusts the file as a restart does. A
   log replaced by another program stays refused.
6. **The host retries per thread** (`actor/fence.rs`): after 2 s, doubling to a minute, once no engine
   start, preparation, fork or answer is pending. Recovery and its lines share one publish order. The
   actor then starts over from the store, as after a restart, and its queue goes on.
7. **Lost child results.** After a recovery, a child result sent while the parent (or both) was stopped
   is reported once. Startup and recovery share the code.
8. **A refused message can be sent again** under its own request id once the thread is back. Its uploads
   stay marked as sent, and a merge back keeps its receipt: a host that dies before the recovery can
   still find the failed line in the log.
9. **Purge and cold storage.** A connector purge drops `fullItem` with `blob`, also for a person's message
   it rewrote. Cold packing packs both.
10. **The final review of the first commit** (Opus 5.6, high) found no P0 and two P1s, both fixed. A bot
    thread whose retry is refused while its writes are frozen waits again, so it is never left
    stopped without a timer. A child result found by a recovery is dropped by the parent when its log
    already has it. Also from that review: a run whose last lines are refused for size is ended by the
    fence's recovery, and a recovery that fails after finishing a compaction can be tried again.
11. **The second review** (Opus 5.6, high, commit `7d173709`) found no P0 or P1. Its two P2s are fixed: a
    thread stopped while its message is refused sets a retry timer, and a child result that reaches a
    stopped parent is posted on the parent's board only by the recovery.
12. The notice says GOAT is trying again, in all nine languages. It no longer asks for a restart.

## Verification Proofs

- Red on the baseline: see above. The tests for decision 10 were also seen to fail with each fix taken out
  (not the one for a refused finish).
- Two regressions both reviews had missed were found by the wider `goat2-host` suites and fixed in
  `a9c20b8e`: an item written with a blob already in place lost its reference, and a send whose write failed
  released its uploads.
- Observed at `a9c20b8e`, before `goat2` was merged in: the full suites of the changed Rust crates, all of
  `goat2-host` included, gave 7756 passed, 14 failed, 22 ignored.
- Observed at the merge `9cab1642`: ten Rust crates and the `goat2-host` suites this change touches gave 5816
  passed, 4 failed, 10 ignored. `goat2-thread-store` and `goat2-host-core` had no failures.
- Workspace Clippy with warnings denied, format, ratchets, parity, layers and discipline passed at `9cab1642`.
- The failures, none in a test of this change:
  - `headless_browser_host_tests` (2, both runs) also fail on the baseline under load, 3 of 3 rounds.
  - `online_hub_move_carries_a_busy_board_and_fences_the_old_hub` (both runs) finds the store still locked
    after a shutdown. The baseline fails at the same line. Side by side next to a running suite, the baseline
    failed 1 of 7 rounds and this change 2 of 7.
  - `every_command_with_a_host_runs_on_that_machine_only` (both runs) passes alone, 13 of 13. Inferred: the test
    ends the sign-in as soon as it starts, so a slow command never sees the page. Not compared with the baseline.
  - First run only: `offload` (7) fails under load on both, 4 of 10 rounds each side by side. `ws_host` (1)
    expected a skill list that `a372950d35` corrected. `a_second_host_is_refused_before_it_signals_anything` and
    `a_missed_write_during_the_backfill_reads_only_its_own_thread` pass alone (5 and 8 runs) and passed in the
    second run.
- The commits after `7d173709` have had no independent review: the two review rounds the rules allow were used.
- NOT RUN: macOS and Windows, the native apps, and the comparison with GOAT 1.

## Open Gaps

- Clients show the cut text with its marker in the row, approval prompts included. The whole text is
  served by `get_turn_item`; no client has a control for it yet.
- An item whose ids alone exceed the limit is still refused. It is not logged, and the thread goes on.
- Recovery is not built for a store wrapper that does not forward `recover_thread` (test stores only):
  such a thread stays fenced until a restart.
