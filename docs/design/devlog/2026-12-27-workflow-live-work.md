# Workflows and native subagents stay live after their turn

## Goal
A workflow or native subagent that goes on after its turn ended is visible on every client while it runs, with its phases
and agents. A client that connects late sees it too, and a person can stop it.

## Baseline & Audit Evidence
Baseline `7621d07a06b50c4a86d5527af3486d89383edb67`, 2026-12-27. Read from code:

- `crates/goat2-host-core/src/core/actor/engine_events.rs:77-82` took a started item only for the running turn, so work
  started by a background task was dropped.
- `engine_events.rs:582-592` logged a native subagent's progress and sent nothing.
- `crates/goat2-host-core/src/core/stop_agents.rs:55-64` answered `unsupported` for every native target, and
  `not_running` once the parent's run had ended.
- `crates/goat2-host-ws/src/ws/remote_thread.rs:500-512` ends a relayed thread stream on a frame type it does not know.

## Decisions
- One frame, `thread_live_work`, carries all running native work of a thread. Each frame replaces the one before it, and
  an empty list clears. Nothing is stored: the finished work is the `item.completed` line, as before.
- The host sends at most one frame per thread every 250 ms. An empty list goes out at once.
- The snapshot follows `thread_caught_up` on every subscribe and resume. After a resume an empty list is sent when the
  client had been shown work. A feed skips a broadcast its snapshot already held (`revision`).
- Agents are counted per phase first, and the list is cut after that. Counting a cut list again changes nothing, so the
  driver, the host and a client can all apply the same function. Limits are 64 agents per workflow, 128 per frame and
  64 tasks per frame.
- The host redacts names, errors, summaries and paths before it cuts them, for the live frame and for the stored item.
  A live list keeps its texts whole. They are redacted again and cut when the list leaves the host, since a secret can
  be registered while the list waits.
- Work known only from its started item stays live, and keeps the engine alive, when its turn completes without it. A turn
  that was interrupted or failed drops such work: an abandoned call may never report an end and would hold the engine.
- Work whose task id is longer than 256 UTF-16 units is not shown, because no stop could name it.
- The end of a later run leaves the running rows of work that outlived its turn alone. They end with a stored item of
  their own, or the host stores one: when the session ends, when the subagent that started them ends, or when a reported
  end got no item within the grace. It has the status the engine reported, else interrupted. A subagent
  whose result still comes is stored again under its id, as drivers already do. Any other late item is dropped, as for a
  stream that the end of a run cut.
- A started item outside the running turn is shown only when it is a native subagent or a child of one that runs. Other
  late starts are still dropped, since nothing would end their row.
- A native stop is fenced on the run that started the work, which may have ended. `stopped` means the engine
  reported the end of the work. Work that only left the list, or that the host never heard of, answers `stopping`.
- The engine event takes one optional `detail` struct in place of eight fields, so a driver without them names one.
- The state of native work is in `crates/goat2-engine-api/src/native_work/`: the list, what of it holds the engine, the
  started rows, the send timing, and the stop of one task. The host core only redacts, stores and sends, and stays
  within its line ratchet.
- The end of a subagent also ends the subagents it started and left open, with their hold on the engine.
- A client drops its list at `thread_caught_up`, since the host sends none after it when nothing runs.
- Peers do not get the frame. An older viewing host would drop the whole thread stream on it.
- The Google disconnect purge clears a subagent's `workflow` and a continuation's `trigger` (found in this work).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/workflow-contracts-host-projection` | workflow contracts lane | contracts, engine seam, host, client core, FFI | see the pull request |

## Verification Proofs
The pull request lists commands and results for its head commit.

## Open Gaps
- The OpenCode 2 driver reports a subagent as running at `session.tool.input.started` and sends no end when the turn is
  interrupted before the call settles. The host then keeps the engine alive for it, as it did before this work, and now
  also lists it. The driver must report that end (`crates/goat2-engine-opencode/src/v2/session/settle.rs`).
- The TypeScript store keeps the last list while it is disconnected, until the next `thread_caught_up`.
- A live frame is redacted and handed to the thread's broadcast under the approval publication guard, as `item_started`
  is. A subscriber can still forward it just after a new value is registered. That holds for every live frame and needs a
  change to that shared rule.
- No driver fills `workflow`, `detail`, `trigger`, `stop_subagent` or `read_task_output` yet. The Claude engine lane
  owns that. Until it lands, subagents are live through the updates drivers already send, and a native stop answers
  `unsupported`.
- No client draws the frame yet. The TypeScript store keeps it as `ThreadView.liveWork`. iOS and Android have the records
  (`LiveWorkHandle`, `workflow_item_view_json`) and no screen.
- A thread shown from another machine gets no live work. Next step: the viewing host asks for the frame in its
  subscription, and only then the owning host sends it.
- ACP wraps its sessions (`crates/goat2-host-engines/src/engine/acp/session.rs`,
  `crates/goat2-engine-acp/src/engine/signin.rs`). An ACP driver that adds `stop_subagent` or `read_task_output` must
  forward them there.
- `thread_live_work` is sent uncompressed: it is not on the list of compressible frames in `goat2-host-ws`.
- `docs/structure/30_wire.md` does not name the frame. Its owner edits that file.
- In the Rust list rules (`goat2-client-wire`), only the card path reads a pending `workflow` as background work. A
  caller that passes the kind straight to the sort functions gets a row that is not held.
- The Pi, SDK and Codex redaction steps drop `detail` and `trigger`. Their drivers send none. One that starts to must
  redact them there.
