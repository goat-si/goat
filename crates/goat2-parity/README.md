# GOAT 2 parity wire format

A process target is invoked as `<runner> --scenario DIR --out FILE`. Exit 0 means
FILE contains a valid observed trace, including non-success outcomes. A nonzero exit,
a missing file, or invalid output is a target error; retain stderr in the report.

The input alias is the `input` of its Send step. Child-originated inputs are
`<child>#<n>` in child.reported order. Runs are `r1` through `rN` per thread in
first run.started order, wakes are `w1` through `wN` per parent in child.reported
order, and calls use the Mcp step's `call`. An unmappable id is an error naming
that id. Global sequence numbers describe observation order across threads.

Multi-thread and MCP scenarios: a call to a path that puts a message into a thread
(`task.create`, `thread.send`) names that input after the call id. Child threads
bind to the declared threads whose `parent` is the creating thread, in creation
order. Mcp `args` may use `$thread:<alias>` for a thread id and
`$result:<call>.<field>` for a field of an earlier call's result. A run-status
wait for `running` is satisfied once the run's own engine turn runs. Tool results
are ordered after every stored event at or below the highest sequence read when
the call returned (events committed in between may precede them).

Threads, side chats and requests (format additions of 2026-11-29): a `start` step starts a declared
thread with its declared `kind`, an optional `sideChatOf` alias and an optional first message (`text` with its
`input` alias); `model` and `runtimeMode` default to the recording's model and full access, and a side chat sends
neither, so the host copies its main thread's. A thread without `stream` never runs an engine turn (a scenario may
have no streams at all). A thread declared `"absent": true` names no thread: the runner hands the host an id it
never created (a side chat of a missing main thread), and no step may target it. `archive {thread, archived}`
archives or unarchives. `resolve {thread, request, outcome}` answers the thread's request `q<n>` (requests are
`q1`, `q2`, ... per thread in open order) once it has opened. Trace kinds for them: `thread.created {threadKind,
sideChatOf?, parent?, model?, runtimeMode?, provider?, cwd?}` (`cwd` is the run's workspace written `<workspace>`,
so a committed expectation never holds a machine path), `thread.archived {archived, stamp?}` (stamps are `a1`, `a2`, ... per
distinct archive time in observation order across threads, so threads archived together share one),
`command.refused {command, code}` (a refused start, archive or resolve, by step id and the host's stable reason;
a refused send stays `input.refused`), `request.opened {request, requestKind}`, `request.resolved {request,
outcome}` and `needs.count {asks, resends}` (each change of the thread's needs-you counts).

Host restarts and settle state (format additions of 2026-11-29, `docs/parity/thread-actions.md`
auto_settle_at_host_start): `restart_host` takes `stop` (`crash`, the default, or `clean`), `pauseMs` (wall-clock
time with no host running, at most 60000) and `autoSettleAfterSecs` (the restarted host's auto-settle quiet time: a
positive whole number of seconds or `"off"`). Only the GOAT 2 runner applies them: the loader refuses them on a
scenario whose v1 target is supported, and the v1 runner throws on them. Trace kind `thread.state {settled, override,
settledAt?}`: one per log line that changes `settledOverride` or `settledAt` (folded, so each event is the state after
the change). `settled` means the thread has a `settledAt`; `override` is `settled`, `active` or `none`; `settledAt`
is `lastActivity` when it equals the thread's latest user input accepted, run started or run finished time in its
log (the start of its quiet time), else `beforeHostStart` or `sinceHostStart` against the runner's wall-clock start of
the host that wrote the line (`unknown` when there is none; never in an expectation). There is no end-of-run
snapshot: a scenario proves a thread stays unsettled by listing `thread.state` as exhaustive and expecting none.

Terminal frames (format additions of 2026-11-29, `docs/parity/terminal.md` terminal_frame_bounds): `terminal_input
{thread, terminal, data, repeat?}`, `terminal_resize {thread, terminal, cols, rows}`, `terminal_subscribe {thread,
terminal, cols, rows}` and `terminal_open {thread, cols, rows, cwd?}` each send one terminal frame. `terminal` is a core
id (`t1`) the run never opened, so a frame that passes the frame checks is refused for its unknown terminal and nothing
reaches a terminal core. `data` is sent `repeat` times over (at most 1 Mi UTF-16 units in all); an open's `cwd` is a
relative path under the run's workspace that no runner creates (absent: the thread's folder); `malformed` replaces
wire fields (`data`, `cols`, `rows`) with a value their type cannot hold (no string for `data`; no number, or a
fraction, for a size). The step's thread is started by an earlier step, and a scenario with terminal steps has no
streams and no steps other than starts. Each reply is `terminal.refused {step, code, terminal?}` on the step's thread,
with `code` one of `input_empty`, `input_too_long`, `grid_out_of_range`, `bad_frame`, `unknown_terminal`,
`cwd_not_found`, or `other` for a reply the runner cannot name (never in an expectation). `terminal` is the terminal
the refusal names: the GOAT 2 runner reads it from the error frame (`t1: ...`), the v1 driver from the call the failure
answers. Open refusals name none, and GOAT 2's `bad_frame` names none (it never repeats a frame it could not read), so
expectations leave it out there. The GOAT 2 runner names replies by the host's own texts (terminal/ws.rs
`input_problem` and `grid_problem`, `TerminalError::NotAttached`, `check_cwd`, ws/frames.rs `bad_frame_message`). A frame
the host does not answer within 10 s records nothing, so the comparison misses its refusal; a second answer within
300 ms is a second refusal.

