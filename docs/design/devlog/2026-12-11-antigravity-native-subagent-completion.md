# Antigravity native subagents complete when their child goes idle

## Goal
An Antigravity (`agy` ACP) native subagent that has finished its work and reported to its parent leaves "running"
while the parent turn keeps working: its card stops the "Working for …" timer, shows Completed with the child's report,
and its transcript drops the live "Thinking" row. A child still working stays running.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `05487db1df9` (2026-12-11).
- Reported (owner, 2026-12-11, live screenshot): an Antigravity thread's native subagent said "Audit complete. The full
  findings table … has been sent to the parent agent", the parent kept compiling, and the subagent card stayed at
  "Working for 49m 52s" with "Thinking / Thinking" under that final reply.
- Observed (agy 1.5.28 binary strings, read-only): `SubagentState` values are only `SUBAGENT_STATE_ALIVE`,
  `SUBAGENT_STATE_KILLED` and `SUBAGENT_STATE_UNSPECIFIED`; the subagent instructions read "You MUST use send_message
  to communicate all results … Your response is NOT automatically relayed … if you do not call send_message, the caller
  will only know that you have gone idle. Always use the caller's id as the Recipient"; `send_message` input is
  `struct { Recipient string; Message string }`. No real Antigravity subagent run was on this machine's GOAT data.
- Inferred from code at `05487db1df9`:
  - `crates/goat2-engine-acp/src/agents/antigravity_subagent.rs` `subagent_update` maps a completed
    `invoke_subagent` to `Running` (correct: it answers at dispatch), and nothing on the wire ever ends the child.
  - `crates/goat2-engine-acp/src/subagents.rs` `turn_settled` completes Antigravity subagents only when the parent turn
    completes (`subagents_complete_on_turn_completion`, v1 `subagentsIdleOnTurnCompletion`). A parent working 49 minutes
    in one turn left its idle child `Running` for 49 minutes: root cause (a).
  - `crates/goat2-engine-acp/src/engine/idle.rs` `idle_settlement_plan` / `can_fast_settle_from_transcript` refuse
    while `blocks_turn`, so the stuck child also blocked the parent's fallbacks for a prompt that never answers.
  - `apps/web/src/agents/AgentTranscript.tsx` `nativeLines` writes `run.finished` only for a non-running lifecycle, so
    the timeline drew its `working` row and a live `thinking` row (`deriveRows.ts`), whose label
    `LiveActivityRow` draws a second time in the shimmer overlay ("Thinking / Thinking"): root cause (b) is the status
    from (a), not a web defect. Host core (`core/actor/engine_events.rs`) only relays `SubagentUpdate` / items.

## Decisions
1. Confirm idleness from the child's own record, not from `send_message` alone: a child may send interim updates and
   keep working. agy writes each child's `brain/<child>/.system_generated/logs/transcript.jsonl` in GOAT's managed
   profile; its latest complete step being a `PLANNER_RESPONSE` with `status: DONE` and no tool calls is agy's "gone
   idle" (the same rule the root transcript fast-`DONE` settlement already uses).
2. One watch task per ACP session (`engine/shared_subagent_idle.rs`), started after a session update when the active
   turn has a running subagent with a known child session; it polls every 5 s, checks only children quiet on the wire
   for 3 s, reads the last 1 MiB tail off the async runtime, and ends when no such subagent remains. A fixed interval,
   because a quiet timer reset by every update would never fire while the parent streams.
3. The child's finished `send_message` whose recipient is the root session becomes the result (head kept, 8000
   chars, shared ruleset plus the session's own token and home scrubbed); else the record's last answer.
4. Status `Completed` (as the turn-end fallback already writes); `Idle` maps to "unknown" on the web.
5. No web logic change; a browser test pins that the native transcript draws live rows only while running.
6. Reopened when woken (final review P1): a child the watch completed and the parent wakes in the same turn goes back to
   running with its result cleared and is shown live again, as the Codex driver reopens a child turn
   (`crates/goat2-engine-codex/src/subagents.rs` `turn_started`); the host accepts a later live `ItemStarted` and a
   second `ItemCompleted` for the same item.
