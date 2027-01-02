# Remote worker parity

Pins: GOAT 1 `916b5ccc1b2` (read from this repository with `git show`);
GOAT 2 `f3a674c4e2aed2daae3791aa56ccd28351e7a7af` (`origin/goat2` after fetch);
private PRD `8f8139d45942d6f10a3b5d9623701038a41fa4be` (local HEAD).
All `goat2/` paths below are at the GOAT 2 pin; PRD paths are at the PRD pin. Changes after the pin are marked.

## OBSERVED: GOAT 1 remote worker rules

Every v1 citation in this section is at `916b5ccc1b2`. The explicit-host path resolves a named
known host; unknown, unreachable or projectless hosts lead to a question. It lists the remote
projects and remembers a requester's project choice rather than reinterpreting an old answer
(`apps/server/src/channels/ChannelRemoteWorkers.ts:1067-1095,1125-1135`). Automatic placement
starts with connected known hosts, requires one canonical repository match and a ready provider
capable of child work with the requested driver and model; failed probes contribute no candidate
(`apps/server/src/channels/ChannelRemoteWorkers.ts:894-915,929-960,990-995`). The dispatcher
rechecks task generation, version and requester authority, chooses a placement and claims the
remote target before launch (`apps/server/src/channels/ChannelDispatcher.ts:591-647,664-744`).
A remote repository target uses a worktree, otherwise the project root
(`apps/server/src/channels/ChannelRemoteWorkers.ts:1264-1279`).

The frozen brief combines bot identity, the task instruction and optional done criterion, task ID
and generation, named skills, standing notes when the requester may read them, and remote worker
rules. It drops skills then selects matching notes to fit the message budget
(`apps/server/src/channels/channelRemoteWorkerBrief.ts:30-46`;
`apps/server/src/channels/channelWorkerBrief.ts:19-28,67-85,253-288`). Remote rules ask for
progress and questions via `origin.report` and a final `thread.report_result`
(`apps/server/src/channels/channelWorkerBrief.ts:98-123`). **The notes are not normally in the
public launch message:** the launch-prompt splitter passes them as `providerNotes` and retains
skills in the message; malformed note framing falls back to a note-free prompt
(`apps/server/src/channels/channelWorkerBrief.ts:291-326`). The remote launch includes workspace,
model, runtime and requester ceilings, plus a correlation/read-key report binding and reporting
note (`apps/server/src/channels/ChannelRemoteWorkers.ts:1622-1708`). The receiving launch requires
an outside report binding, a message and memory access for provider notes, and binds the report
before the thread runs (`apps/server/src/mcp/ThreadLaunchMcpService.ts:320-348,713-728`). Notes
are appended privately to the matching first provider turn, not subsequent turns
(`apps/server/src/channels/channelProviderBrief.ts:20-30,36-55`;
`apps/server/src/orchestration-v2/ProviderTurnStartService.ts:785-796`).

Remote observations are stamped with host and environment and new approvals generate cards
(`apps/server/src/channels/channelWorkerObservation.ts:87-122`;
`apps/server/src/channels/ChannelRemoteWorkers.ts:2054-2077`). For separately SSH-launched or
remote-delegated children, reconciliation reads stored remote-dispatch observations, retains old
needs when a host observation is unread and stamps the host
(`apps/server/src/channels/channelRemoteChildNeeds.ts:23-42,64-99,111-146`). Reception checks the
answerer's authority, calls `goat_pending_request_respond` on that host with thread, request,
decision and reason, and uses the answerer's own runtime ceiling; failure is reported to the
person (`apps/server/src/channels/ChannelReceptionService.ts:626-663,664-680`).