The v1 runner sends a scenario with terminal steps to its terminal driver
(`v1-runner/ParityTerminalScenarios.integration.test.ts`). Each payload is decoded with the schema of the v1 RPC that
carries it (`terminal.write`, `terminal.resize`, `terminal.attach`, `terminal.open`); a payload that decodes goes to
v1's `TerminalManager`, built by its testkit with a fake PTY: write, resize with no attached viewer, and open without
`ThreadWorkspaceService.prepareTerminal` (the manager checks the folder first). Decode issues are named by field and
check, `TerminalSessionLookupError` is `unknown_terminal` and `TerminalCwdNotFoundError` `cwd_not_found`
(`v1-runner/traceFromV1Terminal.ts`). A manager refusal names the terminal in v1's own error (`terminalId`); a decode
refusal, whose error names none, names the terminal of the call it answers. A start step only names the thread (v1's
terminal manager takes any thread id), an open uses the step id as v1's terminal id and the run's folder as its default
`cwd`, and an accepted subscribe fails the run: attaching is past the frame checks.

The v1 runner sends a scenario without streams to its thread driver
(`v1-runner/ParityThreadScenarios.integration.test.ts`): `start` becomes v1's `thread.create` (a side chat as v1's
side chat tab sends it, copying the main thread's model selection, runtime mode, branch and worktree path; a side
chat of an absent thread copies the first started thread) and `archive` becomes `thread.archive`/`thread.unarchive`, all
through the server side of v1's client command path (stamped and passed to `ThreadMessageIntake.dispatchCommand`; the
RPC schema decode and the startup queue are not driven). v1 writes only `thread.created`, `thread.archived` and
`thread.unarchived` for these steps; any other stored v1 event on a declared thread (absent ones included) makes the
trace incomplete, and a gap in v1's stored event sequence (an event on a thread the scenario does not declare) fails the
run; a thread created after the last declared event is not seen. A refused v1 command is
`command.refused`: v1 has no stable reason codes, so "Thread ... is already archived." is `already_archived`, "Thread ...
is not archived." is `not_archived` and any other refusal keeps v1's error tag as `code`.
`targets.v1.unsupportedSteps` maps a step id to the reason v1 cannot express it. Only worker and bot starts may be listed,
only in a scenario without streams (the replay and MCP drivers never read it), and the v1 expectation may not hold a
refusal of one; the v1 runner skips those steps and `run` ends the scenario's line with `(v1 skips: <steps>)`. No other
target reads it.

Each scenario's provenance cites its pinned v1 transcript and the fixture input
or integration test it mirrors. Stored transcript hashes are checked, and the
source hash is checked against `GOAT_V1_ROOT` when set. Update schemas with
`GOAT2_PARITY_BLESS=1 cargo test -p goat2-parity --test wire` and review their diff.

