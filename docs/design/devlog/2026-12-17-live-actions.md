# Live action bridge

## C4 plan and boundaries

Base 6a01df57431cafa9908ceaa6bd498a211e43f74f. In
`crates/goat2-host/src/server.rs:623`, attach one host adapter to the shared
speech service. The authenticated transport owns principal construction, media
termination and disconnect. The adapter owns target validation, admission,
one-use decisions and bounded observations. Unknown principals fail closed.

- `server/live_actions/scope.rs` checks the principal and local target against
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
principal itself. The loopback subject is `loopback`. A `phone:<id>` subject
requires a live task-scoped CallerAuthority at resolve, covering the device,
connection gate and orchestration read and operate permissions. No authority
means no phone actions. Target refs are local thread or bot IDs, optionally
prefixed by `thread:` or `bot:`. Revisions start at 1 and advance by one.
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
  lacks a live device check at append. The bridge refuses phone proposals,
  decisions and cancellation and advertises no phone work scopes.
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