A stop finds the worker or probes its launch binding if the launch is still uncertain, then sends
`goat_thread_interrupt` with a stable request key and `stopCascade:true`; an older remote that
explicitly refuses that argument gets a plain interrupt, leaving its subagents running. Other
failures remain pending for retry (`apps/server/src/channels/ChannelRemoteWorkers.ts:2639-2710`).
On the receiving side cascade is a whole-thread stop, rejects `runId`, holds the thread and stops
its delegated tasks (`apps/server/src/mcp/OrchestratorMcpService.ts:3615-3651`).

The observer long-polls `goat_origin_reports_wait` using the correlation, read key and persisted
cursor (`apps/server/src/channels/ChannelRemoteWorkers.ts:2269-2313`). It saves new reports and the
cursor in the local inbox, then imports them oldest first with event IDs derived from correlation
and sequence. Progress, questions, completion proposals and failure become ledger events; stale
run reports and duplicates are dropped (`apps/server/src/channels/ChannelRemoteWorkers.ts:1884-1963,1973-1998,2084-2119`).
The ledger can commit the task event, delivery and remote-state update together
(`apps/server/src/channels/ChannelLedger.ts:1185-1204`). Completion waits for a terminal current
run observed twice, with no new reports or pending continuation/background hold; it then settles
from the reported outcome or the specified fallback summary
(`apps/server/src/channels/ChannelRemoteWorkers.ts:2121-2127,2163-2172,2197-2242`).

For failure and restart, a lost launch answer triggers a binding probe before another launch;
`thread_not_found` or unreachable stays uncertain until the grace expires, and a changed remote
identity fails rather than silently switching machines (`apps/server/src/channels/ChannelRemoteWorkers.ts:1514-1558`).
Missing report support and unsupported memory ceilings fail explicitly; an ambiguous launch remains
for the next pass (`apps/server/src/channels/ChannelRemoteWorkers.ts:1712-1745,1756-1767`).
Observer errors back off, while a missing thread or denied capability settles as remote lost
(`apps/server/src/channels/ChannelRemoteWorkers.ts:2269-2276,2374-2390`). Runtime reconciliation
restarts missing observers for running and waiting remote tasks from persisted state
(`apps/server/src/channels/ChannelRuntime.ts:364-365`;
`apps/server/src/channels/ChannelRemoteWorkers.ts:2723-2741`). The agent-facing SSH launch is a
separate surface with `threads.remote` profile checks and child-work admission
(`apps/server/src/mcp/toolkits/ssh/handlers.ts:372-410,456-470`).

## OBSERVED: design references

The PRD's remote page describes note injection, remote approval answers, stop cascade and ledger
reports as v1 behavior, while leaving the device-to-device preservation decision open
(`goat2-design/prd-src/remote.md:69,119`; `goat2-design/prd-src/decisions.md:8`). The mesh design instead says to bring those
behaviors over and accept `machine` on bot MCP thread start (`goat2-design/prd-src/mesh-design.md:139-142`).
R-G asks for v1 remote-worker scenarios and 20/200-fake-machine startup measurements; R-D's scope
includes remote commands, subscriptions, result mailbox and bot remote work
(`goat2/docs/lanes/PART4.md:94-100,151-152`).

## OBSERVED: GOAT 2 mapping

