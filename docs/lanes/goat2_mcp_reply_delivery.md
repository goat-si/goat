# Lane goat2_mcp_reply_delivery

Owner request 2026-12-05 (~23:00 KST, relayed by the Antigravity swarm): an outside MCP client (IDE/CLI agent, swarm)
that calls `thread.send` on a GOAT 2 thread gets nothing back when the target finishes its reply, so it polls
`thread.status` / `thread.read`. Class C4 (keyed MCP surface, peer protocol, contracts): full independent review
(`gpt-6.1-terra` xhigh via `task.create`), at most two rounds. Base `origin/goat2` 33a79e2342. Slices land on
their own, red-first. The PRD note (`goat2-design prd-src/hybrid-dispatch.md`) is updated only through the
coordinator, from this doc.

## GOAT 1 reference (@916b5ccc1b2)

GOAT 1 has no push of replies to MCP clients (no `resources/subscribe`, no `notifications/resources/updated`, no
reply inbox: `git grep` over `apps/server` and `packages` finds none). What it has, and this lane lifts:

- `thread.wait` returns when a run ends, with `runId`, `status`, `timedOut`, `pendingRequestIds`, `result`
  (`packages/contracts/src/orchestratorMcp.ts:814-841`). No reply text, no sequence cursor.
- Remote `thread.wait` forwards to the host that owns the thread with an answer margin past `timeoutMs`
  (`apps/server/src/mcp/HostThreadsMcpService.ts:729-760`, `WAIT_ANSWER_MARGIN_MS = 60_000` at :100; a remote
  that times out answers `timedOut`, only silence past the margin is unavailability).
- The CLI composes "send, wait for the run that carries this message, print its last assistant message":
  `waitForRun` waits for the exact run so "a message another client sends meanwhile cannot stand in for its result"
  and reports `needs_input` when a request blocks the run or the run it is queued behind
  (`apps/server/src/cli/thread.ts:578-652`), then `runResultText` reads the run's last `assistant_message`
  (`thread.ts:477-490`). S1 moves that composition into the host so every MCP client gets it in one call.

## S1: reply wait (thread.send baseline, thread.wait reply mode, local and remote)

`thread.send` (local and peer side) adds `baselineSeq`: the target thread's log sequence just before the accepted
`input.accepted` line (that line's seq minus one), also on a keyed retry (`deduplicated: true`). `inputId` was
already returned.

`thread.wait` takes three optional arguments; any of them selects reply mode (the reply shape below; without them the
old shape is unchanged):

- `afterSeq`: resolve on the first run end, or open request, after this sequence.
- `inputId`: only the run that carries this input counts (`run.started.inputIds`, `input.steering`,
  `input.delivered`; a declined steer waits for the run that later takes it). A cancelled or refused input ends the
  wait as `failed`. This is what makes "the reply to my own message" exact when another caller's run is in front.
  The wait follows the thread fold's rules for that input (goat2-thread-store `fold.rs`): a run consumes it only
  once the run reached the engine (accepted, an item, an engine request) or the engine accepted the steer. An
  unknown delivery, a run that never reached the engine with a resend request or an unknown end, or a steer still
  in its send window when its run ends holds the input for a person: `needs_human` on that resend request, then
  the run after a resend, or `failed` after a drop. A run that never reached the engine without a resend request
  leaves the input queued for a later run.
- `returnReply`: include `replyText`, the run's final `assistant_message` (late items after `run.finished` do not
  count, as in the card fold), cut at 16 000 characters (`replyTruncated: true`; a body moved to a blob is cut too).

Reply shape (contract `ThreadReplyWait`, `goat2-contracts/src/thread_reply.rs`):
`{threadId, outcome, runId?, runOutcome?, inputId?, requestId?, replySeq?, replyText?, replyTruncated?, nextAfterSeq,
reason?, host?}`, `outcome` one of

| outcome | when | nextAfterSeq |
|---|---|---|
| `replied` | the awaited run finished `completed` | the `run.finished` seq |
| `failed` | it finished otherwise (interrupted, failed, cancelled, unknown), or the input was cancelled, refused, or dropped after a hold | that line's seq |
| `needs_human` | a request is open on the run that carries the input; while the input is held, its resend request; while it waits in the queue, a request on the active run or any resend request (a resend hold stops the queue). Requests stay open until `request.resolved`, as in the fold | max(afterSeq, request seq) |
| `still_running` | the timeout passed (at most 60 000 ms); nothing stops | afterSeq (unchanged) |
| `idle` | no run ended after afterSeq and one card-and-fold snapshot taken after the log read shows no newer line, no run, and nothing queued, held, steering or starting (a queue held by Stop or a resend is not busy but is not idle) | the last seq read |

`thread.send {waitForReply: true, waitTimeoutMs?}` sends, then waits with `afterSeq = baselineSeq`, `inputId`,
`returnReply: true`, and returns the send result plus `reply`. The send is never undone or retried by the wait: if the
wait cannot run, the result keeps `reply: null` and says why in `replyUnavailable`.

Authorization: the same as `thread.read` (`readable_local_thread` locally; on a peer, the launcher binding or the
`RemoteThreads` capability, as `handle_remote_read_options`). A reply wait returns only the awaited run's last
assistant message, which `thread.read` already shows that caller. Reply mode only watches the log: it never takes a
child's completion wake from its parent (an agent waiting on its own child still gets the normal wake).