ACP streams (format addition of 2026-12-10, `src/fake_acp.rs`; every `engine` value is listed under
[Provider variants](#provider-variants-2026-12-12)): an ACP transcript uses the same records with GOAT 1's
ACP logical frames
(`{"kind": "request"|"notification"|"response", "method", "params"?, "result"?, "error"?}`, as
`apps/server/scripts/acp-replay-agent.ts` at `916b5ccc1b2` replays them): entries replay
strictly in order, `"<any>"` matches any value and `<any>` inside a string any text, and each
`runtime_exit` ends the session one agent process serves. `textContains`/`textExcludes` on an
`expect_outbound` name strings GOAT's frame must or must not carry in its text (codex recordings refuse
them). The GOAT 2 runner starts the host with the flavor's program variable (`GOAT2_FX_BIN` for fx) pointing at
`goat2-parity-fake-acp`, which answers that agent's probes itself, replays the session and holds the
`session/prompt` response (the turn end) until the scenario waits for the run to end; `GOAT2_ACP_MCP_BRIDGE`
names a bridge path the agent never runs. With `GOAT2_PARITY_KEEP_DIR` the run folder keeps `acp/frames-<n>.jsonl`, every frame GOAT sent
(bearer tokens shown as `Bearer ***`), for writing or fixing a transcript. Until a person records a
session with a signed-in CLI, an ACP transcript may be written by hand: `provenance.authored {date,
follows, reason}` with `source` naming the transcript itself and `sourceSha256` equal to `sha256`; no v1
target may be supported on such a scenario. ACP registry agents are not driven yet.

Scenario example:

```json
{
  "v": 1, "name": "example", "summary": "A single turn",
  "spec": ["docs/parity/example.md#r1"],
  "v1Refs": ["apps/server/example.ts:1"],
  "streams": {"main": {"engine": "codex", "transcript": "transcripts/example.ndjson", "provenance": {"source": "apps/server/example.ndjson", "commit": "pinned", "sourceSha256": "abc", "sha256": "abc"}}},
  "threads": {"main": {"kind": "user", "stream": "main"}},
  "steps": [{"do": "send", "id": "s1", "thread": "main", "input": "i1", "text": "Hello", "mode": "start"}],
  "expect": {"complete": true, "exhaustive": ["input.accepted"], "threads": {"main": [{"id": "e1", "kind": "input.accepted", "thread": "main", "input": "i1", "from": "user", "mode": "start", "text": "Hello"}]}, "happensBefore": []},
  "targets": {"v1": {"status": "pending", "reason": "driver pending"}}
}
```

Observed trace example:

```json
{
  "v": 1, "target": "v1", "scenario": "example",
  "outcome": {"outcome": "ok"},
  "events": [{"seq": 1, "kind": "input.accepted", "thread": "main", "input": "i1", "from": "user", "mode": "start", "text": "Hello"}],
  "streams": {"main": {"consumedAll": true, "outboundChecked": 1, "outboundMismatches": []}},
  "incomplete": false
}
```

GOAT 2 log mapping (`src/goat2_map.rs`) handles every `LogEvent` variant. Input acceptance,
input changes, accepted steer delivery, run start/finish, child start/report, thread creation, the archive and settle
fields of a thread change and request open/resolve produce trace events. A provider switch, goal update, session clear or
branch switch has no trace event yet and fails the mapping; the other variants produce nothing. An unknown log type marks the
trace incomplete. The harness registers request and child aliases and binds each
child input to its observed report with `AliasMap::bind_child_input`; absent
correlation is an error. GOAT 2 logs do not prove enqueue, queued wake or
cancelled wake, so the mapper never emits those transitions.

## GOAT 2 target

The real-host tests in `tests/goat2_runner.rs` use the `goat2-host` binary next to the runner: run
`cargo build -p goat2-host --bins` before `cargo test -p goat2-parity` so they test the current host
(`cargo test --workspace` builds it). A missing binary fails them; `GOAT2_PARITY_ALLOW_SKIP=1` skips them instead.

`cargo run -p goat2-parity -- run --target goat2` runs `goat2-parity-goat2-runner` per scenario. It starts a
real `goat2-host` (`GOAT2_HOST_BIN`, default next to the runner) on a temporary data dir with
`GOAT2_ENGINE=codex` and `GOAT2_CODEX_BIN` pointing at `goat2-parity-fake-codex`, drives the steps over the
host WebSocket (start_thread, send_input, queue commands, stop), reads the thread log (the lines before the
replayed checkpoint through read_page) and maps it with `AliasMap`. The fake replays the scenario's v1
recording method by method (GOAT 2 frames differ from v1's): each process claims one native thread, answers
each request from the next recorded exchange of that method, skips v1 setup reads, never skips a thread or
turn request, compares turn/start and turn/steer text and the model of thread/start, thread/resume and turn/start (not
approvalPolicy: the fixtures predate v1's current full-access mapping, which GOAT 2 follows), and reports per claim in `GOAT2_PARITY_FAKE_DIR`.
GOAT 2 logs a thread's first input as steer; a requested start observed as steer with no active run maps to
start. restart_host stops the host (kills it; with `stop: clean` it closes the host's stdin and the host must exit by
itself, successfully, within 10 s), waits `pauseMs`, and starts it again on the same data dir with
`GOAT2_AUTO_SETTLE_AFTER_SECS` from `autoSettleAfterSecs` (removed from the host's environment when absent, so its
7-day default applies); before the next step it waits for the cards and every thread's subscription to catch up and
for 800 ms of quiet, so the start sweep's writes land first. The thread's new fake process claims
the recording's next session (claims are per thread started or resumed, in recorded order). Each turn/completed
is held until the runner reaches a wait for a run to end (GOAT2_PARITY_FAKE_HOLD), so commands meant for a
running turn reach it while it runs. The host's reply to a recorded server request (an approval decision) must be
the next recorded reply with that id and the recorded result; the frames recorded after it (the rest of the
turn) follow it. Scenarios may have several threads but one recording, and no MCP steps so far; others report
unsupported.

Every thread the runner starts is subscribed, and a card subscription supplies the needs-you counts and the order
across threads: each log line is placed at the first card change (`cardSeq`) that folded it, each thread keeping
its own log order. A card for a thread the scenario does not name (other than the threads the host had before the
first step, such as the GOAT bot's home thread) is an error, so a refused start that still created a thread
fails. The runner subscribes to cards only once `/health` reports the first host's startup recovery as
`operational`: the server answers before that recovery ends, and the recovery is what creates the GOAT bot's home
thread. Every host gets its own terminal core settings (`HC_SOCKET`, `HC_SESSION`, `XDG_STATE_HOME` in the run's
folder), so nothing reaches this machine's `hc`. `GOAT2_HC_BIN` names a sentinel script in the run's folder that records
each run and exits 1; with no core on the socket the host runs it for any core call, and since no step opens a terminal
a recorded run fails the scenario, naming the step the host was last sent.
`GOAT2_PARITY_KEEP_DIR=1` keeps the run's folder (data dir, `host.stderr`, fake reports) and prints its path.
The stream counts as consumed only when every session the recording opens (each thread/start or
thread/resume, per runtime_exit segment) has a report with all its thread and turn requests consumed.
REQUIRED.json gates the v1 target only; an unfiltered goat2 run fails when no scenario passes.

## Part 1 demo

`scripts/part1-demo.sh --v1-root <v1 export>` builds `goat2-host` and the parity binaries, then runs the
seven Part 1 done criteria (PRD part1/index.md "완료 조건") headless against the real `goat2-host` with the fake
codex replaying v1 recordings, and writes `docs/part1-demo/RESULT.md` plus `evidence/c<N>.json`. `--only N` runs one
criterion for diagnosis (no RESULT.md) and `--keep-work` keeps the data dirs. `--work BASE` puts the run's new work
directory under BASE (default: `~/.cache/goat2/scratch/goat2_parity/part1-demo`); only that new directory is removed, and
work directories an earlier run of the demo left there are removed at the start. Criterion 2 runs the host with
`GOAT2_MAX_RUNS=2`. Criterion 7's GOAT 1 side replays the same recording through `v1-runner/run-v1.sh` with
`GOAT2_PARITY_MEASURE_BYTES` / `GOAT2_PARITY_MEASURE_SENDS` (file database, WAL checkpointed before measuring). The
fake codex reads two demo-only transcript records: `goat_mcp_call {name, arguments}` (it calls the host's MCP endpoint
with the URL and bearer from thread/start) and `hostTextContains: [..]` on an `expect_outbound` (the host wrote the
text: it must contain each string, and the report's `hostTexts` keeps what was sent).


## mesh-30 fake host (PRD perf.md #14)

`goat2-parity-mesh-host` is a fake goat2 host for lane F's renderer gate: 30 synthetic machines, 10,000 cards
spread over 30 projects (one project per machine, which each card's `machine` also names), one
epoch, and 5% of the cards changing every `--churn-every-ms` (default 1000), batched host-side into one push per
`--batch-ms` window (default 16, allowed 16-50). It speaks the real WebSocket protocol: the token check, and every
frame a goat2-contracts `HostFrame` serialized with serde (tests round-trip them through goat2-contracts).
`subscribe_cards` with a cursor of the current epoch resumes without `cards_reset`; `cards_reset` comes only
after a real epoch change. A send-queue overflow (the cap, a lagging subscription, or `POST /overflow`) keeps the
socket: the subscription's queue is dropped and it is caught up in place from its last delivered cursor in one push,
with no `cards_reset` (PRD perf.md #6, owner 2026-11-29). Thread subscriptions, other feeds and commands are
refused with `not_available`, and
every `subscribe_*` and `unsubscribe` is counted per phase; no engine runs. It prints one ready line,
`{"wsUrl","token","controlUrl","ready":true,...}`, once every card is loaded
and churn has started, and serves `GET /ready`, `GET /metrics`, `GET|POST /phase`, `POST /drop`,
`/overflow`, `/epoch` and `/churn` on 127.0.0.1.

**It exists only to measure the renderer.** Its batching, cursor and epoch logic model the PRD's invariants; they
are not the specification of goat2-host and must not become it.

`scripts/mesh-30.sh --out DIR` is the one command and the CI hook: it builds the binary, starts the host, runs lane
F's Playwright spec (`apps/web/e2e/mesh-30.spec.ts`; the script fails with "mesh-30 spec missing" while it is
absent) under a timeout (`MESH30_TIMEOUT_SECS`, default 900; the whole browser tree is stopped with
`goat2-parity-mesh-host kill-tree`), samples the CPU of the browser and the host while hidden
(`goat2-parity-mesh-host sample-cpu`), reads the metrics and the spec's JSON, and writes `RESULT.md` and
`RESULT.json` (`goat2-parity-mesh-host gate`, which requires `--spec-exit`), exiting nonzero on any failed gate
or any missing or malformed measurement. `--host fake` is the default; `--host real --observer-only` runs the real
goat2-host with 30 fake remote machines and no browser (Part 4 phase 2 slice A1), and `--host real` alone is reserved
for slice B. The interface for lane F (environment names, endpoints, phases, the spec's JSON, gates)
is in `docs/parity/mesh-30.md`.

Remote worker scenarios use `remote_worker_start` (`lostAnswer` selects the lost launch answer)
followed optionally by `remote_worker_stop`. They declare one trace thread and no streams; these
steps cannot be mixed with other drivers. The v1 remote worker driver uses the real channel
layers with the v1 `RemoteMachine` SSH double. `remote.launched` records each launch,
`remote.binding` the remote thread count and whether the bound ID matches, and
`remote.interrupted` each stop's cascade flag. `ledger.event` records each task event kind from
an ordered final ledger snapshot after transport observations; unknown ledger event kinds make
its trace incomplete. The GOAT 2 target is pending: its runner does not drive these steps.
This trace order is constructed by the driver and does not represent chronological interleaving.

## Provider variants (2026-12-12)

A scenario may carry `providers.json` beside `scenario.json`: provider name -> a stream (`engine`,
`transcript`, `provenance`) that answers the scenario's engine turns in place of its own one stream.
`goat2-parity-goat2-runner --provider <name>` replays that variant through a real goat2-host
(`LoadedScenario::load_for_provider`): the same steps and the same host-level expectation, with the v1
target marked unsupported (the session is written for GOAT 2). `tests/provider_matrix.rs` runs six
canonical scenarios for Claude, Antigravity, Grok and Pi. The recordings are written by
`scripts/provider_transcripts.py` and `providers.json` is rewritten from them by
`scripts/providers_json.py` (each transcript_start's `metadata` carries its `engine` and
`authored` provenance).

Engines: `{"acp": {"flavor": "fx" | "antigravity" | "grok"}}` replay through
`goat2-parity-fake-acp` (the flavor's `GOAT2_<FLAVOR>_BIN`; `GOAT2_PARITY_ACP_FLAVOR` tells it which
launch arguments and probes to accept); `"claude"` through `goat2-parity-fake-claude`
(`GOAT2_CLAUDE_BIN`, protocol `claude.stream-json`); `"pi"` through `goat2-parity-fake-pi` (the
`pi` instance's `binaryPath`, protocol `pi.rpc`). In a Claude or Pi recording an emitted
`"$request:<key>"` string becomes the id of GOAT's oldest open request with that key (a Claude
`control_request` subtype, a Pi command type); a Claude `result` or Pi `agent_settled` line ends a
turn and waits for the runner's release unless GOAT stopped the turn (`interrupt`, `abort`).

`{"type": "process_may_stop", "reason": ...}` (ACP, Claude and Pi recordings): from here on GOAT may
stop the agent process before the rest of the session is replayed, and that is no mismatch; the
comparison accepts the expected frames after it as optional. The Claude driver closes the CLI once it
has the answer to its interrupt, so whether the turn's `result` is written is timing; the interrupt request
itself comes before the point and stays required. A cell the replay cannot judge is a known gap listed in
`tests/provider_matrix.rs` `NOT_COVERED` with its reason, and has no recording.