| Surface | Evidence at GOAT 2 pin | Status |
|---|---|---|
| Machine selection | Contract `ThreadStartMcpInput` has an optional closed `machine` and says the host must refuse remote targets as `not_available` until R-D (`goat2/crates/goat2-contracts/src/mcp_ops.rs:10-12,38-46`). The MCP route actually decodes `api::ThreadStartArgs` (`goat2/crates/goat2-host/src/mcp/mod.rs:438-443`), which denies unknown fields and has no `machine` (`goat2/crates/goat2-host/src/api.rs:434-453`). | At the pin the decoder rejected the field. Since then `thread.start` with `machine` starts the child on that machine (`crates/goat2-host-mcp-dispatch/src/core/mcp_ops/thread_start.rs`). |
| Local child and first input | Start rejects children of workers, derives a keyed child ID, and resumes missing local start steps on retry (`goat2/crates/goat2-host/src/core/mcp_ops.rs:1681-1687,1703-1724`). It creates a worker with parent and inherited engine details (`goat2/crates/goat2-host/src/core/mcp_ops.rs:1841-1875`), records `ChildStarted` and sends `task` as system input (`goat2/crates/goat2-host/src/core/mcp_ops.rs:1881-1909`). | Local mechanism exists; remote note injection not established. |
| Stop | MCP `stopCascade:true` returns `not_available` (`goat2/crates/goat2-host/src/mcp/mod.rs:1031-1037`; `goat2/crates/goat2-host/src/core/mcp_ops.rs:2087-2100`). A separate agents-view child stop checks the local store and sends an interrupt with cascade false (`goat2/crates/goat2-host/src/core/stop_agents.rs:71-99`). | At the pin MCP cascade was unavailable. Since then `thread.interrupt` with `stopCascade:true` stops the whole thread (`crates/goat2-host-mcp-dispatch/src/core/mcp_ops/thread_read_wait.rs`). |
| Report | `thread.report_result` is worker-only and records outcome and clamped summary in runtime state; its response says the parent receives it when the run ends (`goat2/crates/goat2-host/src/core/mcp_ops.rs:2161-2182`). | Local report API exists; this does not establish remote delivery to a bot ledger. |
| UI command | The fallback for `StartThread` with a machine returns `NotAvailable` (`goat2/crates/goat2-host/src/core/commands.rs:1610-1617`). | At the pin a command fallback. Since then a UI start can run on a linked machine (`crates/goat2-host-core/src/mcp/remote_dispatch/ui_start.rs`). |

GOAT 2 remote approval routing, ledger settlement, remote launch failure and restart recovery remain
unverified at the GOAT 2 pin. In particular, do not infer an end-to-end implementation from the local
report API or the presence of remote-mesh components.

## Harness gaps and proposed scenarios

**OBSERVED.** The v1 runner selects separate terminal, thread, MCP and replay drivers based on
scenario steps and streams (`goat2/crates/goat2-parity/v1-runner/run-v1.sh:45-56`). Its thread driver
rejects non-user starts and first-message starts without a recording
(`goat2/crates/goat2-parity/v1-runner/ParityThreadScenarios.integration.test.ts:88-98`). Its MCP
driver uses orchestrator and thread toolkits with thread-start mocks
(`goat2/crates/goat2-parity/v1-runner/ParityMcpScenarios.integration.test.ts:59-70`).

**OBSERVED: reusable v1 tests**, all at `916b5ccc1b2`. These are existing test cases, not
recordings that this investigation ran:

- `apps/server/src/channels/ChannelRemoteWorkerBrief.test.ts:33-75,76-99` checks private provider
  notes, named skills and denial of notes. `apps/server/src/channels/ChannelRemoteWorkers.test.ts:2946-2986` checks freezing
  before launch.
- `apps/server/src/channels/ChannelRemoteApprovals.test.ts:362-410,413-473` checks a new approval
  card and remote answer including a denied answerer. `apps/server/src/channels/ChannelChildWorkRemoteApprovals.test.ts:100-101,170-171`
  covers separately launched children and unread observations.
- `apps/server/src/channels/ChannelRemoteWorkers.test.ts:3020-3063` checks cascade and the older
  remote fallback; `:1638-1649` checks a lost launch answer does not create a second thread;
  `:1799-1817` checks duplicate reports; `:1136-1157` checks a failed reported outcome.
  `apps/server/src/mcp/OrchestratorMcpService.test.ts:4441-4482` exercises the receiving cascade.