Outside MCP clients (client tokens): GOAT 1 keeps `thread.wait` thread-only (`requires: "thread"`,
`apps/server/src/mcp/toolAvailability.ts:94-95`), and GOAT 2 refused it to outside clients too. This request is about
outside clients, so reply-mode `thread.wait` is opened to them with `orchestration:read`, the scope `thread.read`
needs (`check_outside_client_policy`); a plain wait stays thread-only (`thread_credential_required`, naming the reply
arguments), because a plain wait on a child registers as that run's waiter and its result belongs to the owning thread.
`thread.send {waitForReply}` needs `orchestration:operate`, as any send. The MCP edge refuses `waitTimeoutMs` above
60 000 like `timeoutMs`. Its outer guard on a reply-mode wait is the wait plus 15 s locally (room for the caller's run
slot resume, so a full-length wait ends in `still_running`, never `wait_timeout`) and the wait plus 95 s remotely
(handshake up to 30 s plus the 60 s answer margin); the host bounds every step itself. A send whose log position
cannot be read keeps `baselineUnavailable` with the reason, and `waitForReply` reports that reason.

Review round 1 (gpt-6.1-terra xhigh, thr_12c6c654, CHANGES at 175519be18): P1 unknown deliveries were attributed to
the run, P1 idle came from the runtime busy flag, P1 the local edge guard equalled the host's bound, P2 a local log
failure read as an older peer. All four fixed red-first (`an_unknown_steer_is_held_until_a_person_resends_or_drops_it`,
`a_run_that_never_reached_the_engine_is_not_the_reply`, `a_message_in_a_held_queue_is_not_idle`,
`reply_waits_outlast_the_host_bound_at_the_edge`). Left for later (P2, GOAT 1 parity): `followWakes`,
`ignoreRequestIds` / `pendingRequestIds` / structured `result` on reply waits, and reply text beyond 16 000
characters (read with `thread.read`).

Review round 2 (gpt-6.1-terra xhigh, thr_12c8c654, CHANGES at 9c6cb1f5f1): P1 a declined delivery (a cancelled
accepted steer, or a declined turn) kept the run attribution, so the run it was in came back as its reply although
the fold puts the input back in the queue; P2 a request reopened by restart settlement with the same id was tracked
twice. Both fixed red-first with the reviewer's reproduction (`a_declined_delivery_waits_for_the_run_that_takes_the_input_later`,
`a_reopened_request_is_one_request_and_its_resolution_closes_it`). PART1 allows no third round, so this fix has no
independent review; READY and the coordinator copy say so. A deleted thread (closed broadcast, no card) answers
`idle`.

Remote: `thread.wait` in reply mode with `host` goes over Pen 2 as `PeerRpcBody::WaitThread`, sent only to a peer
that advertises `remote_dispatch.wait_reply/1`; the RPC deadline is the wait plus GOAT 1's 60 s answer margin. An
older peer: `remote_outdated` with a note to update it or read the thread with `thread.read`; a plain
(non-reply) remote wait keeps today's `not_supported` refusal, now naming the reply arguments. `baselineSeq` from
an older peer is absent, and `waitForReply` then answers `replyUnavailable`.

Tests: pure `ReplyWatch` unit tests (`goat2-host-api`), host tests for each argument (`afterSeq`, `inputId`,
`returnReply`, `waitForReply`) including "two callers, each gets the reply to its own input", contract round trip,
peer capability gate, two-host remote wait.

## S2: replies resource (design, after S1's review)

What the MCP server supports today: rmcp 3.12 has the whole resources surface (`ServerHandler::list_resource_templates`,
`read_resource`, `subscribe`, `unsubscribe`; `Peer::notify_resource_updated`), but GOAT's `/mcp` is served
stateless: `StreamableHttpService` with `NeverSessionManager` and JSON responses
(`crates/goat2-host-mcp/src/mcp/mod.rs` `router_with_service_challenges_and_breaker`), and the server enables only
tools. A stateless server has no stream to push a notification on, and the only stdio path, `goat2-acp-mcp-bridge`,
relays each request to `/mcp` with no session either. So S2 needs a session before it needs a resource.

- Transport: a sibling endpoint `/mcp/session` with the same `Service`, auth middleware and origin check, served by
  `LocalSessionManager` (stateful Streamable HTTP: `Mcp-Session-Id`, notifications on the GET stream). `/mcp` stays
  stateless, so no engine's MCP traffic changes. A session is bound to the grant that initialized it (a request with
  another valid token on that session id is refused), sessions and subscriptions per session are bounded, and an
  idle session ends with rmcp's keep-alive.
- Stdio: `goat2-acp-mcp-bridge` gets a session mode (endpoint `/mcp/session`): it keeps the `Mcp-Session-Id` from
  `initialize`, opens the GET stream and writes its notifications to stdout.
- Resource: template `goat://threads/{threadId}/replies` (this machine's threads). `resources/read` returns
  `{threadId, lastSeq, running, lastReply?: ThreadReplyWait, needsHuman?: {requestId, runId}}`;
  `resources/subscribe` sends `notifications/resources/updated` for that uri on every `run.finished` and
  `request.opened` line of the thread. Read and subscribe use `thread.read`'s authorization (any local thread for a
  thread grant; `orchestration:read` for a client token). The notification carries only the uri; the reply itself is
  read with `resources/read` or `thread.wait` (S1), so nothing reaches a subscriber that `thread.read` would not.
- Remote threads: out of S2 (a peer would have to push to this machine); `thread.wait` with `host` covers them.

## S3: per-caller reply inbox (only if S1 and S2 land cleanly)

Keyed by the MCP client identity GOAT already has (token / client id), short TTL, bounded:
`{deliveryId, threadId, inReplyToInputId, replySeq, summary}` for a reconnecting session.
