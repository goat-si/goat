# Bot-to-bot conversations: one card, one result, one stop

## Goal

When a person gives a bot work and that bot asks other bots for help, the original conversation shows one card that says
who asked whom, why, and where it stands. The result comes back once. Bots cannot message each other without end. The
person can redirect or stop the whole exchange from the same place, on Web, Desktop, iOS and Android, across restarts
and across machines.

## Baseline & Audit Evidence

Baseline `e1b432fe3f` (`goat2`, 2026-12-25). Findings were read in the code at that commit.

| # | Finding | Where |
|---|---|---|
| E1 | Every admitted hand-off is marked internal, and a run that takes one becomes internal. Its answer never reaches a chat. | `crates/goat2-host-bot/src/bot/board_collab.rs` `prepare_from`, `bound` |
| E2 | A plain bot-to-bot `thread.send` from a person's run returns `Ok(None)`, so it has no hop, ring or crossing check. | same file, `prepare_from` |
| E3 | A send to another machine returns before `prepare`. | `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/thread_send.rs`, `crates/goat2-host-mcp-dispatch/src/mcp/remote_dispatch/remote_control.rs` |
| E4 | A message a person approves is delivered by the escalation module and never reaches `prepare`. | `crates/goat2-host-core/src/bot/escalation.rs` |
| E5 | `waitForReply` answers inside the sender's run. That run keeps hop 0, so counting by delivered inputs alone would never reach the limit. | `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/organize.rs` `attach_reply` |
| E6 | The actor looks for an earlier input only for some keys (`bot-wait:`, `pr-watch:`). Any other key can be accepted twice after a restart. The first version of this plan claimed the opposite. | `crates/goat2-host-core/src/core/actor/handle.rs` |
| E7 | A log line with an unknown `type` parses as `ParsedLine::Unknown`. | `crates/goat2-contracts/src/log.rs` |
| E8 | The mesh keeps remote thread cards, which name the kind and the bot. | `crates/goat2-mesh/src/remote.rs` `card` |
| E9 | `apps/web/src/app/BotChat.tsx` has 999 lines and the limit is 1,000. | file |
| E10 | The actor can interrupt one run by `runId` (`Msg::Interrupt`). It can withdraw queued watch wakes by key (`Msg::CancelWatchWakes`), which is the model for withdrawing a request. | `crates/goat2-host-core/src/core/actor/msg.rs` |
| E11 | Wakes from processes, waits and watches are plain system inputs with no sender. A usage-limit retry makes a new input id and key. | `crates/goat2-host-mcp-dispatch/src/mcp/extra_dispatch/process.rs`, `crates/goat2-host-core/src/core/actor/usage_limit.rs` |
| E12 | `waitForReply` needs the `history` permission, which is separate from `chats`. | `crates/goat2-host-mcp-dispatch/src/core/cross_thread_access.rs` |
| E13 | `run.finished` is written before the bot hook runs, so a waiter can answer before the hook. | `crates/goat2-host-core/src/core/actor/finish.rs` |
| E14 | `ReplyWatch` follows one input through declined steers, dropped inputs and resends to the run that consumed it. | `crates/goat2-host-api/src/api/run_watch.rs` |

Work class C4: wire and disk contracts, permissions, persisted state.

## Decisions

### D1. Visibility is stored apart from membership

`Flow.visibility` is `internal` or `conversation`. A stored flow without the field is `internal`. Only an internal flow
marks inputs and runs `InternalBoard`. A worker's report is internal only when its flow is.

If a run takes inputs of several flows and one is internal, the run is internal and its hand-offs belong to that flow. Its
hop is the highest of all inputs it took.

Conversation flows and their workers are stored in `<dataDir>/bot-exchanges.json`. Internal ones stay in
`bot-board-flows.json`. An older host treats every flow and worker it reads as internal and would hide the replies, so it
must never read a conversation one. If either file cannot be read, nothing is handed on, as today.

The rule that a run may not message another conversation of its own bot stays for internal flows only. Applying it to
conversation flows would take away something that works today.

### D2. A run's place is saved on its input

`input.accepted` gets an optional host-only `exchange` field with the exchange id, request id, hop and visibility. This is
the run's place. The target actor sets it when it accepts an input, so every path passes one point. No caller can supply it.

