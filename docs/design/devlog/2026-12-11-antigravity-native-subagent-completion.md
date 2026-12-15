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

---

## Follow-up (2026-12-15): Disk discovery for unbound Antigravity children & open background-task guard

### Goal
Ensure Antigravity native subagents still transition cleanly out of `Running` (dropping the live `Working for ...` timer and trailing `Thinking` row) when `agy` omits `conversationId` from `invoke_subagent` wire output and does not echo child tool frames on the wire, while never prematurely completing a child that is waiting on an open background command.

### Baseline & Audit Evidence
- Baseline: `origin/goat2` at `9d187216440` (2026-12-15).
- Reported (owner, 2026-12-15, live screenshot): an Antigravity native subagent printed its final report message yet remained `Working for 4m 57s` with a trailing live `Thinking` row.
- Observed (local GOAT thread logs and Antigravity ACP profile descriptors/transcripts, read-only):
  - `invoke_subagent` `tool_call_update` payloads omitted `conversationId` in `rawOutput`/`content`, and under GOAT 2's default full-access mode child tool frames were not echoed on the wire, leaving `child_session_id = None` on active native subagents until parent turn settlement.
  - Because `SubagentTracker::idle_watch_due` previously filtered only subagents with `child_session_id.is_some()`, `ensure_subagent_idle_watch` never armed for unbound children; meanwhile `read_subagent_detail` displayed the child's already-finished disk transcript while the subagent item lifecycle remained `Running`, causing `apps/web/src/agents/AgentTranscript.tsx` to omit `run.finished` and render the live `Working`/`Thinking` rows.
  - Child transcripts frequently enter a `PLANNER_RESPONSE` (`status: "DONE"`, `tool_calls: []`) while waiting for a background `run_command` (`GENERIC`, `status: "RUNNING"`, background task id) to deliver its `<SYSTEM_MESSAGE>` completion notice; checking only the last line would falsely complete such a child.
  - Child inbox messages under `brain/<child>/.system_generated/messages/*.json` carry `sender == parent` and `sourceMetadata.tool.toolCall.{id, name}` matching the parent's `invoke_subagent` `native_task_id`, matching the exact-binding approach used in GOAT 1 (`916b5ccc1b2:apps/server/src/provider/acp/AntigravityChildWork.ts`).

### Decisions
1. **Fail-closed disk child discovery & binding** (`crates/goat2-engine-acp/src/agents/antigravity_transcript/child_discovery.rs`, `crates/goat2-engine-acp/src/engine/shared_subagent_idle.rs`, `crates/goat2-engine-acp/src/subagents/idle.rs`):
   - Snapshot pre-existing child descriptor UUIDs at turn start (`record_preexisting_children`) by filename stem so earlier-turn and mid-write pre-turn descriptors are excluded from unbound matching.
   - Arm `ensure_subagent_idle_watch` whenever active subagents exist (bound or unbound), including on buffered continuation replay (`crates/goat2-engine-acp/src/engine/session_engine.rs`).
   - Match unbound launches off the lock via `resolve_subagent_children`: refuse oversized descriptor directories (`> MAX_SUBAGENT_DESCRIPTORS`), directory entry read errors (on descriptors or child inboxes), and any unexcluded unreadable/missing-`conversationId`/mismatched descriptor or unreadable child inbox; Pass 1 binds by bidirectionally unique child inbox `sourceMetadata.tool.toolCall.id` (verified `sender == parent`, and matching string `tool.conversationId` when present); requests with conflicting inbox matches never fall through to Pass 2; Pass 2 fallback (only for candidates whose inbox declares no launch id) rejects contradictory transcript prompts on lone same-role pairs and requires order-independent bidirectional uniqueness on exact role + exact prompt when multiple requests or candidates share a role.
   - Pass all active unbound siblings in the same turn from `SubagentTracker::unbound_lookup_for_item` into `resolve_subagent_children` during `read_subagent_detail` (`crates/goat2-engine-acp/src/engine/session_engine.rs`), selecting only the target `native_task_id` so staggered sibling ambiguity is preserved.
2. **Arrival-time wake-floor and bind consistency** (`crates/goat2-engine-acp/src/subagents/events.rs`, `crates/goat2-engine-acp/src/subagents/idle.rs`, `crates/goat2-engine-acp/src/engine/shared_subagent_idle.rs`):
   - Consume `pending_wakes` inside the shared `SubagentTracker::bind` path (covering both disk discovery and late wire binds), and only apply off-lock idle reads whose `(native_task_id, child)` bind succeeded.
   - Extract newly named `send_message` recipients from buffered unbound-child tool frames on arrival in `child_update` (`buffered_peer_wake_recipients` -> `note_woken`), and preserve per-`toolCallId` recipient deduplication across sender binding on the bound `child_update` path so post-bind status updates never advance a recipient's wake floor past already-completed work.
