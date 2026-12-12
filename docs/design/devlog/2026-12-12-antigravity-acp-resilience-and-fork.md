# Antigravity ACP: run resilience and fork from a turn

## Goal
Six hardening items for the Antigravity (`agy` ACP) engine in `crates/goat2-engine-acp`: keep the agent process while
work started by a finished run still runs, never show a subagent as failed because its record was cut off, release a
parent from a subagent its parent stopped, keep a held run alive while its subagents still write, let a follow-up through
a run held only for a background command, and fork from one turn at the agent's step message.

## Baseline & Audit Evidence
Each item was audited against `origin/goat2` first (the branch is rebased on the tip named in the lane report).

1. **Sessions with open prompts.** `EngineSession::has_pending_background_work` (`engine/session_engine.rs`) is true
   while any turn is open, so the host's idle reclaim (`goat2-host-kit::idle_reclaim`) never stops a session with an
   open `session/prompt` or a deferred background hold; the engine's own early settlements (idle schedule, transcript
   `DONE`) recycle the process on purpose. Gap found one step later: a native background command the run left running
   (agy acknowledges `run_command` with no task id, so no report can match it, and the run ends at `end_turn`) was not
   counted, so an unfocused thread's engine was reclaimed 30 s after the run (`ENGINE_IDLE_RECLAIM_UNFOCUSED_SECS`) and
   the command died with the process.
2. **Cut-off subagent records.** `parse_child_idle` already ignores a last line caught mid-write, and
   `parse_transcript_with` skips any line that is not a whole JSON object, so a cut-off line never fabricates an idle
   or an error. Gaps: a step whose `error` field is empty (`""`, `{}`, `[]`, `0`) was shown as failed; and a child
   stopped mid-write leaves its record ending in a partial line forever, so the idle watch never ended it (item 3).
3. **Stopped children.** A parent stops an agy 1.5 child with `manage_subagents` kill, which only marks agy's record of
   the child under the parent (`brain/<parent>/.system_generated/subagents/<child>.json`,
   `state: SUBAGENT_STATE_KILLED`); a killed child never reports or wakes again. Nothing read that state, so the child
   stayed `Running`, which keeps `blocks_turn` true and disarms the parent's idle-silence and transcript-`DONE`
   settlements: a parent whose prompt never answers hung until Stop.
4. **Subagent liveness.** The idle-silence watchdog is already disarmed while a subagent runs. The background command
   hold (`arm_background_hold`, 30 min) counted only wire updates; agy 1.5 children write only their own record, so a
   held run ended after the hold while a child kept working, and the run's end marked that child completed.
5. **Post-reply background commands.** A run whose prompt answered `end_turn` stays open until its named background
   command reports. `steer` declined with "turn is finishing", the host queued the message behind the run, and the
   person's follow-up waited up to the full hold.