| Input | Place |
|---|---|
| A person's message | Root of a possible new exchange, hop 0. The id comes from the run, so workers started before the first hand-off already belong to it |
| A checked hand-off | The request made for it |
| A worker's first task and later messages | The place of the run that sent them |
| A worker's report | The place its task had |
| Usage-limit retry or resend | The place of the original input |
| Process, wait, watch, answer to a question, other host wake | The place of the thread's previous run |
| Routine a person created | Root, hop 0 |
| Routine a bot created, or one whose creator is unknown | The place of the thread's previous run |
| Bot message without a place, from an outdated machine or accepted before the update | Hop 1 of a new exchange |

Because a wake keeps the previous run's place, only a person can bring a bot back to hop 0.

**What counts as a hand-off.** Any send into a bot's conversation by a run whose place came from another thread or from an
exchange, whoever sends it. That includes a bot's worker and an ordinary thread. Messages between a worker and its direct
parent keep their current rules and carry the place along.

**Lost exchanges.** If an input names an exchange the ledger no longer has, its hand-offs are refused. A hop 0 place may
open a new one, because it leads back to a person. Exchanges with open requests are never evicted. When 256 are open, a new
one is refused.

**Paths that must pass the check.** Local `thread.send` with or without attachments, sends to another machine, approved
escalations, board posts (unchanged and internal), and sends by workers and ordinary threads. If no mesh card says what a
remote target is, the exchange data travels with the message and the receiving host decides.

### D3. The hop after a result

The next hop is 1 plus the highest of the run's own hop and the hop of any request this run sent that has settled. The host
derives it from stored requests, however the bot learned the answer. Requests sent in parallel keep the same hop. The fifth
hop is refused.

### D4. One result per request

**When a request settles.** `ReplyWatch` follows the request's own input in the target log, so a declined steer or a second
request in the same run cannot settle it with someone else's answer. When the run that consumed it ends, the request stays
open while that run has an open question or approval, a usage-limit retry, a wait, an open child request, or a worker of the
exchange still at work. The next run with the same request id then answers it.

Processes, pull request watches and schedules do not hold a request open. A development server or a watch that lasts a week
would hold back an answer the bot has already given.

| Ending | Request state |
|---|---|
| Run completed with an answer | `answered` |
| Run completed without one, failed, or was interrupted | `ended_without_answer` |
| Input cancelled in the queue, or steer refused | `not_sent` |
| Delivery unknown, held for a person to resend | `waiting_person` |
| Approval declined or expired | `not_sent`, `permission` |
| Target thread or bot deleted or archived | `not_sent` before a run took it, else `ended_without_answer`, `bot_unavailable` |
| Exchange stopped | `stopped` |

Host start replays the target log for every open request and applies the same table. That repairs a stop between
`run.finished` and the save.

**Returning it.** `return` is `none`, `owed`, `done` or `dropped`.

1. The end state, the answer and `owed` are written in one save.
2. Every reader takes the result through one step in the ledger: `waitForReply`, `thread.wait` on that input, a wait that
   moved to the background, and the automatic wake. The first one gets it. A waiter may take it before the hook has settled
   the request, and settlement then sends no wake.
3. A result taken inside a run is held in memory and saved as `done` when that run ends. If the host stops first, that run
   is lost as well, and the result is still `owed`.
4. The automatic wake is a new host-only actor message. The actor looks up its key in the thread log before it accepts, so
   a second send after a restart finds the first (corrects E6).
5. A message the target sends back to the asker counts as the result when its purpose is `handoff` or missing. It owes
   nothing itself. A `question` back is a new request with its own result and never settles the first one. `status`
   settles nothing. If the hop limit refuses such a message, the automatic wake still delivers the answer.

**Permission.** The host checks the asker's `history` permission when it delivers. Without it the asker gets the end state
and no text, as `waitForReply` already refuses it (E12). The private-output mark is carried from the target to the asker.
The result is framed as quoted material from the other bot.

### D5. Stop is decided in the target actor

1. Stop saves its flag. Admission reads the same ledger, so later hand-offs are refused.
2. The actor refuses an input whose exchange is stopped when it accepts it, and drops such inputs again before it writes
   `run.started`. Retries and wakes carry the place, so they are caught too.
3. Stop then sends one withdraw message to the actor of every thread in the exchange. The actor cancels queued inputs of
   the exchange and interrupts a run only when all its inputs belong to it. A run that also carries a person's message goes
   on, and its hand-offs are refused.
4. An input accepted just before the flag was saved is ahead of the withdraw message, so it is withdrawn. One that comes
   later sees the flag.
5. Workers of the exchange are stopped, and owed results are `dropped`. A late result is kept in the record and wakes
   nobody.
6. The state is `stopping` until every actor and machine has confirmed, then `stopped`.

