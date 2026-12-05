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

## S2: replies resource (S2a built; design changed after research, coordinator told 2026-12-05)

The approved plan was a stateful `/mcp/session` endpoint for `resources/subscribe`. Research changed it: rmcp 3.12's
latest MCP protocol, `2026-07-28`, removes sessions (SEP-2567; rmcp serves `2026-07-28` requests statelessly whatever
the session setting) and makes `resources/subscribe` legacy, replaced by `subscriptions/listen`
`{notifications: {resourceSubscriptions: [uri]}}`, whose notifications stream on that request's own response. rmcp's
stateless JSON mode falls back to SSE as soon as a handler emits a notification
(`streamable_http_server/tower.rs`, "the server falls back to text/event-stream so no message is lost"), and
`goat2-acp-mcp-bridge` already writes each SSE event to stdout as it arrives. So S2a needs no new endpoint and no
session state:

- Resource template `goat://threads/{threadId}/replies` (this machine's threads) on the existing stateless `/mcp`;
  the server now advertises `resources: {subscribe: true}`.
- `resources/read` returns `ThreadRepliesSnapshot {threadId, lastSeq, running, lastReply?: ThreadReplyWait,
  needsHuman?: {requestId, runId?}}` (`replies_snapshot`, by `ReplyWatch`'s rules).
- `subscriptions/listen`: the accepted filter keeps only replies uris (at most 32); `listen` checks each with
  `thread.read`'s authorization (any local thread for a thread grant; `orchestration:read` for a client token, also a
  read-only one), then sends `notifications/resources/updated` for each uri once its watches are in place (rmcp
  acknowledges before `listen` runs, so this closes the gap: the client rereads) and then on every `run.started`,
  `run.finished`, `request.opened` and `request.resolved` line of its thread (a burst coalesces), until the client
  cancels. A uri the caller may not read, or a thread this machine does not have, ends the listen with an error after
  the acknowledgment. The notification carries only the uri.
- Stdio: the bridge keeps `subscriptions/listen` streams apart from its request slots (at most 16 open, a 24 h bound
  instead of the 330 s request timeout), closes one when the client sends `notifications/cancelled` for it, and
  closes the open ones at end of input instead of waiting for them.
- Not in S2a: legacy `resources/subscribe` for clients on protocols before `2026-07-28` (that needs sessions, the old
  `/mcp/session` plan; dropped, coordinator 2026-12-05: no supported client needs it), remote threads (a peer would have to push).

Tests: `run_watch` `a_replies_snapshot_has_the_latest_answer_and_the_open_request`; contracts round trip
(`thread_replies_snapshot` fixtures, uri parser test); bridge `handoff_create_extends_request_timeout...` (listen
bound); `mcp_client_tokens` `outside_client_listens_to_a_threads_replies_resource` (real HTTP: capability,
templates, read, a read-only client's listen, foreign uri dropped, update on run end, error for an unknown thread).

Review round 1 (gpt-6.1-terra xhigh, thr_50a57e5a, CHANGES at 0fbfb18958): P1 an update between the acknowledgment
and the watch was lost; P1 bridge listens held request slots for a day, ignored cancellation and held end of input;
P2 run start and request resolution sent no update; P2 every read loads and scans the whole log. The P1s and the first
P2 fixed red-first (`outside_client_listens_to_a_threads_replies_resource` now expects the initial and the run-start
updates; `listens_have_their_own_bound_close_on_cancel_and_do_not_hold_eof`); the whole-log read is left for later
(P2, fix forward: an incremental snapshot needs the fold to keep the latest reply).

## S3: per-caller reply inbox

Who: outside MCP clients (client tokens). Every local `thread.send` from one registers its input (the send result says
`inbox: "watching"`, `"full"` past the bound, or `"unavailable"` without a `baselineSeq`). A keyed retry (same
`clientRequestId`) is answered by the MCP edge from its key store (in memory during the call, durable after it), so
it never reaches `thread_send`: the edge passes every answer of a keyed `thread.send` (fresh or replayed) through
`McpHost::refresh_send_inbox`, which watches the input again when nothing does (a host restart dropped the watch; the
watch replays the log from `baselineSeq`, so a reply that came meanwhile is filed) and sets `inbox` to where the reply
stands (`"delivered"` when it is already in the inbox), after checking the thread is still readable. `thread_send`'s own
keyed lookup (a store without the edge's record) does the same. Watching is idempotent per (client, thread, input): a
retry never files a second delivery while the first is kept. A watch is S1's reply
wait in a settle-only mode (`wait_reply_until`: it waits through open requests and an idle thread and ends only on the
run that consumes the input, a dropped input, the thread's deletion or the time to live). On a run end it files
`ThreadReplyDelivery {deliveryId, threadId, inReplyToInputId, outcome replied|failed, runId?, replySeq?, summary}`
(summary: the start of the final answer, 500 characters, or the reason) in that client's inbox. A watch never ends
silently while the client could still read it: a deleted thread files `failed` without `runId` ("the thread was
deleted ..."), and a log read that fails is retried (5 tries, backing off 2-16 s) before it files `failed` with the
error; only the time to live ends a watch without a delivery (the inbox has dropped it by then).

Identity: the caller identity the host derives from the token, `client:<tokenId>` (`Caller.thread_id` of an outside
client, as `attachment.pending_list` uses), never a string the caller chooses; one client never reads another's.

Reading: `thread.replies_inbox {afterDeliveryId?, limit?}` (effect `read`, scope `orchestration:read`) returns
`ThreadRepliesInbox {deliveries, nextAfterDeliveryId, pending, missed?}`. Reading changes nothing: the client passes its
last `nextAfterDeliveryId`, so a response lost on the way can be read again. Threads are refused (`not_allowed`): they
get their children's results as wakes and use `thread.wait`.

Cursor (review round 1 P1): a delivery id is the string `<epoch>-<n>`. `epoch` is 16 random hex characters chosen
when the host starts; `n` comes from one counter shared by every client, so an id is never given twice in a host run,
also when a client's inbox empties, is dropped and comes back (per-client numbers restarted at 1 there and hid new
replies behind an old cursor). A cursor with another epoch is from before a restart: the read starts from the beginning
and says `missed: true` (the old run's deliveries are gone). `missed: true` also says a delivery after the cursor was
dropped unread, by the 200-entry bound or by expiry: an emptied inbox stays remembered (its highest dropped number) for
one more time to live; when 1024 clients are reached such a remembered inbox makes room and its number joins a host-wide
floor, so a cursor behind it is told `missed` conservatively. A cursor that is not `<epoch>-<n>` is refused
(`invalid_params`).

Bounds (`goat2-host-api/src/api/reply_inbox.rs`, pure, unit-tested): time to live 1 h for watches and deliveries; 64
pending watches and 200 deliveries per client (the oldest is evicted); 1024 clients; at most 100 per read. In memory:
a host restart drops pending watches and deliveries.

Not in S3: sends with `host` (remote threads), and agent threads.

Tests: `reply_inbox` unit tests (own caller only, cursor reads change nothing, every bound, expiry; round 1:
`delivery_ids_never_restart_after_an_inbox_empties` failed on the per-client counter, then passes, with
`a_cursor_from_before_a_restart_starts_over_and_says_missed`, `an_unread_expired_delivery_is_missed` and
`watching_the_same_input_again_changes_nothing`);
`mcp_client_tokens` `outside_client_fetches_missed_replies_from_its_inbox` (real HTTP: send, run end, a later read
finds the delivery, cursor, other clients see nothing, a thread grant is refused) and
`outside_client_inbox_recovers_after_a_host_restart` (real host restart on the same data dir: the old cursor says
missed, the keyed retry watches again and refiles the reply once, a later retry says delivered, a malformed cursor is
refused, a deleted thread files a failed delivery).

Review round 1 (fresh gpt-6.1-terra xhigh, CHANGES): P1 cursor reuse after an emptied inbox or a restart (fixed above);
P2 a keyed retry neither re-registered nor reported the watch (fixed: retry path above); P2 a log read error forgot the
watch silently (fixed: retries, then a `failed` delivery). Noted, not changed: a revoked token's watches live until
their time to live (its credential can no longer read them); the worst case stays bounded by 1024 clients x 64 watches.