**INFERRED.** Extend the v1 runner with channel gateway/ledger/runtime layers and a deterministic
remote-machine transport (the v1 test double records bindings, reports, launches and interrupts: `apps/server/src/channels/testing/RemoteMachine.ts:52-67,84-96` @ `916b5ccc1b2`),
with launch, approval, interruption, report and disconnect controls. Capture the frozen brief,
provider-only notes separately, host-stamped needs, authorized answer calls, cursor and task events,
and restart with durable state. The existing thread driver and mocked thread-start MCP layers do
not themselves establish these end-to-end channel observations. No suitable recorded scenario was
identified by this bounded source review; test cases above are the concrete starting points.

| Proposed scenario | v1 status | GOAT 2 status |
|---|---|---|
| `remote_worker_brief_first_message` | Needs parity harness; v1 test exists | Remote MCP start exists; note injection unverified |
| `remote_worker_approval_answered` | Needs parity harness; v1 test exists | Remote approval path not established; requires R-D wiring assessment |
| `remote_worker_stop_cascade` | Runnable: driver commits cancellation as a stand-in for reception; v1 sends one cascading interrupt | Pending: MCP cascade exists; the GOAT 2 runner does not drive this scenario |
| `remote_worker_result_to_ledger` | Needs parity harness; v1 duplicate and outcome tests exist | Local worker report exists; remote ledger path unverified |
| `remote_worker_lost_launch_answer` | Runnable: one launch and one bound thread after the lost answer | Pending: remote recovery unverified |
| `remote_worker_disconnect_restart` | Proposed: observer restart from persisted remote-worker state (`apps/server/src/channels/ChannelRuntime.ts:364-365`, `apps/server/src/channels/ChannelRemoteWorkers.ts:2723-2741`) | Pending: remote recovery unverified |

The two runnable cases were selected because their upstream fixtures are self-contained: the
lost-answer test (`apps/server/src/channels/ChannelRemoteWorkers.test.ts:1638-1649`) needs one transport switch, while the
cascade test (`apps/server/src/channels/ChannelRemoteWorkers.test.ts:2990-3044`) needs one cancellation and one interrupt. Neither needs a provider
recording or model call. The parity driver uses the v1 `ChannelHarness`, real gateway, runtime,
ledger and remote workers, and `testing/RemoteMachine.ts` for SSH. The lost-answer trace has one
`remote.launched`, a `remote.binding` with one thread and a matching bound ID, followed by the
created, dispatch-claimed, brief-frozen and worker-bound ledger event kinds. The cascade case adds
one `remote.interrupted` with `cascade: true` and `task.cancelled`. Ledger kinds are a final
snapshot, not a claim of their interleaving with the transport observations. An unrecognized
ledger event marks the trace incomplete. Other table rows remain proposed, not executed scenarios.
For the stop case the driver commits `task.cancelled` with `forward:true` and calls
`ChannelRemoteWorkers.stop`, matching the v1 test helper
(`apps/server/src/channels/ChannelRemoteWorkers.test.ts:2990-3016`). This cancellation stands in
for reception's stop commit (`apps/server/src/channels/ChannelReceptionService.ts:1372`); v1's
stop logic determines the single interrupt and its `stopCascade:true` flag. The older-remote
fallback to a second plain interrupt (`apps/server/src/channels/ChannelRemoteWorkers.test.ts:3038-3063`),
approval answers, result delivery and duplicate reports, and observer restart are not covered by
these scenarios.

## Open questions

1. How should the explicit mesh-design parity direction be reconciled with the unchecked older
   device-to-device decision in `goat2-design/prd-src/decisions.md:8` and `goat2-design/prd-src/remote.md:69,119`?
2. Which v1 test fixtures can be lifted into a recording-backed parity scenario without exposing
   notes, credentials or host-specific identifiers?
3. Which host owns idempotency and reconciliation when a remote start or report has an unknown
   outcome? Compare the v1 probe and binding rules above with the eventual R-D implementation.

The initial research did not run builds, tests, servers, model calls, scenarios or live two-machine
checks. The two v1 scenarios above now run with a fake remote transport; they are not live
two-machine checks and do not establish GOAT 2 remote behavior.