No lock is held across an actor call or a network call. The run the person started is left alone and has its own stop
button. Ids of stopped exchanges are kept for 7 days, at most 1,024, so a late message cannot reopen one.

### D6. Continue and send again

Only an exchange stopped by the hop limit can continue. The request carries the `revision` on screen and is refused when it
is stale. It adds 4 hops, clears the refused request and wakes the bot whose hand-off was refused, at the refused place.
The limit of 64 requests cannot be extended.

A refused hand-off is stored as `not_sent` with its reason. The ring, crossing and 64-request checks ignore it. At most 16
are kept per exchange.

`resend` sends one `not_sent` or `delivery_unknown` request again with its original key, after every send check has run
again. The host keeps the full text in the exchange folder for that purpose, up to 24 hours. It is offered only when the
cause can go away (machine offline, bot unavailable, unknown delivery) and the message had no attachments. A message with
attachments shows the reason without the button.

### D7. States are derived in one place

Request states are stored. The exchange state is computed, first match wins.

| State | Rule |
|---|---|
| `stopping`, `stopped` | A stop is saved, and something is or is not still open |
| `waiting_person` | An open request's thread needs the person, or a send waits for approval |
| `active` | A request is queued, sent or working, or a return is owed |
| `limit_reached` | The hop limit refused the last hand-off |
| `attention` | The latest request to some bot is `delivery_unknown`, or `not_sent` for a machine, permission or availability reason, or its machine cannot report results. A ring or crossing refusal shows on its own row and does not count |
| `completed` | Everything else |

Time alone never settles a request.

### D8. The card is a log event

A new log event `bot_exchange.changed` in the original thread carries the whole `BotExchangeSummary`. The first one places
the card and later ones update it. It is written only when the summary changes, never for streamed text. This gives live
updates, reload, remote viewing and the last known summary after 24 hours through paths that exist. Older hosts and clients
skip it (E7).

Every summary names the sequence number of the first event, so the card has a fixed position when only part of the history
is loaded. `bot_exchange_list` returns open exchanges whose first event is not loaded. Agent-facing reads such as
`thread.read` leave the event out, because it can quote a hand-off the reading bot took no part in.

The place on `input.accepted` and an `exchangeId` on the stored `thread.send` row let clients fold those messages into the
card without guessing. Search still finds folded messages. When the ledger no longer has an exchange, a last summary that
says `active` is shown as `attention`.

### D9. Wire

Capability `bot_exchanges/1`, sent in host status. Frames `bot_exchange_list`, `bot_exchange_read` (pages of at most 50),
`bot_exchange_action` (`stop`, `continue`, `resend`) and `quote_source_resolve`. Actions need `clientRequestId`. They are person
actions on the app connection and are not agent tools. They are relayed to the machine that owns the exchange.

`thread.send` takes optional `purpose` (`question`, `handoff`, `status`) and `subject` (one line, 120 characters). Without a
purpose it is `question` with `waitForReply` and `handoff` otherwise. Text is redacted before it is cut. Ids, hop, machine,
bot and state come from the host only.

### D10. Other machines

Mesh capability `remote_dispatch.bot_exchange/1`. `SendThread` carries the exchange id, request ids, hop, limit, visibility,
purpose and external boundary only when the peer has it. New peer calls return a result and stop an exchange. They are
accepted only from the authenticated machine recorded on that request, and only when exchange, request and thread match
together.

- The larger hop wins when the message and the local record differ.
- A peer without the capability gets the first request only. The next one is refused with `remote_outdated`, and the card
  says that machine needs an update.
- A bot message without exchange data is hop 1 of a new exchange and uses up that machine's one allowed request. A machine
  that always leaves the data out is bounded only by 20 messages in 5 minutes.
- A refusal before anything was written to the peer is `not_sent`. A lost receipt is `delivery_unknown`.
- Messages are never sent again automatically. Owed results are, under their key, when the machine is back.

### D11. Quotes

The quote type belongs to the quote-reply work and is used as it is: `excerpt`, `messageId?`, `selectedText?`,
`authorLabel?`, `authorKind?`, `authorBotId?`, `sourceThreadId?`, `sourceMachineId?`. This work adds no second type. A quote
without `messageId` shows its excerpt and has no jump. `quote_source_resolve` checks read permission first and returns
nothing about a source the caller may not read. Stored author fields are display data and grant nothing.

### D12. Clients

Card order, merging, text keys, reason arguments and allowed buttons are computed in
`crates/goat2-client-core/src/domains/bot_session/exchange.rs`. iOS and Android draw that result. Web uses a TypeScript pair
held to the same JSON fixture and listed in `scripts/client-parity-pairs.json`. Rooms get a pair from the existing
`bot-roster-native.json` cases.

