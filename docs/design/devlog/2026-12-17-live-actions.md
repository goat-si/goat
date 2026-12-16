# Live action bridge

## C4 plan and boundaries

Base 6a01df57431cafa9908ceaa6bd498a211e43f74f. In
`crates/goat2-host/src/server.rs:623`, attach one host adapter to the shared
speech service. The authenticated transport owns principal construction, media
termination and disconnect. The adapter owns target validation, admission,
one-use decisions and bounded observations. Unknown principals fail closed.

- `crates/goat2-host-mcp-dispatch/src/live_actions/scope.rs` checks the principal and local target against
  host state on each operation. Drop senders and unapproved requests on switch
  or disconnect. Keep accepted inputs on their original threads.
- `reads.rs` projects small summaries from host services. Move slow reads off
  the request path. Never interpret results as commands.
- `dispatch.rs` routes only confirmed messages through the regular user command
  path. Tool and worker requests belong to the ordinary engine turn with its
  own grants and policy. No direct MCP caller construction, raw screen access,
  automatic resend or summary send.
- `receipts.rs` and `notices.rs` reconcile a stable request key with the accepted
  input and its actual run. GOAT 1 at bd37d35b333b06b79ef3de8c69716730300e1510,
  `apps/server/src/cli/thread.ts:578-604`, follows a specific run and checks
  blocking requests. Reuse GOAT 2's input-aware ReplyWatch for queued sends
  and steering. No LiveActionPort equivalent was found in v1.
- Verify the adapter and a real host with a synthetic engine, including denied
  target changes, conflicting keys, request expiry, observation teardown and
  reconnect. Run host Clippy, MCP pipeline tests, formatting, manifest layers,
  discipline and diff checks, then independent exact-head review before push.
  Rollback removes the registration and returns to PR 1's disabled capabilities.

## Implementation and evidence

Implementation 384d66c866c1322245183445ad1ad2cf008c919b. The registration test
failed on the base at the missing speech port. The missing-server case then
failed until external proposals required an enabled, explicitly named server.
The synthetic engine exercises a real host and store. Eight unit tests and
three integration tests passed with the following commands during development.

- `cargo test --locked -p goat2-host --lib live_actions`
- `cargo test --locked -p goat2-host --test live_action_bridge`

The plan audit identified two boundaries. First, the transport must supply
a trusted UI decision, call disconnect on revocation, and construct the
principal itself. The loopback subject is `local:owner`. A `phone:<id>`
subject must come from the authenticated paired client. PR 2 owns the
Noise proof, connection gate and orchestration read and operate permissions.
The port requires a live task-scoped CallerAuthority at each phone bind,
retains its connection predicate across switches, and rechecks the current
authority, device connection and pairing time. Only the loopback owner
can dispatch work on this host. Target references are `thread:<id>`,
`bot:<id>` or `bot:<id>:thread:<id>` for an open chat of that bot. Initial
revisions are positive and subsequent revisions must strictly increase.
The service does not advertise screen capture or non-turn summary storage.

Second, the public UI input API accepts a local thread ID and optional pool
owner. Approval covers that message to that thread only. The adapter checks
project, engine, epoch, workspace and managed owner before handing it to the
host. The actor checks the pool owner at admission. There is no atomic project
or workspace precondition on the UI command. No project-specific authority
is accepted here. A switch drops observations and pending decisions. The
original job is queryable in its original scope after reconnect.

`LiveRead::Find` accepts a projection name and optional space-separated search
text or path. Plain text searches local card titles and answer excerpts.
Thread, linked PR and MCP configuration summaries are snapshots. Enabled
configuration does not imply a connected server. Desktop file projections
use the bound workspace. Memory searches are scoped to the thread.
Expensive reads return the running card after a 650 ms foreground budget.
PR 1 has no standalone read wire frame. Transport routing is PR 2's boundary.

A plain goal queues a message on a user thread. Bots use their engine’s delivery mode. For non-bot targets, `thread.send:steer` or
`thread.send:queue` selects the requested delivery mode. The full reviewed message must fit
five lines and 240 characters. Delegations such as `task.create`,
`thread.launch`, board, screen, GOAT tools or `mcp.call <server> <tool> …`
are requests to the existing engine. The bridge has no direct worker grant.
A finished agent turn without a correlated tool receipt leaves the tool
outcome unknown. Cancel only removes the specific queued input or proposal.
Requests for input are answered on the thread. Board changes trigger resync.

The host-local SQLite journal stores argument and owner digests, opaque
job and request keys, a delegation flag and the pre-send log cursor.
A reservation without a matching input remains uncertain. The adapter never
reissues it. Removing the adapter leaves the journal inert. Keep the journal
when rolling forward to preserve deduplication.

NOT RUN: live provider, device, screen, external service and cross-OS trials.
These require the other lanes or a configured operator session. The PR records
the final head checks and review.

## Corrections after ac01087791eea07c9b82f29399f07413f7543654

The independent review identified six blocking cases. On this head the
phone-write and bot-mode tests first failed, and the queue integration
test reproduced both cancellation of edited text and a missed earlier
question. After the changes 11 unit tests and 4 integration tests passed.

- Phone scope permits observations only. The host command admission path
  lacks a live device check at append. The bridge refuses phone write
  proposals, decisions and cancellation and advertises no phone write scopes.
- Bot dispatch uses the host's mode resolver and refuses an explicit mode
  the bot would change. The request key and delivered payload are checked
  separately. Cancellation validates the queued payload before submitting
  its revision to the host.