6. **Fork.** Whole-session `session/fork` was already wired for any agent that advertises `sessionCapabilities.fork`
   with load or resume (`engine/fork.rs`, `fork_advertised`). `NativeForkSpec.source_turn` carries the
   `EngineTurnRef` GOAT sent in `TurnStarted` (the driver's own turn id), not an agent step id, and
   `fork_native` refused any `source_turn`. The host picks a turn fork only for a non-head run, with
   `can_fork_from_turn` and `native_turn_ids == Strong` (`goat2-host-ports/src/core/fork/source.rs`
   `choose_strategy`), and falls back to the portable fork on `Unsupported`.

## Decisions
1. **Outliving commands** (`engine/outliving.rs`, `OutlivingCommands`). A run that ends, other than by Stop, keeps
   the native background commands it leaves running; `has_pending_background_work` counts them. They are dropped when
   agy reports them (`Task id "<id>" finished` in a root message, whether a run is open or not, or a report or kill tool
   call in a later run), and at the latest after `background_command_hold` (30 min). The store holds at most 256: every
   insert drops expired entries first, and a store still full evicts its oldest entry, so a command that just outlived
   its run is never the one dropped (C-Gate R1 P1: while a run is open the session reports work without pruning, so
   expired entries used to fill the cap and the new live command was discarded). A Stop keeps its old behavior. When
   the agent process exits, the store is emptied with it (pre-merge review P2): a session handle kept after the exit
   no longer reports work for commands that died with the process.
2. **Detach on follow-up.** `steer` on a run whose prompt answered and that is held only for native background work
   (`background_only_deferral`, nothing pending, not stopped, and no subagent of the run still running) ends the run
   now as `Done` with an info notice ("A background command from this reply is still running. Its result will come to
   this thread when it finishes."), keeps the commands as outliving, and answers `Declined`, so the host requeues the
   message and starts it as the next run.
   The command's later report arrives the way a report after a run always did: in the next run, or as the existing
   continuation request when no run is open. A run nobody follows up keeps the hold unchanged. A run with a subagent
   still at work keeps its hold on a follow-up too (pre-merge review P1): the hold of a flavor that does not defer for
   subagents does not wait for them, but ending the run would mark them completed while they work (a completed run
   completes the subagents it left running); the follow-up is declined as before and queues behind the run.
3. **Child record growth is liveness.** The hold looks every quarter of the hold (7.5 min in production). Each look
   takes the child sessions of the run's running subagents under the state lock, measures their records on the blocking
   pool with no lock held (`AcpFlavor::subagent_child_record_len`, a canonicalize and a metadata read), then retakes the
   lock and applies the measure only when the same run (turn id, prompt sequence, answered, not stopped) is still held,
   and only to children still running in it (`SubagentTracker::note_child_record_lengths`); growth counts as an update
   of the run. The first measure of a child is its baseline (C-Gate R1 P1: the measure used to run under the state
   mutex on an async worker).
4. **Stopped children end as stopped.** The idle watch passes the root session to `subagent_child_idle`; Antigravity
   returns `ChildIdle { stopped: true }` when the record says killed. The record is read bounded (256 KiB), with UUID
   ids, from a folder whose canonical path is inside the profile; the record itself is opened without following a link
   at its name (`O_NOFOLLOW` on Unix, a link check before the open elsewhere) and must be a regular file on the opened
   descriptor (C-Gate R1 P2: no window to swap a link in after a path check). On Unix the open is also non-blocking
   (`O_NONBLOCK`, pre-merge review P2), so a FIFO swapped in for the record cannot hold the blocking-pool thread before
   the regular-file check refuses it. A record of another conversation or one caught mid-write does not count. The
   tracker ends the child as `Cancelled` (the web shows it as stopped) with its
   report if it sent one and no answer from its record; a stop is terminal, so the off-lock read's activity and
   wake-floor checks do not apply. The watch then re-arms the parent's settlements.
5. **Empty errors.** A transcript step counts as failed only for `status: ERROR` or a non-empty `error` value.
6. **Fork from a turn.** `AcpFlavor::forks_at_message` / `fork_at_message_meta`; Antigravity answers for agy 1.5.28 and
   later with `_meta: {"jetbrains": {"air": {"fork": {"messageId": "<step>"}}}}`. While a turn runs, the driver
   records the latest step `messageId` of its root message and thought chunks in a factory-wide `ForkPoints` map
   (session, turn) -> message (at most 4096 turns, oldest dropped). The factory offers `can_fork_from_turn` and strong
   turn ids once an agent advertised a reopenable fork and message forks (also in the session's negotiated
   capabilities). A turn fork sends one `session/fork` with that message; a turn this host process did not see (after
   a host restart), an agent older than 1.5.28, or a fork-run agent that does not fork at messages is `Unsupported`
   before anything is written; JSON-RPC -32602 on a message fork means the agent did not take the message, so it is
   `Unsupported` too (the host's portable fork runs). Whole-session forks are unchanged and send no `_meta`.
   Contract note: `NativeForkSpec` is unchanged; the host contract gap (it carries GOAT's turn id, not the agent's
   step id) is closed inside the driver by the per-process map, so a turn fork after a host restart degrades to the
   portable fork.
7. **Tests.** The mock agent's Antigravity profile gained `GOAT_ACP_SESSION_FORK` (advertise and answer
   `session/fork`, -32602 for a message not in `GOAT_ACP_FORK_KNOWN_MESSAGES`). The hold-liveness test runs against the
   engine's state with a flavor whose record grows on every look (`src/engine/outliving_tests.rs`), so no writer races
   the hold's timer (C-Gate R1 P2: the earlier integration test paced a file writer by wall clock against a 2.5 s hold).

## Verification Proofs
RED first (round 1), with the new tests and mock in place and every other `src/` change reverted to the baseline:
- `cargo test -p goat2-engine-acp --test antigravity_resilience`: `a_background_command_that_outlives_its_run_keeps_the_agent_process`
  (pending work false right after the run), `a_follow_up_ends_a_run_held_only_for_its_background_command` (no run end
  within 10 s of the follow-up), `a_stopped_subagent_with_a_cut_off_record_releases_its_parent` (no run end within
  15 s after the kill) and `a_turn_forks_at_its_last_step_message` (`can_fork_from_turn` false) FAILED; the older-agent
  guard passed.
- `empty_error_values_and_cut_off_lines_never_mark_a_step_failed`: FAILED, left `[true, true, true, true, false, false,
  true, true, true]`.

RED first (C-Gate R1 fixes), each fix reverted alone with the tests in place:
- Old store insert (no prune, newest dropped when full): `outliving_commands_prune_before_the_cap_and_evict_the_oldest`
  and `expired_commands_never_crowd_out_a_live_one` FAILED (no live command kept; pending work false after the run).
- Growth refresh disabled: `a_held_run_stays_open_while_its_child_record_grows` FAILED (the run ended after one hold,
  so the twelve looks never came).
- The held-run check before applying a look removed: `a_look_taken_while_its_run_ended_is_dropped` FAILED (the ended
  run's hold went on with the next run).
- The record opened with a plain open: `a_child_is_killed_only_when_its_whole_record_says_so` FAILED (a record that is
  a link to a killed record inside the profile was read).

RED first (pre-merge review fixes), each fix reverted alone with the tests in place:
- The running-subagent guard removed from the detach check:
  `a_follow_up_keeps_the_hold_while_a_subagent_of_the_run_still_runs` FAILED ("the follow-up ended the run under a
  running subagent": the run finished and its running subagent was written completed).
- The store not emptied on exit: `the_process_ending_releases_the_commands_that_outlived_their_run` FAILED (pending
  work still true after the exit).
- The record opened without `O_NONBLOCK`: `a_fifo_in_place_of_a_childs_record_never_blocks_the_reader` FAILED
  (`Err(Timeout)`: the reader was still blocked in the open after 5 s).

GREEN on the commit: see the lane report for the exact receipts (crate tests, the four sign-in/probe timeout tests
alone, `cargo fmt --all --check`, `cargo clippy -p goat2-engine-acp --all-targets --no-deps -- -D warnings`,
`pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`).

NOT RUN: a live agy 1.5.28 session (message-keyed `session/fork`, a real `manage_subagents` kill record, real
background command reports); the shapes come from the protocol described above and the existing agy fixtures. No
50-run load proof of the new integration tests: they were written and run on the owner's daily Mac, where load proofs
are not allowed; each waits for the fake agent to prove it ran before any deadline it tests. `cargo test --workspace`
and the full CI lanes (batch-only per CI policy). No host or contract crate changed. The non-Unix branch of the record
open (a link check before the open) was compiled only through `cfg`; no Windows build ran.

## Open Gaps
- A turn fork after a host restart falls back to the portable fork (the turn-to-message map lives in the host process).
- Threads in follow-up (bot) mode never steer, so their queued message still waits for the hold; only steered
  follow-ups detach a held run.
- agy's own "has gone idle" inbox notice is not read: a child idle without a `DONE` answer as its last record line
  still waits for its parent turn's end (reading the notice needs a wake floor for inbox files).
- The record folder is checked by its canonical path and only the record's own name is opened without following links;
  a folder swapped for a link after that check is not caught (an `openat` walk would close it).
