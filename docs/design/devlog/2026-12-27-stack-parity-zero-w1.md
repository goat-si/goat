# Wave 1 stack: provider parity with live workflows from Claude and Codex

## Goal
One branch, `stack/parity-zero-w1`, holds the seven Wave 1 pull requests, and a real Claude workflow reaches the
person's clients as `thread_live_work` while it runs: with its phases and agents after its turn ended, stopped by a
person, and read when it is over. A native Codex subagent can be stopped the same way.

## Baseline & Audit Evidence
Base `2b747c0bf5349c6d4c205d57186ee3ea63345319`, 2026-12-27. Read from code after the merges:

- `crates/goat2-engine-claude/src/engine/workflow_events.rs` built its updates without `detail` and its finished item
  without `workflow`. `inner_turns.rs` offered a continuation without `trigger`.
- `ClaudeSession` and `CodexSession` did not implement `EngineSession::stop_subagent`, so a native stop answered
  `unsupported`. `read_task_output` had no implementation.
- `pnpm check:ratchets` failed with `host-core-src-lines: 88144 / 88000`.
- #7513 and #7515 each kept native rows running past their turn, with different rules, and conflicted in
  `crates/goat2-host-core/src/core/actor/finish.rs` and `core/host_publish.rs`.

## Decisions
- `NativeWork` (`crates/goat2-engine-api/src/native_work/`) alone decides which rows outlive a turn: rows started outside
  a turn, and subagents of a completed turn that still work. #7513's status filter in the host is gone.
- A subagent whose end was reported without an item is stored as reported, with its last workflow, when the grace or the
  session ends. #7515 stored nothing for one started inside its turn, because clients had dropped the row by then.
- A lost session ends every subagent row it started, also of the turn that still ran. A subagent that finishes under
  another item id than it started with ends the first row too, and what that row had started.
- Ids a client sees are the ones it can send back: `taskId` and `parentTaskId` of a live row, and `taskId` of a
  continuation's trigger, are the `subagentId` of the item. `workflow.taskId` is Claude's own task id.
- An agent that was stopped, was never needed, or lost its process has the new wire state `stopped`. It counts in `total`
  only. Calling it failed would show failures that never happened, and leaving it running or queued would show work that
  is over. A phase runs while agents of it run or wait, so one with only ended agents is over.
- The driver sends an update of a run or agent when anything a client shows of it changed. The host already sends at most
  one frame every 250 ms.
- A continuation names the workflow or background subagent that ended last before it, for as long as the process is kept
  for Claude's own turn (45 s). Work a person stopped starts no such turn and is not named.
- `stop_subagent` is `stop_task` for Claude and `stop_native_subagent` for Codex. A driver that answers `Unavailable` says
  the work does not run, so the host answers `not_running` for it.
- `read_task_output` is `get_task_output`. It takes the id the host knows. An answer that the CLI cannot give for this kind
  of task is no output, not an error.
- The live entry of a thread, its idle budget and the command tail limit move unchanged from the host core to
  `crates/goat2-host-ports/src/core/live_threads.rs`, beside `StreamingText`. No ratchet baseline changes.

## Plan
| File | New, modify | Change |
|---|---|---|
| `goat2-host-ports/src/core/live_threads.rs` | new | `LiveThread`, residency, `bound_command_tails`, moved |
| `goat2-contracts/src/workflow.rs` | modify | agent state `stopped`; generated TypeScript and schema |
| `goat2-client-core/src/domains/workflows/view.rs`, `goat2-client-ffi/src/workflows_ffi.rs` | modify | phase state, FFI state |
| `goat2-engine-claude/src/engine/workflow_contract.rs` | new | run and agent to contract types, details, trigger |
| `goat2-engine-claude/src/engine/{workflow_events,workflows,workflow_model,inner_system,inner_turns,session,session_controls}.rs` | modify | send them, keep the trigger, the two session calls |
| `goat2-engine-codex/src/engine/session.rs` | modify | `stop_subagent` |
| `goat2-engine-api/src/native_work/calls.rs` | modify | `Unavailable` is `not_running` |
| `goat2-host/tests/claude_workflow_ws.rs` | new | fake Claude CLI, real host, real WebSocket |

| Path | How a test triggers it | What proves it |
|---|---|---|
| live after the turn | the fake CLI reports progress after its result | `thread_live_work` over the socket with the ended run's id |
| late client | a second socket subscribes | the same list after `thread_caught_up` |
| native stop | `stop_agents` over the socket | `stop_task` on the CLI's stdin, answer `stopped`, empty list, stored item |
| task output | `get_turn_item` for the stopped run | `get_task_output` on stdin and its text, redacted, in the reply |
| refused output, stop of ended work | driver tests | no output, `not_running` |
| Codex stop | recorded Codex wire | `turn/interrupt` for the child only, the parent turn completes |

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `stack/parity-zero-w1` | Wave 1 integration lane | the merges and the glue | see the pull request |

## Verification Proofs
The pull request lists commands and results for its head commit.

Independent review of the built code (gpt-6.1-terra, xhigh, two rounds): three blockers, all in the tracker and all fixed
with a test in `crates/goat2-host-core/src/core/live_work_tests.rs`. The fix of the last one, the children of a replaced
row, was not reviewed again.

## Open Gaps
- The path of an agent's transcript is looked up when something else about the agent changes. One that appears after an
  agent's last change is not shown.
- `agents::antigravity_sign_in::tests::code_login_rejects_huge_no_newline_stdout_boundedly` takes 2.2 s of its 3 s limit,
  on the base commit too, and fails on a loaded Mac.
- Claude's own notes on `get_task_output` say it refuses agents and workflows. Until a CLI answers, a finished workflow
  without a closing summary shows no output from this path. Its agents and steps come from `read_subagent_detail`.
- No client draws `thread_live_work` yet (Wave 2). The web store still drops a finished run's item rows
  (`packages/goat2-client/src/hostStore.ts`), so a connected web client keeps such work only in `ThreadView.liveWork`.

## Plan audit
An independent read-only audit of plan and conflict resolution (gpt-6.1-terra, xhigh) answered GO-WITH-FIXES with three
blockers. Two were gaps in the tracker and are fixed with a test: an end reported inside the turn could vanish without a
stored row, and settling after the grace lost the workflow last shown. The third, the web store dropping item rows, is how
clients worked before and is the open gap above. The goal no longer claims more.
