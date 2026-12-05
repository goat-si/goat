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
- `returnReply`: include `replyText`, the run's final `assistant_message` (late items after `run.finished` do not
  count, as in the card fold), cut at 16 000 characters (`replyTruncated: true`; a body moved to a blob is cut too).

Reply shape (contract `ThreadReplyWait`, `goat2-contracts/src/thread_reply.rs`):
`{threadId, outcome, runId?, runOutcome?, inputId?, requestId?, replySeq?, replyText?, replyTruncated?, nextAfterSeq,
reason?, host?}`, `outcome` one of

| outcome | when | nextAfterSeq |
|---|---|---|
| `replied` | the awaited run finished `completed` | the `run.finished` seq |
| `failed` | it finished otherwise (interrupted, failed, cancelled, unknown), or the input was cancelled/refused | that line's seq |
| `needs_human` | a request is open on the awaited run (or, while the input is still queued, on the run it waits behind) | max(afterSeq, request seq) |
| `still_running` | the timeout passed (at most 60 000 ms); nothing stops | afterSeq (unchanged) |
| `idle` | nothing is running or queued and no run ended after afterSeq | the last seq read |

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
60 000 like `timeoutMs`, and its outer guard on a remote reply wait is 60 s + 95 s (handshake up to 30 s plus the 60 s
answer margin); the host bounds every step itself.

Remote: `thread.wait` in reply mode with `host` goes over Pen 2 as `PeerRpcBody::WaitThread`, sent only to a peer
that advertises `remote_dispatch.wait_reply/1`; the RPC deadline is the wait plus GOAT 1's 60 s answer margin. An
older peer: `remote_outdated` with a note to update it or read the thread with `thread.read`; a plain
(non-reply) remote wait keeps today's `not_supported` refusal, now naming the reply arguments. `baselineSeq` from
an older peer is absent, and `waitForReply` then answers `replyUnavailable`.

Tests: pure `ReplyWatch` unit tests (`goat2-host-api`), host tests for each argument (`afterSeq`, `inputId`,
`returnReply`, `waitForReply`) including "two callers, each gets the reply to its own input", contract round trip,
peer capability gate, two-host remote wait.

## S2: replies resource (planned)

`goat://threads/<threadId>/replies` with `resources/subscribe` -> `notifications/resources/updated` on run end
and on a new open request, over stdio and Streamable HTTP, scoped by the `thread.read` authorization. Design after
S1 lands, from what the MCP server crate (rmcp) supports today.

## S3: per-caller reply inbox (only if S1 and S2 land cleanly)

Keyed by the MCP client identity GOAT already has (token / client id), short TTL, bounded:
`{deliveryId, threadId, inReplyToInputId, replySeq, summary}` for a reconnecting session.