The collapsed card builds on `CrossThreadRow` and its native counterparts. The panel, rooms and source lookup load on demand.
Code moves out of `BotChat.tsx` before anything is added to it. No animation repeats.

## Where each state comes from

| # | Behaviour | Contract | Host writes it | Stored in | Client core | Shown in |
|---|---|---|---|---|---|---|
| 1 | Hop limit | `state`, `reason: hop_limit` | admission | ledger | `exchange.rs` | card, Continue |
| 2 | Ring, crossing, boundary | `not_sent` + reason | admission | ledger | reason key | card |
| 3 | Card with direction, purpose, reason, state | `BotExchangeSummary` | summary writer | thread log | merge, order | card |
| 4 | Result once | `answer`, `answered` | `returns.rs` | ledger, then log | result line | card, panel |
| 5 | Result after restart | place on `input.accepted` | replay at host start | thread log, ledger | none | card |
| 6 | Stop | `stopping`, `stopped` | `stop.rs` | ledger | allowed buttons | card, panel |
| 7 | Continue | `maxHops`, `revision` | `continue` | ledger | allowed buttons | card |
| 8 | Not sent, Send again | `not_sent`, `resend` | admission, remote send | ledger, kept text | reason key | card, Send again |
| 9 | Unknown delivery | `delivery_unknown` | remote send | ledger | reason key | card |
| 10 | Offline or outdated machine | `machine_offline`, `remote_outdated` | remote send | ledger | reason key, machine name | card |
| 11 | Needs the person | `waiting_person` | ask and approval hooks | derived | state key | card |
| 12 | Redirect | `bot` context record | `route_bot_target` | thread log | receipt line | target bar, receipt |
| 13 | Bot rooms | board frames | unchanged | board store | `rooms.rs` | rooms list |
| 14 | Quote source | `quote_source_resolve` | resolver | none | reason key | quote card |
| 15 | Visibility | `Flow.visibility` | admission | ledger | none | chat keeps replies |

## Build order

| Step | Scope | Gate |
|---|---|---|
| B0 | Failing tests for the ten cases in the specification, plus every row of the place table, every ending, and a restart between each pair of saves | Each fails for the stated reason |
| B1 | Contracts and generated types | contract drift tests |
| B2 | Visibility, admission, hop rule, returns, stop, continue on one machine | `goat2-host-bot`, `goat2-host` board and exchange tests |
| B3 | Other machines | `remote_dispatch_pen2` |
| B4 | Client core, FFI, TypeScript pairs | golden and parity tests |
| B5 | Web: card, panel, redirect, rooms, remote bots in `@`, approval notice | unit and browser tests, bundle check |
| B6 | iOS and Android, one to one | unit tests here, builds and captures on a Mac |
| B7 | Quote source, then people-only filter, usage, export | tests per item |

B7's quote part starts when the shared quote type is pushed. Everything before it does not depend on that.

## Plan audit

Round 1, independent reviewer (`claude-opus-5-6`, high), 2026-12-25, on `db9c8c608d`. FAIL with 2 P0, 9 P1 and 5 P2.

| Finding | Answer |
|---|---|
| P0-1 wakes, workers, retries, eviction and missing mesh cards start a new count | D2 rewritten, the place is saved on the input |
| P0-2 the automatic result skips the `history` permission | D4 Permission |
| P1-1 E6 was wrong, a restart could deliver twice | E6 corrected, D4 step 4 |
| P1-2 waits and the wake race | D4 steps 2 and 3 |
| P1-3 a question back was taken as the result | D4 step 5 |
| P1-4 the wrong run settles a request | D4, `ReplyWatch` by input |
| P1-5 requests settle too early | D4, accepted except for processes, watches and schedules, with the reason given there |
| P1-6 requests stay open for ever | D4 endings and replay at start |
| P1-7 the shared guard can deadlock | Guard removed, D5 |
| P1-8 runs can start after Stop | D5 step 2 |
| P1-9 Send again had no request | D6 `resend` |
| P2-1 to P2-5 | D1 file, D1 own conversation, D8 position, D8 agent reads, D7 `attention` |

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `goat/20dafff8` | This entry | Plan, revised after audit round 1 |

## Verification Proofs

NOT RUN: everything. No code is written yet.

## Open Gaps

- The shared quote type is not pushed yet.
- iOS and Android builds, tests and captures need a Mac and run after the pull request is open.