7. Review round 1 (P1): the record is read off the lock, so each subagent counts its activity (every child step and every
   `send_message` naming it) and the watch applies a read only when the turn and that count are unchanged (`IdleRead`).
8. Review round 2 (P1): restarting the quiet window on a wake was not enough, since agy may take longer than 3 s to start the
   new work and the old `DONE` would complete a working child. A wake records the child's record length as a floor
   (`subagent_child_record_len`, a metadata read under the state lock) and drops the old report; the idle probe returns
   the byte offset of its `DONE` line, and only a line starting at or past the floor counts (the record only grows). An
   unreadable length sets an unbounded floor: that child waits for the turn's end.
9. Final review (P1): the report was cut before redaction; it is now kept whole until the tracker redacts it (shared
   ruleset, then the session's token and home) and cuts it to 8,000 UTF-16 units. P2 left as is: the wake floor's
   metadata read runs under the session's state lock (one `stat` per `send_message` that names a known child); taking it
   off the lock would let a fast child write past it first and wait for the turn's end.

## Active Branches/SHAs
| Branch | Scope | Tip |
|---|---|---|
| `goat/cfceaab2` | engine idle watch, tests, docs | code head `52f60ed635b` on `99600b3029e`; see PR |

## Verification Proofs
- RED first: `cargo test -p goat2-engine-acp --test antigravity an_idle_native_subagent_completes` with the `src/` changes
  stashed: FAILED (`the idle subagent completes while the parent turn is still open: Elapsed(())` after 30 s); with
  them: ok (5.8 s).
- RED first (round 2): `a_woken_antigravity_child_completes_only_from_a_record_line_written_after_the_wake` with the floor
  check disabled: FAILED ("the old DONE completed a woken child"); with it: ok.
- RED first (final review): `an_agy_report_is_redacted_before_its_cut_and_a_woken_completed_child_reopens` with the
  report cut before redaction: FAILED ("a token prefix survived the cut"); with the reopen disabled: FAILED (no running
  update); with both fixes: ok.
- Load proof (AGENTS.md fake-child rule): the integration test 50 times in a row on this lane Mac with `RUST_TEST_THREADS=4` and a
  busy loop on every core (10), each loop reaped by a trap: `pass=50 fail=0` in 252 s (at `b6ddddf7493`; the rebase onto
  `99600b3029e` only brought unrelated upstream commits into this crate's fork code).
- On the rebased code head `52f60ed635b` (base `origin/goat2` `99600b3029e`):
  - `cargo fmt --all --check`: exit 0.
  - `cargo clippy -p goat2-engine-acp --all-targets --locked -- -D warnings`: exit 0.
  - `cargo test -p goat2-engine-acp --locked`: exit 0, 32 test binaries, 966 passed, 0 failed.
  - `pnpm --filter @goat2/web exec vitest run --project browser src/v1/seam/goat2/agents/AgentTranscript.browser.test.tsx`: 5/5.
  - `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:parity` (0 findings), `pnpm check:i18n` (0 missing, 0 problems):
    exit 0; `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Independent review (Codex `gpt-6.1-terra`, reasoning high, read-only): round 1 REQUEST_CHANGES (P1 stale off-lock read),
  round 2 REQUEST_CHANGES (P1 wake before new input), final review at `ec04825d446` REQUEST_CHANGES (P1 reopen, P1 redaction
  order), confirmation at `b6ddddf7493`: APPROVE, 0 P0/P1; P2 (metadata read under the state lock) kept, see decision 9.
- NOT RUN: a live agy 1.5 subagent run against this build (no Antigravity subagent session on this Mac; the wire and record
  shapes come from the agy 1.5.28 binary strings and the existing 1.5.20 fixtures); `cargo test --workspace` and the
  cross-platform full CI (batch-only per CI policy); Dev app / packaged app check (engine-only runtime change, no UI code
  changed); `apps/mobile` checks (no mobile files changed).

## Open Gaps
- A woken child whose record length cannot be read waits for its parent turn's end (safe direction).
- The idle rule depends on agy writing `brain/<child>/.system_generated/logs/transcript.jsonl` in GOAT's managed profile; if a
  future agy stops writing it there, subagents fall back to completing at the parent turn's end.