- The fold supplies questions already blocking the queue at admission.
  Recovery isolates an oversized cursor and continues with newer inputs.
  A lost host response stays unknown. CheckWork uses the foreground budget.
  Only an observed thread triggers board resynchronization.
- The extra ratchet run found two production assertions, a raw working
  directory lookup and the host facade line budget. The first two now
  propagate errors and use the thread workspace resolver. The base had
  14,314 lines against the 14,339-line ceiling. Its ceiling and crate
  boundaries are outside the assigned paths. No ceiling was changed.


## Corrections after 2748fc39154ee3e90555923d57041ca0664709b2

Round two found two blocking cases. On the reviewed head an explicit
queue on a bot with steering negotiated after startup was accepted. A
late replay for a newer receipt also advanced a concurrently loaded older
receipt. Both regression tests failed before correction.

- `dispatch.rs` refuses both explicit bot modes. The actor chooses how
  to deliver a bot message, including any deferred provider switch. The
  proposal identifies a bot send. `receipts.rs` binds the delivered text
  and records the admitted mode from the authoritative input event.
- Each receipt accepts only the next log sequence. A batch starting beyond
  its cursor cannot advance it. Remember a queue blocker until the fold
  changes so unrelated updates cannot repeat the same request.
- The two focused host commands passed 13 unit and 4 integration tests
  with these changes. The repository's two review rounds have been used.
  Publication requires a clean independent verification of the corrected
  head. The host facade ceiling remains unchanged.

## Canonical PR 2 and PR 3 handoff after d895d77990580004f02d0933e8dead98b8b990a2

The previous implementation rejected the new local owner subject. The
canonical identity test reproduced this, then passed with the updated
binding. All 16 focused unit tests passed. The tab test uses the actual bot
service to open and close an additional chat. The peer test attaches a
synthetic feed to the host card projection and checks change notification
and loss of reachability.

- The transport mints the connection and positive decimal epoch. The host
  binds both to the session. Scope selection and work cards carry the
  canonical reference. The resolved target holds the concrete thread ID.
- Local and linked host IDs are `local` and `peer:<node_id>`. A unique,
  reachable and synchronized peer card supports observation and bounded
  card reads. Peer cards never grant access to this machine’s workspace or
  command queue. Ambiguous ownership fails closed.
- PR 2 calls disconnect on every stop, socket close or revocation. The
  bridge drops the only update sender and cancels the observation task.
  Accepted inputs stay in the original thread. PR 1 wire types are unchanged.

NOT RUN: a combined PR 2 and PR 3 transport session. The assigned base
contains the port only. The paired phone trial uses the host's in-memory
device registry and a test connection.

## Authenticated read proposals after d3a4871f56ae4442166be69b80a0b5c829910835

The transport uses the existing proposal control for read requests. PR 1's
`LiveActionPort` defines `read(scope, LiveRead::Observe(target))` for thread
observation. It has no separate observe method. Screen and device actions
stay on the confirmed worker path.

- `crates/goat2-host-mcp-dispatch/src/live_actions/mod.rs` checks the bound scope before parsing a goal.
  `reads.rs` matches an exact operation followed by optional whitespace and
  an argument, such as `thread.search build` or `workspace.read README.md`.
  The adapter reserves the event and read job together, returns an existing
  job on duplicate requests and refuses conflicting arguments. Read and
  proposal paths share the same bounded projection, access checks, slow
  job promotion and subscription. A read path inside a send remains text.
- `scope.rs` requires authenticated phone authority and rechecks the
  captured predicate in background operations. A current denial revokes
  the binding and drops its queued updates. PR 2 is responsible for
  checking the live phone gate, read and operate permissions and calling
  disconnect when access ends.
- Before this change a paired phone could bind without authority and a
  thread search requested approval. Both new tests failed. The corrected
  focused runs passed 18 unit tests and 4 integration tests. The integration
  test exercised 15 explicit projection paths through both read and propose,
  verified subscription receipts and observed no engine turn.

## Declined steer after 53758b633bc8e4c8c1e18ec1cd392958bd736b71

Independent verification of the transport changes found that the bridge
lost a declined steer when the actor requeued it as a follow-up. The new
integration test saw Unknown where the exact input was still queued. The
host writes the delivery and mode change together in
`crates/goat2-host-core/src/core/actor/steer.rs:175-199`, retaining the
input as GOAT 1 does at `apps/server/src/orchestration-v2/EffectWorker.ts:334-359`
at bd37d35b333b06b79ef3de8c69716730300e1510.

The receipt now follows that input across an immediately adjacent requeue
without a text edit. The integration suite passed all five tests, including
cancelling one declined steer, completing another as the next turn, and
refusing cancellation of an edited payload.

## Relocation from 0cdc806f9b374582c5e1b1c3ff124aaa534486e3

The old placement measured 17,174 lines in the host facade against a
14,339-line limit. The coordinator assigned the adapter and its unit tests
to `crates/goat2-host-mcp-dispatch/src/live_actions/`. The facade now calls
`live_actions::port` and adds three lines to the base, measuring 14,317.
No ceiling, wire type or runtime policy changed. The original host
integration test remains at `crates/goat2-host/tests/live_action_bridge.rs`.

The dispatch crate uses workspace dependencies for speech and live caller
authority, peer card events, memory search, redaction and opaque IDs. The
lockfile adds dependency edges only. Both the manifest check and the Cargo
metadata check found zero layer violations across 67 crates.

Run the relocated unit suite with
`cargo test --locked -p goat2-host-mcp-dispatch --lib live_actions`.
The host integration and MCP commands are unchanged. Final checks and
the independent review are reported against the pushed head.
