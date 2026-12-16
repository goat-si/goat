# Live v2 transport

Base `6a01df57431cafa9908ceaa6bd498a211e43f74f`, implementation
`398260e1562b6370770176119a3b1256d05fad57`. PR 2 consumes the PR 1 contracts.
Host port implementation and application media ownership remain with PRs 3–5.

## Negotiation and trust

- Both speech routers expose `GET /api/speech/live/v2/capabilities`,
  `POST /api/speech/live/v2/sessions` and `/ws/speech/live/v2/{session_id}`.
  Discovery lists ready media only. Start resolves the target, then intersects
  permissions with the selected adapter. Without a port all action features
  remain off. A change in granted features requires a new negotiation.
- `crates/goat2-host-speech/src/speech/realtime/http.rs` binds local UI bearer
  and origin-bound UI tickets to `local:owner`. Pen uses the authenticated
  `phone:<device_id>` subject. Socket attachment also checks a separate Noise
  key fingerprint. The grant watcher in
  `crates/goat2-host-ws/src/ws/phone_live_voice.rs` starts at POST. Remote
  audio skips the local capture lock. Both versions reserve one of four slots
  before negotiation. Their session maps are separate.
- `realtime/v2.rs` owns the actor, admission lifetime and bounded concurrent
  port calls. The port rechecks permissions and owns durable job semantics.
  Scope switches invalidate pending actions and observations. A closed
  subscription ends the call. No transcript automatically executes a job.
  Playback feedback is elapsed audio only. No character alignment is inferred.
- `realtime/events.rs` and `realtime/playout.rs` preserve first sequence,
  complete snapshot text, keyed corrections and interrupted generations.
  `realtime/ws.rs` refreshes on lag, checks current generation before binary
  sends and runs local VAD and STT outside the socket loop. There is no
  five-minute host timer. Per-epoch identity limits and queue bounds still apply.

## Provider boundaries

- `crates/goat2-engine-codex/src/realtime/items.rs` locks one transcript
  family. The bridge retains startup events and reports overflow. The
  appendSpeech RPC caches method absence. A successful RPC does not establish
  that a user heard a notice. Notices remain in the snapshot.
- OpenAI uses the host SDP broker. PR 1 only accepts completed structured
  tool proposals. The data-channel owner assembles arguments, sends cancel
  and output clear, and owns any data-channel reply. The host deduplicates
  call IDs, binds the target and publishes work from the action port. There
  is no outbound call-ID result frame. A client cannot infer acceptance
  from forwarding a proposal.
- Gemini requires explicit `GEMINI_API_KEY` and `GEMINI_LIVE_MODEL`. The key
  stays in a sensitive header on the fixed Google HTTPS upgrade. The host
  uses WebSocket framing after validating the upgrade. Send binary mono
  little-endian PCM16 at 16 kHz. The answer advertises the 24 kHz return
  stream. The output generation is announced before its binary frames.
  Clients flush on cut. Tool responses report acceptance only from a receipt.
- To disable individual v2 offers, set `GOAT2_LIVE_DISABLED_TRANSPORTS` to
  comma-separated wire names on the host. Revert the slice together to
  roll back the shared admission pool and Codex changes.

## Evidence

Initial unauthenticated v2 discovery returned 404 instead of 401. The new
loopback tests observe 401, authenticated discovery, single attachment, epoch
and revision checks, and a coded end. A fake action pending for 30 seconds
of Tokio time allowed a caption and another tool proposal through. Replaying
the first call ID gave two invocations total for two distinct calls. Other
tests inspect queued PCM across a cut and a pre-attach Codex final.

During implementation the Codex realtime suite passed 13 tests, the speech
suite passed 141 and the phone filter passed 74. Two additional loopback
cases then passed in the 14-test v2 subset. Ratchets first flagged file size
and four production unwraps. Splitting HTTP, WS and the actor and handling
bounds cleared those checks. The discipline check identified fixed-delay
polling in the new teardown assertion. It now yields until observable release.
The PR records final-head commands and review.

NOT RUN: credentialed calls, physical audio latency, native clients, cross-OS
and release CI. Local fixtures exercise protocol behavior and isolation.

## Independent review corrections

Review of `fe4ab9e10c3561ae31851f40345e619b56d0a276` found three blockers
and two follow-ups. Four additional tests failed before correction and
passed in the 56-test realtime rerun.

- Ordinary OpenAI speech after a completed reply preserves its final.
  An explicit cut can still address queued output. A later part of the same
  response may resume playback unless that generation was cut.
- Gemini tool calls have no originating scope revision. Selecting a scope
  closes that provider session with `scope_changed`. Start a new session for
  the new target. An old tool request can never inherit the new binding.
- Dropped ingress PCM closes the epoch with `overloaded`. Continuing across
  a lost silence boundary could join unrelated utterances.
- Gemini seals output transcription at turn completion and accepts trailing
  text after generation completion.

Spoken Codex notices remain deferred. Before enabling them, the client and
host need an explicit playback policy and a way to associate a notice with
actual playback. The transport records notices and detects RPC support when
called. It does not infer consent or read job content aloud automatically.

## Action port interoperability

The coordinator supplied the PR 3 binding conventions after
`a1d80a56d275d0d604f306c4439d6a35e15156c4`. Two regression tests on
that implementation reproduced a mismatched UI subject and an untyped
target reaching the resolver. Both passed after correction.

The transport mints a `conn:<uuid>` connection, a session ID and increasing
decimal epochs within each manager. The port receives `thread:<id>`,
`bot:<id>` or `bot:<id>:thread:<id>` at revision 1, then the next revision
on each supported switch. It supplies the resolved host as `local` or
`peer:<node_id>`. Teardown drops the subscription and starts disconnect
without waiting for in-flight actions to drain. The attached port owns
approval invalidation and the lifetime of accepted jobs.

NOT RUN: combined PR 2 and PR 3 host execution. The transport tests use a
recording port against the unchanged PR 1 interface.

## Per-call phone authority and read proposals

Follow-up to `02fa64d388f5c8c9a2a18b1a0050fd046e33f105`. A loopback test
first showed that a spawned proposal had no phone authority. Tokio task
locals do not propagate into the actor and its independent action tasks.
The phone router now wraps the registered port once at POST. Every operation
enters the remote origin and a fresh scope using the call's live authority.
The check covers the gate, current device and key, and both orchestration
read and operate grants. Disconnect invalidates the call and runs cleanup
even after permission loss. The local port and v1 routes stay unchanged.

The frozen PR 1 proposal carries one bounded goal. Read requests keep the
explicit tool path in that goal through `LiveActionPort::propose`. The Gemini
tool declaration now explains this convention. A test first reproduced the
missing guidance. A phone WebSocket test sends seven paths through the
registered port and verifies that a proposed job only becomes successful
from a host update. The authority and Gemini regression tests passed after
the changes. The transport grants no permission based on a tool name.

NOT RUN: PR 3 classification and actual provider tool execution. The
transport tests exercise a recording port and synthetic provider frames.