3. **Open background-task guard & CANCELED handling** (`crates/goat2-engine-acp/src/agents/antigravity_transcript.rs`, `child_discovery.rs`, `subagents/idle.rs`):
   - Track open background `run_command` task IDs across the transcript; when a file exceeds 1 MiB (`CHILD_IDLE_TAIL_BYTES`) and ends in a non-stopped `PLANNER_RESPONSE / DONE`, re-parse the full file on the same handle up to `MAX_READ_BYTES` (8 MiB), failing closed (`None`) if the file exceeds `MAX_READ_BYTES` or fails to re-read.
   - Clear open tasks only on matching `<SYSTEM_MESSAGE>` completion, identity-correlated `GENERIC` `DONE` (non-error) on `manage_task` `kill` or caller-targeted `send_message` (explicit tool-call IDs on `GENERIC` never enter anonymous batch confirmation, even if unmatched), or (only for genuinely unidentified `GENERIC` steps) when every tool call in that `PLANNER_RESPONSE` batch finishes `DONE` without errors.
   - Separate permanent descriptor `SUBAGENT_STATE_KILLED` (`permanent_stop: true`) from transcript `CANCELED` (`stopped: true, permanent_stop: false`) so `CANCELED` still honors `seen_activity` and `idle_floor`, and do not promote `CANCELED` content to `final_response`.
4. **Shared-pattern + session secret redaction across transcript and wire paths** (`crates/goat2-engine-acp/src/agents/antigravity_transcript.rs`, `crates/goat2-engine-acp/src/subagents.rs`, `crates/goat2-engine-acp/src/subagents/idle.rs`, `crates/goat2-engine-acp/src/engine/factory_start.rs`):
   - Apply both `goat2_secret_redaction::redact_text` and session `ToolRedaction` scrubbing plus `sanitize_live_name` validation to `model` and tool names in `parse_child_idle`, `parse_transcript_with`, `SubagentTracker::apply`, `SubagentTracker::child_idle`, and `build_live_detail`.
5. **No UI changes**: confirmed `apps/web/src/agents/AgentTranscript.tsx` already drops live `Working`/`Thinking` rows once `SubagentUpdate` / `ItemCompleted` transitions the subagent out of `Running`.

### Active Branches/SHAs (Follow-up)
| Branch | Scope | Tip |
|---|---|---|
| `goat/00b2cb12` | unbound child disk discovery, background-task guard, review fixes, tests, devlog | based on `9d187216440` (`bae51c3ca25` -> `20fb590e5f0` -> `597f9ef7d0a` -> confirmation-fix commit) |

### Verification Proofs (Follow-up)
- RED first on unmodified `9d187216440`:
  - `cargo test -p goat2-engine-acp --lib child_idle_waits_for_open_background_task_and_completes_after_task_or_report`: FAILED (returned `Some(ChildIdle)` while background task was still open); PASSED after fix.
  - `cargo test -p goat2-engine-acp --test antigravity an_idle_native_subagent_without_wire_conversation_id_completes_via_disk_descriptor`: FAILED (`Elapsed(())` timeout after 3 s); PASSED after fix (0.53 s).
- Independent reviews (Codex `gpt-6.3-astra`, `reasoningEffort: high`, `serviceTier: default`, read-only):
  - Gate D-1 (`9d187216440..bae51c3ca25`): `REQUEST_CHANGES` (0 P0, 4 P1, 4 P2). Addressed in `20fb590e5f0`.
  - Final Round 1 (`9d187216440..20fb590e5f0`): `REQUEST_CHANGES` (0 P0, 5 P1, 3 P2). Addressed in `597f9ef7d0a`.
  - Final Round 2 (`9d187216440..597f9ef7d0a`): `REQUEST_CHANGES` (0 P0, 2 P1, 3 P2 — unmatched explicit `GENERIC` IDs falling into anonymous batch confirmation, post-bind status-only update re-waking recipient, conflicting inbox match falling through to Pass 2, `read_dir` error handling in inbox scan, devlog accuracy). All 5 addressed in the confirmation-fix commit.
- Fresh checks on the review-fix tree:
  - `scripts/disk-preflight.sh`: ok (`dev-machine-check: ok`).
  - `cargo fmt --all --check`: exit 0.
  - `cargo clippy -p goat2-engine-acp --all-targets --locked -- -D warnings`: exit 0.
  - `RUST_TEST_THREADS=4 cargo test -p goat2-engine-acp --locked`: exit 0, 36 test binaries, 1,079 passed, 0 failed, 0 ignored. (Note: an earlier default-concurrency run hit an unrelated hang in `agents::grok_sign_in::tests::timeout_kills_grandchild_process_group`, which passed cleanly under `RUST_TEST_THREADS=4`.)
  - `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`, `git diff --check`, and `target/debug/deps/*.dSYM` count verified on the committed head.
- NOT RUN: live `agy` end-to-end subagent run against this build (wire and disk shapes verified against observed profile layouts in unit/integration tests); `cargo test --workspace` and cross-platform CI; `apps/web` / `apps/mobile` test suites (zero frontend/mobile files changed).

### Open Gaps (Follow-up)
- A child whose transcript exceeds `MAX_READ_BYTES` (8 MiB) or whose `subagents/` directory exceeds `MAX_SUBAGENT_DESCRIPTORS` (256) fails closed (`None` / empty) and completes safely when the parent turn settles rather than completing early from disk.
- If a future `agy` release changes the child inbox or descriptor layout and omits wire `conversationId`, unbound subagents fall back safely to completing at parent turn settlement.
