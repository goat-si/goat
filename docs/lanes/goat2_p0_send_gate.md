# Lane goat2_p0_send_gate: PRD P0-01.8 engine half (memory pause fenced at every provider send)

GOAT 1 #3973. The run-lifecycle lane (`goat2_p0_run_lifecycle_memory`, cc-01) closes the actor's windows: it checks
`memory_send_allowed` (policy generation, memory on, thread ceiling) right before `factory.start` and
`start_turn` / `start_continuation`. This lane closes the windows inside the engines, between those calls and the
real provider write (Codex queues `turn/start` and writes it from a spawned task; Claude, ACP and the SDK helpers
have their own queues).

## Design (coordinator-approved 2026-12-04)

- `goat2-engine-api`: `SendGate` (`acquire() -> Result<SendPermit, SendRefused>`), additive
  `EngineFactory::start_gated`, `EngineSession::start_turn_gated` / `start_continuation_gated` (default: ignore the
  gate, today's behaviour; methods instead of `SessionSpec` / `TurnSettings` fields so 150 struct literals in other
  lanes' crates do not change). A refusal is known to have sent nothing: `TurnStartResult::Declined` /
  `EngineError::NotAllowed` with `SEND_REFUSED_MEMORY_WITHDRAWN`; the engine never retries the write itself.
- `goat2-host-memory`: `send_fence` (tokio `RwLock`): a write that carries memory holds it shared across the write
  and its flush only; turning memory off holds it exclusively around storing the setting and moving the policy
  generation, bounded by `SEND_FENCE_PAUSE_BOUND` (5 s) so a stuck write cannot stop the change.
- `goat2-host-core`: `MemorySendGate` re-runs `memory_send_allowed` under the fence; the actor passes it whenever the
  session's instructions or the turn's input carry memory, and on a refusal sends again without the memory (nothing
  reached the provider, so this is not a resend).

- Fail-open guard (coordinator): `EngineFactory::send_gate_support` / `EngineSession::send_gate_support` (default
  false). The actor passes a gate only where it is true and keeps its own check for every engine;
  `production_engines_declare_their_send_gate_support` (`goat2-host-core` `core/actor.rs`) lists every production
  driver's value, and each per-engine slice flips its entry red-first.

## Memory off withdraws a live session's frozen memory (coordinator decision 2026-12-04)

Codex keeps a session's instructions (with `<goat_memory>`) in its own context and sends them with every
`turn/start` (additionalContext; `developer_instructions` stays empty), so "the live session keeps its frozen block"
would keep sending memory after the person turned it off. That rule is replaced (branch
`goat2_p0_send_gate_withdraw`, stacked on the contract slice):

- Each live session records the policy (generation, ceiling) its frozen block was built under (`Session::memory_policy`,
  carried through `Msg::Started`). `Actor::session_memory_withdrawn` is `memory_send_allowed` on that policy.
- Before a turn is dispatched (`on_permit`), a withdrawn session is stopped like a bot rotation and a fresh session
  starts, resuming the same conversation, with memory built afresh under the current policy (none when memory is off).
- A persisted frozen block is reused for a resumed session only when it was built under the current policy
  (`FrozenL1Context::policy`: the turn-off stamp, the thread's ceiling stamp, the effective ceiling);
  `load_resumed_session_memory_state` rejects any other (and older sidecars without it). The stamps are random and
  durable (`<data_dir>/memory_policy_stamps.json`): a turn-off replaces the global one, a thread's ceiling change
  that thread's one (so Read -> None -> Read and a late write by the old session never revive a block). Fail closed:
  a revocation removes the old record before anything else, a missing or unreadable record reads as fresh stamps,
  and when the old record cannot be removed the memory-off or ceiling change is refused. This holds when no session
  was live at the change (idle stop, crash, host restart, a failed replacement start).
- Every production path that sets the memory service's settings revokes first where it can turn memory off
  (the settings change under the send fence, the Dev import before it writes) and refuses when the revocation cannot
  be recorded; `every_memory_turn_off_path_revokes_first` (`goat2-host-core` `dev_import.rs`) lists them, so a new
  path fails until it is added with its revocation. The Dev import runs under the memory send fence like the
  settings change (it can run on a live host): refused, nothing imported, when an admitted memory write outlasts the
  bound.
- In the send window (`begin_run`, after `run.started`): the actor checks the turn's memory, then the session's (a
  change between the two is seen by the second), and for supporting engines passes a gate over every policy still in
  play (the turn's if its memory is still in, the session's always). A withdrawn session never takes the turn: the run ends unsent
  (`run.finished` failed, reason "memory was turned off: ..."), its inputs are declined in their send window (back to
  the front of the queue, no resend request), the session stops, and the inputs run on the fresh session. A refusal
  for the turn's own memory only (recall, brief notes) still resends without it on the same session.
- Steers carry no session memory in Codex, Claude and ACP (Codex `turn/steer` has no additionalContext; Claude and
  ACP write instructions once at start), so a running turn finishes on its session; the Codex adopting steer is part
  of `start_turn` and is covered by the Codex slice's gate. The SDK helper and Pi steers do reach the provider with
  the session's memory (OpenCode 1.x `system` with every prompt, Pi's system prompt with every model call) and go
  through the session's gate (sections below); a refused steer is `Declined` and the host queues it again as a
  followup.
- Policy generations are per thread (`MemoryService::policy_generation_for` = the host-wide turn-off counter plus that
  thread's ceiling version), so a child launch recording its own ceiling never restarts another thread's session or
  drops its recall.

## Engines still ungated (actor-side check only)

None since branch `goat2_p0_send_gate_opencode`. Every production driver declares `send_gate_support`
(`production_engines_declare_their_send_gate_support`): codex, claudeAgent, the ACP drivers, pi, omo, cursor, muse
and opencode. OpenCode was the last (coordinator decision 2026-12-04, review R1 of `goat2_p0_send_gate_sdk`): a
restarted OpenCode 2 session overwrites the server-side `goat` instructions entry only before its first prompt
(`apps/engine-helper/src/engines/opencode2/session.ts` `startTurn`), and work the OpenCode 2 server runs between a
memory pause and that restart can still read the old entry, so gating the helper's stdin alone did not fence it. The
host now withdraws that entry when memory goes off ("Withdrawing memory an engine keeps" below), and OpenCode flipped
to true together with it (`HelperFactory::send_gate_support` is true for every helper driver; pinned by
`every_helper_engine_declares_send_gate_support`).

## Withdrawing memory an engine keeps (branch `goat2_p0_send_gate_opencode`, coordinator-approved contract)

The send gate fences every write that carries memory; the restart before the next turn drops what the engine holds
in its own history. What neither covers is memory an engine keeps between the two in a place its provider or
server reads on its own: OpenCode 2's server-side `goat` instructions entry (the server's background work for the
session reads it), and the instructions OpenCode 1.x, Cursor and Muse hold for their next prompt (a racing steer or
turn start would carry them). No `goat2-contracts` change.

- Contract (`goat2-engine-api`): `EngineSession::withdraw_memory(&self, replacement: Option<Instructions>) ->
  Result<(), EngineError>`, default `Ok(())` (an engine that keeps no such copy). It replaces the session
  instructions the engine keeps outside its writes with `replacement`: the session's instructions recomposed
  without `<goat_memory>`; None means none. The registry agent wrapper (`OnLaunch`) forwards it.
- Helper protocol: request `session.withdraw_memory {instructions: {appendSystemPrompt, firstMessagePreamble} or
  null}`, answered `{}` or an error (`apps/engine-helper/PROTOCOL.md`; `EngineSession.withdrawMemory` in
  `engine.ts`, required for every engine). OpenCode 2 rewrites the `goat` entry with the replacement's
  `appendSystemPrompt` or `""` when there is none, bounded at 10 s (the session's injectable timer; `opencode2/goatEntry.ts`), after any
  entry write already in flight (writes of the entry go one at a time, in call order, so the replacement lands
  last), and later turns write the replacement. That order is the helper's: a write the helper abandoned (aborted at
  its bound, as a turn start's write can be) may still reach the server after a later one, so a withdrawal that
  follows an abandoned write waits 1 s (`GOAT_ENTRY_SETTLE_MS`) and writes the replacement again, all inside its 10 s
  bound (review R1 P2-2; best effort: a request held longer than that by the network can still land later). Every
  OpenCode 2 session also writes the entry when it starts or resumes (`""` without instructions; bounded 10 s, a
  failed write fails the start), so a fresh session overwrites what an earlier one left there (a host restart, a
  withdrawal that failed) before anything else (review R1 P2-1). OpenCode 1.x replaces the instructions it sends as `system` with
  every prompt and steer; Cursor and Muse replace the preamble they would prepend to the first prompt (nothing once
  the first prompt carried it), with no remote call. The SDK helper session sends the request through the JSONL
  writer as a plain record (no permit: memory is already off, the gate refuses), bounded at 10 s; any failure is
  `EngineError::Transport`.
- Host (`goat2-host-core` `core/memory_withdraw.rs`): the session start task also builds the memory-free
  instructions when `frozen_l1` is present (`compose_session_instructions` with `memory_block` None, as the
  refusal path does) and carries them through `Msg::Started` / `StartedPayload` into `Session`. After a
  memory-off or ceiling change has committed (the policy moved; after the settings change drops the send fence; the
  Dev import sends messages only while it holds the fence), `Host::withdraw_live_memory` sends
  `Msg::WithdrawMemory` to the actor of each thread with a live session (one thread for a ceiling change). An actor
  whose session is withdrawn (`session_memory_withdrawn()`) and not asked before calls `withdraw_memory` once per
  session on its own task, bounded by `MEMORY_WITHDRAW_BOUND` (10 s), so one slow helper never delays another and the
  actor keeps handling messages. The 10 s run from when the actor handles `Msg::WithdrawMemory` (or the stop below
  starts the call), not from the commit: the message waits behind whatever the actor is awaiting then. On an error or
  timeout it logs and sends itself `Msg::MemoryWithdrawalFailed`,
  which stops that session (and fails a run on it, as the memory limit does). A session that finishes starting
  across the change withdraws on its own after its first run begins. The session is still restarted before its next
  turn, as before. The memory-off command answers once the policy is stored and never waits for a withdrawal.
- Stop after withdrawal (review R1 P2-1): any stop of a session whose memory is withdrawn (`stop_session`: the
  restart before the next turn, a refused turn, idle, delete, a provider switch, ...) can reach the actor before
  `Msg::WithdrawMemory`, and the engine's shutdown would cancel a withdrawal still in flight (OpenCode 2 aborts its
  entry write with the session). So `stop_session` first starts the session's withdrawal if none was asked, or
  takes the one in flight, and awaits its verdict before it sends the shutdown; the call keeps its 10 s bound (the
  stop waits at most 1 s more, for a call task that never ran) and an error or timeout is counted failed while the
  stop goes on. A withdrawal that already ended (done or failed) is not run again. A failure that comes after the
  host itself sent the shutdown (only when that extra second ran out) is the stop's doing and is not counted.
- Committed paths: the settings change (`commands.rs`), the Dev import (`dev_import.rs`), and ceiling changes
  through `Host::set_thread_ceiling` (it wraps `MemoryService::set_thread_ceiling`). Pinned by
  `every_memory_turn_off_and_ceiling_path_withdraws_live_memory`: both turn-off paths call
  `withdraw_live_memory(None)`, and no production code but the wrapper calls `set_thread_ceiling` on the memory
  service (`memory.`, `memory().` or `MemoryService::`; no production caller exists today, so a new one fails the
  pin until it uses the wrapper).
- Visibility: `MemoryWithdrawals` counts live sessions whose withdrawal is pending (in flight) or failed (error or
  timeout; counted until that thread's next session replaces it, or the thread is deleted, since an engine copy
  outside this process, like an external OpenCode 2 server's entry, may hold the memory until that session rewrites
  it). `Host::memory_withdrawals()` reads it, and the `host.diagnostics` snapshot carries it as
  `memoryWithdrawals {pending, failed}` (`HostDiagnosticsSnapshot` in `goat2-host-diagnostics`, a serde struct
  outside `goat2-contracts`). `HostFrame::HostStatus` does not show it: that needs the contracts train.
- GOAT 1 (`916b5ccc1b2` `packages/provider-opencode/src/server/v2/adapter.ts:3287-3306`, re-read on this machine):
  `prepareMemory` writes the memory part to its own entry key at each turn start, rechecks the snapshot right after
  the remote write and clears it to "" only then (callers `:3359`, `:3400`); memory turned off between turns stays
  in that entry until the next turn start. GOAT 2 rewrites the entry when the change commits. The parity gap at the
  provider call (no recheck after the helper's own write inside `turn.start`) stays the tracked follow-up under
  "Limit".
- Tests: `apps/engine-helper/test/withdraw-memory.test.ts` (OpenCode 2 entry rewrite and clear, order after a write
  in flight, the 10 s bound, the entry written at start and resume, the replacement written again after an abandoned
  write lands late; OpenCode 1.x, Muse and Cursor over the helper protocol; malformed params and params that are not
  an object; `opencode-external-server.test.ts` checks the external server's entry is overwritten at start),
  `goat2-engine-sdk` `tests/helper_withdraw_memory.rs` (a plain record written while the session gate refuses, null
  for None, an engine error), `goat2-host-core` `core/memory_withdraw_tests.rs` (once per live session with
  memory, memory-free replacement, the command does not wait; a held withdrawal does not delay another and stops
  its session at a short test bound; an error counts as failed, stops the session and shows on the diagnostics
  snapshot; a ceiling change; a memory-off Dev import; a restart that reaches the actor before `Msg::WithdrawMemory`
  withdraws once before its shutdown; a restart waits for a withdrawal in flight before the shutdown).

Codex is gated (branch `goat2_p0_send_gate_codex_v2`): the transport's writer task takes the permit right before it
writes a gated frame (`Connection::request_value_gated`, the gate rides on the outbox frame), holds it across
`write_all` and `flush` only, and drops it before the next frame; a refused frame is never written (nor tapped) and
its call ends `CallError::SendRefused`, which the driver answers as `Declined { SEND_REFUSED_MEMORY_WITHDRAWN }`.
`start_turn_gated` gates the turn/start that carries GOAT's instructions as additionalContext and the adopting
turn/steer. `start_gated` ignores its gate: thread/start and thread/resume write no memory
(`developer_instructions` stays empty). Codex offers no continuations, so `start_continuation_gated` keeps the
default decline; ordinary steers carry no additionalContext and stay ungated.

Writer order (coordinator): gated requests wait for their permit one at a time, in their own order, while ungated
frames (an interrupt, an approval answer, the liveness probe) keep being written; a gated request whose call reached
its deadline while it waited is never written (its caller already answered Unknown). Invariant, written at each call
site: compaction (`thread/compact/start`), goal get/set/clear and ordinary `turn/steer` never carry GOAT's context,
which goes out only as turn/start additionalContext, under the gate. Codex keeps additionalContext it already received
in its thread history and goal continuations: memory sent before a pause stays there until the session restarts (the
host restarts a withdrawn session before its next turn).

Writer order invariants (coordinator fix forward, written beside `write_frames`): an ungated frame queued after a
gated request can be written before it; this is safe because no ungated frame targets a turn whose `turn/start` is
unanswered (an interrupt or an ordinary steer needs the turn id from that answer; an approval answer replies to a
request from a turn Codex already runs). A deadline that fires between the writer's still-waiting check and the write
leaves the frame written under its permit while the call answers Unknown, as for any request written just before its
deadline: the slot is kept `Late`, the answer arrives as `Inbound::LateResponse` and the engine stops a `turn/start`
it does not own (`on_late_turn_start`). A late adopting `turn/steer` has no such stop, and with all 1024 late slots
in use the answer is only a diagnostic.

Fix forward (Codex review R1 P2/P3): the Dev import holds the exclusive fence for the whole import (narrow it to the
revocation and settings write); engine tests for a stop during a gate wait and for a refused adopting steer with a
stop pending; a refusal after the call's deadline is reported as Unknown (safe side).

Claude is gated (branch `goat2_p0_send_gate_claude`). Where memory goes: the session's instructions (frozen
`<goat_memory>` and the first-message preamble) reach the CLI only as `appendSystemPrompt` in the stdin
`initialize` control request, at the first start and again at every `--resume` reopen (a runtime-mode, effort or
thinking change inside `start_turn`; the only two spawn sites). argv carries none of them: its
`--append-system-prompt` exists only for the interactive terminal resume and holds the person's own launch
arguments. A turn's memory (recall, brief notes) goes only in its user frame.

- `start_gated` keeps the gate in the session. Each spawn takes a permit right before `ChildProcess::spawn` and drops
  it right after (a start refused there spawns nothing: `NotAllowed(SEND_REFUSED_MEMORY_WITHDRAWN)`); the
  `initialize` goes through the writer task under its own permit, held across the write and flush only. A refusal at
  the initialize writes nothing and ends the new CLI (a start: `NotAllowed`; a reopen: the session exits and the turn
  is `Declined(SEND_REFUSED)`).
- A reopen checks the session gate before it touches the old CLI: refused, no CLI starts or stops and the turn is
  `Declined(SEND_REFUSED)`, so the host restarts the session without memory. Reopens happen only inside a turn start,
  so a turn always waits for that answer.
- `start_turn_gated` passes its gate to the writer task with the user frame (the Codex shape): gated lines wait for
  their permit one at a time while ungated lines (the driver's answers to Claude's control requests, keep-alives,
  control withdrawals, interrupts, approval answers, steers) keep being written; a permitted line whose caller stopped
  waiting is not written; a refused one is never written and the turn is `Declined(SEND_REFUSED)` with no retry.
  A stop or reopen while a gated line waits for its permit ends the writer at once: the line is never written, the
  turn is `Declined` (Claude is not running) and the old CLI reads EOF without waiting for the permit. An
  ungated line may pass a waiting gated one because none refers to an unwritten turn: the host calls turn start,
  steer, interrupt and answer one at a time, and `stop_gate` keeps an interrupt or a configuration change out of a
  turn start.
- Steers stay ungated: the host appends recall only to a turn start's input and never to a steer (`steer_now`).
  `start_continuation_gated` ignores its gate: a Claude continuation writes nothing (it replays a wake turn Claude
  already runs), and the host appends no recall to one.
- A wake folded into a turn start is withdrawn (`ContinuationWithdrawn`) and replayed into the turn (after
  `TurnStarted`) before its user frame is written. So a gated turn that finds a wake pending asks its gate once
  first and drops that permit (review R1 P2): refused, the turn is `Declined(SEND_REFUSED)` with nothing announced
  and the wake still held and offered. Known edge left (as already for a write that finds Claude not running): a
  pause between that check and the frame's own permit drops the turn after its announcement, and the wake is not
  offered again.
- A gated write stuck in `write_all` (a CLI that stops reading its stdin) keeps its permit, so it holds the host's
  send fence until that write ends or the child exits; a memory-off or ceiling change waits for it up to
  `SEND_FENCE_PAUSE_BOUND` (5 s) and is then refused (`SendFenceBusy`, nothing changed) until that child exits.
  The same holds for the Codex writer, the ACP writer and the JSONL writer of the SDK helper and Pi (a gated
  `initialize`, `turn.start` or `turn.steer`, a Pi prompt). A stop of a helper or Pi session does not wait for
  such a write: `close_input` waits for the writer at most `CLOSE_INPUT_BOUND` (2 s), then the stop goes on to
  the kill, which ends the write and drops its permit. GOAT 1 recalls a steer Claude has not read yet
  (`ClaudeAdapterV2.ts:10047-10056`, cited from the review, not re-read on this machine); porting that recall would
  re-send steer text, so steers would then need the gate as well.

ACP is gated (branch `goat2_p0_send_gate_acp`; one implementation, `goat2-engine-acp`, serves antigravity, grok,
fx and every acpRegistry agent; a registry agent's `RegistryAgentEngine` and its `OnLaunch` session in
`goat2-host-engines` forward the gates). Where memory goes: the session's instructions reach the agent in
`session/new`, `session/load` or `session/resume` (the ACP system prompt when the agent advertises it, or the
flavor's session meta: Antigravity `systemPrompt.append`), otherwise as a preamble in front of the first
`session/prompt`; a turn's memory only in its `session/prompt`. Launch arguments and environment carry none.

- The `agent-client-protocol` connection serializes each message and hands it to our line sink in send order. A
  gated request is registered by its JSON-RPC id (`prepare_request`) before it is published, so the gate rides
  with that frame; one writer task owns stdin (`crate::send_gate`): gated lines wait for their permit one at a
  time while ungated lines (answers to the agent's requests, `session/cancel`, mode and model writes) keep going;
  the permit is taken right before the write and dropped after its flush; a refused line, or one whose caller
  stopped waiting (its deadline passed, or it was dropped), is never written, and the library's
  `$/cancel_request` for such an id is dropped too (the agent never saw it).
- `start_gated`: a start the gate already refuses starts no agent (`NotAllowed(SEND_REFUSED)`); the setup request
  that carries the instructions is gated, each retry too (after sign-in, the stale-resume fallback to
  `session/new`); a refusal there stops the agent and is `NotAllowed(SEND_REFUSED)`, never retried by the
  flavor's transient open retries and never turned into a pending sign-in. The session keeps the gate for a
  first prompt that carries the preamble, and a start pending sign-in keeps it for its later start.
- `start_turn_gated`: the `session/prompt` goes through the turn's gate, or the session's own gate when it carries
  the preamble and the turn has none. A gated turn answers once its prompt is written: refused, it is
  `Declined(SEND_REFUSED)` with nothing written, the preamble stays for the next prompt, no retry; a stop while
  it waits declines it without waiting for the permit (the writer ends with the connection and closes stdin).
- Order: an ungated line may pass a waiting gated one because none refers to it; a turn's id is handed out only
  once its prompt is written, and session setup sends nothing else while it waits.
- Steers stay ungated: an ACP steer is a `session/prompt` without the preamble, and the host appends recall only
  to a turn start's input. `start_continuation_gated` ignores its gate: an ACP continuation replays a wake the
  agent already ran and writes nothing. No flavor writes to the agent outside this sink (Antigravity's
  background-command handling only reads the agent's updates and its transcript files).

ACP review R1 fix-forward (branch `goat2_p0_send_gate_sdk`):

- The writer forgets a gated id as unwritten right before it writes the line (`GatedRequests::writing`), so a caller
  whose deadline passes mid-write keeps its `$/cancel_request` (the agent may read the request from its first byte).
  Fix forward of the SDK review R1 (P3): it does so as soon as the permit is granted, before it checks that the
  caller still waits, so a cancel that arrives between that check and the write is not dropped for a line that is
  then written. A cancel for a line skipped by that check now goes out for an id the agent never saw (harmless).
- An answer that fails before the writer's verdict (`failed_before_verdict`) is `Unknown` unless the writer refused
  the prompt or ended without writing it: with no verdict yet the writer may be mid-write, and a write that failed
  part way may have reached the agent.
- The actor rechecks `session_memory_withdrawn()` on the result of the ungated resend that follows a refusal for the
  turn's own memory: an engine passes such a turn through the session's own gate (ACP's first prompt with the
  preamble, the SDK helper's and Pi's turn starts), and a refusal there goes to the withdraw arm (fresh session,
  inputs back to the queue), never the declined-resend hold.
- tokio's `RwLock` hands a read permit to a queued waiter as soon as the lock frees, so a gated line whose permit was
  granted while the writer drained plain lines held the send fence across those writes. Both the ACP writer and the
  JSONL writer (helper, Pi) now poll the acquiring branch first: a granted permit is used for its own line at once.
- Known edge left (Claude): a wake that lands between a gated turn's `wake_pending` read and its take is folded into
  the turn without the turn's first gate check; a pause before the frame's own permit then drops the turn after the
  wake was withdrawn, and the wake is not offered again (the same edge as the one written in the Claude section).
- GOAT's memory tools reached by the agent (MCP over ACP, the HTTP MCP server) are checked by the MCP server when the
  tool is called, not by this send gate: a tool result is an answer to the agent's own call, written after the
  pause like any other tool result only if the server allows it then.

The SDK helper (cursor and muse, and opencode since branch `goat2_p0_send_gate_opencode`; omo goes through Pi)
is gated (branch `goat2_p0_send_gate_sdk`). Where memory
goes: the session's instructions reach the helper only in the `initialize` request on stdin (`helper.rs`
`initialize_params`; launch arguments and environment carry none); a turn's memory only in its `turn.start`
inputs. The helper keeps the instructions and hands them to the provider with turn starts (audit of
`apps/engine-helper/src/engines/*` below), so a turn start carries the session's memory to the provider too.

- One writer task owns the child's stdin (`jsonl.rs` `write_records`, shared with Pi): plain records are written
  in order and acked; a gated record (`Connection::call_gated`) waits for its permit, one at a time, while plain
  records keep going; the permit is taken right before the write and dropped after its flush. A refused record is
  never written (`CallError::SendRefused`). A record whose caller stopped waiting (deadline, dropped call, the
  engine's output ended) is never written: caller and writer settle that with one compare-and-swap (waiting ->
  abandoned / waiting -> writing), so the answer is exact: `NotSent` (Declined) when it was never written, Unknown
  once its write began. A write, once begun, always finishes in the task (no half record on stdin when a caller
  goes away). A caller that takes its permit itself (Pi) hands it to the writer with the record
  (`Connection::send_with_permit`); the writer drops it after that record's write and flush, also when the caller
  goes away first.
- `start_gated`: a gate that already refuses starts no helper (`NotAllowed(SEND_REFUSED)`, the permit of that
  check is dropped before the spawn); `initialize` goes out gated; refused there, the helper is stopped and the start
  is `NotAllowed(SEND_REFUSED)`, never retried. The session keeps the gate.
- `start_turn_gated`: `turn.start` goes out under the turn's gate or, without one, the session's own (the ungated
  resend above included). Refused or never written: `Declined` with nothing written, no retry; a stop while it waits
  (`close_input` ends the writer) declines it without waiting for the permit.
- `turn.steer` goes out under the session's gate (review R1 P2-1): OpenCode 1.x sends `system: appendSystemPrompt`
  with every `promptAsync`, steers included (`opencode/session.ts:636`, steer path `:761-772`), and a steer the
  helper accepts after the agent went idle, before the driver settled the turn, starts a new memory-bearing
  provider call. Refused or never written: `SteerResult::Declined` with nothing written; the host queues the input
  again as a followup, and the withdraw/restart path takes the next turn. `turn.continue` ignores its gate: Muse
  and both OpenCode generations replay a wake
  they already ran (no prompt, no instructions; OpenCode 1.x accepts only its "OpenCode background work" input),
  Cursor offers none.

Pi and OmO are gated (same branch). Where memory goes: the session's instructions reach Pi only as
`--append-system-prompt` in its launch arguments (`pi/session.rs` start; the only spawn of a session, no respawn or
restart inside one), the first-message preamble in front of the first prompt; a turn's memory only in its prompt.
Pi sends its system prompt with every model call, so every turn start carries the session's memory.

- `start_gated`: a permit is taken right before `ChildProcess::spawn` and dropped right after; refused, nothing is
  spawned and the start is `NotAllowed(SEND_REFUSED)`. OmO's `/computer off` and the `get_state` after the spawn
  carry no memory.
- `start_turn_gated`: the prompt that starts a turn (a `/compact` too) goes out under the turn's gate or, without
  one, the session's own. The permit is taken after the command lock, the configuration and the idle barrier, and
  never held while waiting for the state lock (the pump holds it up to 2 s around a stats call when a turn settles:
  a busy lock drops the permit, waits and asks again); it is held across the prompt's state change and its write.
  Refused: `Declined(SEND_REFUSED)` with nothing written or changed (a held wake stays held and offered, the preamble
  stays for the next prompt), no retry. A stop while it waits (`close_input`) declines it; the pump (dialog answers,
  probes) and `answer_request` keep writing while it waits.
- A steer is a `prompt` with streamingBehavior `steer`, so it carries the system prompt to every model call it
  starts (review R1 P2-1): it goes out under the session's gate, the permit taken like a turn start's (never while
  waiting for the state lock). Refused (or Pi gone while it waits): `SteerResult::Declined` with nothing written or
  recorded. Both the turn start and the steer hand their permit to the JSONL writer with the record
  (`send_with_permit`), which holds it across the write and flush only. A continuation writes nothing to Pi.

## Limit

For engines that hand the write to a child process (the Cursor/OpenCode/Muse helper, the Claude and Pi CLIs) the
fence covers the host-to-child handoff (stdin record, launch arguments), not the child's own network send to the
provider. A child that buffers a prompt it already received may still send it after a pause.

GOAT 1 parity gap (tracked follow-up: a helper-to-host `canDeliverMemory` check). GOAT 1 rechecks at the real
provider call inside its adapter: Cursor `packages/provider-cursor/src/server/adapter.ts:1285-1303`, OpenCode 1.x
`packages/provider-opencode/src/server/adapter.ts:2714`, OpenCode 2 `packages/provider-opencode/src/server/v2/adapter.ts:3287-3307`
(cited from the review R1, not re-read on this machine). GOAT 2 fences the stdin handoff to the helper, so a pause
that lands after the helper read a `turn.start` or `turn.steer` and before it calls the provider does not stop
that call. Closing it needs the helper to ask the host right before each provider call that carries memory (a
protocol change, its own slice).

Audit of the helper engines (`apps/engine-helper/src/engines/*`, 2026-12-04): none sends memory to the provider on
its own; each sends the instructions it got in `initialize` only while handling a `turn.start` (or a steer into a
running turn), so gating `turn.start` with the session's gate fences them:

- Cursor (`cursor/index.ts:228-232,269,322`) and Muse (`muse/index.ts:209-213,500-520`): `appendSystemPrompt` (and
  on a new session `firstMessagePreamble`) are prepended to the first accepted turn's prompt, then cleared.
- OpenCode 1.x (`opencode/session.ts:628-636`): `appendSystemPrompt` goes as `system` with every `promptAsync`,
  steers included; the preamble with the first prompt.
- OpenCode 2 (`opencode2/session.ts:823-826`): `appendSystemPrompt` is written to the server session's
  `instructions` entry `goat` before every turn, the preamble with the first prompt. That entry is server state:
  like Codex's thread history it stays on the OpenCode server after a pause (background work the server runs for the
  session uses it) until the restarted session's next turn overwrites it with instructions built without memory.
  GOAT 1 writes the memory part to its own entry, rechecks after the remote write and clears it when paused
  (`packages/provider-opencode/src/server/v2/adapter.ts:3287-3306`); GOAT 2 has no host recheck after the helper's
  remote write, so a pause landing between the `turn.start` handoff and that write still lets this turn's write
  through (the limit above); closing that needs a helper-to-host recheck (protocol change). Since branch
  `goat2_p0_send_gate_opencode` the host rewrites the entry without memory as soon as a memory-off or ceiling change
  commits (`session.withdraw_memory`, before any stop of that session), so the server no longer reads it until the
  restart, and every OpenCode 2 session writes the entry when it starts or resumes (review R1 P2-1).

## Slices

| Slice | Branch | Scope | Desk |
|---|---|---|---|
| Contract + fence + host wiring | `goat2_p0_send_gate` | engine-api, host-memory, host-engines fake, host-core actor/commands | A |
| Memory withdrawal | `goat2_p0_send_gate_withdraw` | host-core actor, host-memory stamps | A |
| Turn-off paths | `goat2_p0_send_gate_revoke_paths` | host-core dev import, commands | A |
| Codex | `goat2_p0_send_gate_codex_v2` | `turn/start` transport writer, adopting steer, actor listing | A |
| Claude | `goat2_p0_send_gate_claude` | stdin writer, `initialize` and spawn | B |
| ACP | `goat2_p0_send_gate_acp` | stdin writer task: `session/prompt`, `session/new` / `load` / `resume`; registry wrapper | B |
| SDK helper | `goat2_p0_send_gate_sdk` | `jsonl.rs` writer task, gated `initialize` and `turn.start`; ACP review R1 fix-forward | B |
| Pi | `goat2_p0_send_gate_sdk` | spawn and the prompt that starts a turn | B |
| Memory withdrawal, OpenCode gated | `goat2_p0_send_gate_opencode` | engine-api `withdraw_memory`, helper `session.withdraw_memory`, host-core withdrawal and count, diagnostics field | A |
