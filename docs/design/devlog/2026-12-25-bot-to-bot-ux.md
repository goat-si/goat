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
| E15 | A `completion` process ends after 30 minutes by default and 2 hours at most, and sends one final wake. A `monitor` process ends after at most 30 minutes. | `crates/goat2-host-kit/src/process_bg.rs` |
| E16 | The run id is made after the input is accepted. | `crates/goat2-host-core/src/core/actor/begin_run.rs` |
| E17 | A board post by a thread that is not a bot conversation always opens a new flow at hop 0, and the record of who wrote a post is kept in memory only. | `crates/goat2-host-bot/src/bot/board_collab.rs` `admit_board_wake`, `note_post` |
| E18 | A child result can go to the parent's board, or be recorded without waking the parent. | `crates/goat2-host-core/src/core/actor/finish.rs` |
| E19 | Normal inputs of a thread are written by one function in its actor. | `crates/goat2-host-core/src/core/actor/accept.rs` |
| E20 | A wake for a satisfied `board.wait` never looks up who wrote the post and opens hop 0. A refused post that also answers a wait falls back to hop 0. A board wake on another machine is a plain system input. | `crates/goat2-host-bot/src/bot/board_collab.rs` `admit_board_wake`, `crates/goat2-host-core/src/mcp/remote_dispatch/board_rpc.rs` |

Work class C4: wire and disk contracts, permissions, persisted state.

## Decisions

### D1. Visibility is stored apart from membership

`Flow.visibility` is `internal` or `conversation`. A stored flow without the field is `internal`. Only an internal flow
marks inputs and runs `InternalBoard`. A worker's report is internal only when its flow is.

If a run takes inputs of several flows and one is internal, the run is internal and its hand-offs belong to that flow. Its
hop is the highest of all inputs it took.

Each conversation flow is one file, `<dataDir>/bot-exchanges/<exchange id>.json`, with its requests, its places and its
workers. One change rewrites one small file, synced and then renamed, so a request and its place are saved together.
Internal flows stay in `bot-board-flows.json`. An older host treats every flow and worker it reads as internal and would
hide the replies, so it must never read a conversation one. If a file cannot be read, nothing is handed on in that exchange.

The rule that a run may not message another conversation of its own bot stays for internal flows only. In a conversation
flow such a message is allowed, as today, and counts as a hand-off.

### D2. Every piece of work remembers where it came from

A place is one of two things. Both hold an exchange id and the hop reached so far.

- A **root place** says that a person started this work. The exchange id is made from the person's input id. The exchange is
  created only when the first hand-off happens.
- A **request place** says that this work serves one request. It also holds the request id and the visibility.

**The rule behind the table.** A hop never goes down from cause to effect. Whatever a run causes gets at least the hop that
run has reached, and that is the highest of its own hop, the hops of all inputs it took, and the hop of every request it
sent that has settled. Only a person's message, or a routine a person set up, starts at 0. The table says which exchange and
which request a new piece of work belongs to. Its hop always follows this rule.

**Refused unless known.** The actor that accepts an input (E19) looks for its recorded cause. If there is none, the run
works and answers as usual, but it cannot hand anything on until a person writes. A route this plan has missed therefore
ends, and does not start a new count.

**A budget for the whole exchange.** The limit of 64 counts every message between different participants, also one that a
hop rule treats wrongly. It is counted at the same place and is never reset except by a person's message, which starts a new
exchange. The hop limit is what a person normally sees. The budget makes sure that no chain can go on without end.

**How it is set.** The host records the place in the ledger under the thread and key of the coming input, or under the kind
and id of the work, before that input or work is created. This is the way internal marks already work. The target actor
looks it up when it accepts the input and writes it to a host-only `exchange` field on `input.accepted`. No tool, client or
peer argument can set it, and the callers' input type does not change.

| Input | Place |
|---|---|
| A person's message | Root |
| A checked hand-off | The request made for it |
| Any other agent message, including the first task of a worker or launched thread and a message to an ordinary thread | The place of the sending run |
| A worker's report, a remote completion | The place its task had, with the hop the reporting run reached when that is higher |
| The automatic wake with a result | The asker's own place, root or request, raised to the hop of the settled request |
| Wake from a process, wait or pull request watch | The place saved when that work was created |
| Any wake a board post causes, a satisfied `board.wait` included | Internal, at 1 plus the higher hop of the author and the woken thread. A wait that times out keeps the waiter's place |
| Routine | One made by a person, or in a run a person started, is a new root each time it fires, with its own exchange. Any other keeps the place saved when it was created |
| Usage-limit retry, resend, continuation, answer to a question | The place of the input it continues |
| Bot message without a place, from an outdated machine or accepted before the update | Hop 1. All such messages from one sending thread share one exchange and its budget until a person writes |
| Host wake without a record, for example from before the update | None. The run cannot hand on |

A test lists every call that sends a wake or a message into a thread, so a new kind without a place is noticed. Another test
builds random chains from all rows and checks that no hop goes down.

Request places live in the exchange's file and go with it. An exchange keeps at most 1,024 of them, and past that its
hand-offs are refused. A root place is written on its input. For a process, wait, watch or routine the place, root or
request, is saved in `<dataDir>/bot-places.json` and removed with that work, so it outlives the exchange. If the exchange
is gone by then, the work cannot hand on. If the place cannot be saved, it counts as unknown.

**A run with several inputs.** An internal place wins (D1). Otherwise the request place with the highest hop decides where
the run's hand-offs belong, also when a person's message is in the same run. A person's message that starts its own run
is a root again. Each request in the run is still settled by its own input. Work that such a mixed run starts keeps the
person's root place beside the request place. Stop takes away only the request place, so the person still gets the result.

Internal and conversation work never share a run. An internal input is not steered into a run with a person's message, a
bot's request or a result, and none of these is steered into an internal run. It waits in the queue, and a new run does not
take both kinds at once. Otherwise one internal input would hide the answer of the whole run.

**Who takes part.** A bot's conversation counts as that bot. A worker, and any other thread a bot started, counts as the
bot that started it. An ordinary thread counts as itself, by thread id. Two conversations of one bot are told apart by
thread id. The ring and crossing checks compare these participants.

**What counts as a hand-off.** Every agent message between two different participants counts when one of them is a bot,
whatever kind of thread receives it. A message to another bot's worker therefore counts. Messages between a bot and the
threads it started do not, so a bot can coordinate its own work as today. Messages between two ordinary threads are not
part of this change. The first hand-off of a run a person started is hop 1.

**Where the card goes.** The card is in the bot conversation where the exchange started, or in the conversation of the bot
whose worker started it. An exchange that starts in an ordinary thread is counted and limited, but it has no card. That
thread keeps the rows of #7148, and a refusal is answered to the sending run with its reason.

**Lost exchanges.** If a request place names an exchange the ledger no longer has, its hand-offs are refused. A root place
whose exchange has aged out opens a new one with a new id. If its exchange was stopped, its hand-offs are refused and the
person's next message starts a new one. Exchanges with open requests are never evicted. When 256 are open, a new one is
refused.

**Paths that must pass the check.** Local `thread.send` with or without attachments, sends to another machine, approved
escalations, board posts, and sends by workers and ordinary threads. If no mesh card says what a remote target is, the
exchange data travels with the message and the receiving host decides.

**Board posts.** Work from a board stays internal, whoever wrote the post. A post by a run that has a place continues the
count. It opens an internal flow at the next hop, and that flow records the exchange it continues. The same holds for a post that
satisfies a wait. A refused post never falls back to hop 0. If it also answers a wait, the waiter is still woken, and that
run cannot hand on. Stop reaches it, and no
text from it is shown in the conversation. This holds for workers and ordinary threads too. Only a post by a run without a
place opens a flow at hop 0, as today. The place of the author is saved with the post, so a restart cannot lose it (E17).

**One asker per run (since host review, round 4).** Visible work in one run is for one asker, besides what a person writes to it.
Work for another asker waits for the next run, and so does the result a person waits for while a run works for a bot. The asker is
the conversation that made the request in that exchange. An answer goes on with the work its request was made for. So an answer,
a count and a stop never reach another exchange, and no code has to divide a shared run. Several requests of one asker still share
a run, and what that run sets up holds all of them open.

### D3. The hop after a result

The next hop is 1 plus the hop the run has reached (D2). The host derives it from stored requests, however the bot learned
the answer, so a root place does not stay at 0 after a result came back. Requests sent in parallel keep the same hop. The
fifth hop is refused.

### D4. One result per request

**When a request settles.** `ReplyWatch` follows the request's own input in the target log. When the run that consumed it
ends, the request is held while any of these is open for the same request id, in whichever run it began.

- a run that carries the request, from its start to its end
- an input that carries the request and is queued, or a wake for it that is still being delivered
- a question or an approval
- a usage-limit retry or a wait
- a child request, or a worker
- a `completion` process, until its wake has been accepted or given up
- a task on another machine, until its completion has been reported

The test runs when a run ends and again whenever one of these closes, so a worker whose result wakes nobody cannot leave the
request open (E18). The answer is the one from the last run of the request that gave one. A thread started with
`thread.launch` is separate work and does not hold the request. An unrelated wake cannot settle it, because the test looks
at the request and not at one run. `monitor` processes, pull request watches and routines do not hold a request. They can go
on long after the answer.

| Ending | Request state |
|---|---|
| Run completed with an answer | `answered` |
| Run completed without one, failed, or was interrupted | `ended_without_answer` |
| Input cancelled in the queue, or steer refused | `not_sent` |
| Delivery unknown, held for a person to resend | `waiting_person` |
| Approval declined or expired | `not_sent`, `permission` |
| Target thread or bot deleted or archived | `not_sent` before a run took it, else `ended_without_answer`, `bot_unavailable` |
| Sent to a machine that cannot report results | `sent` with `remote_outdated`. This is final and does not count as open |
| Exchange stopped | `stopped` |

While a machine that owes a completion cannot be reached, the request stays open and the exchange shows `attention` with the
name of the machine.

Host start replays the target log for every open request and applies the same table. A process that did not survive the
restart no longer holds anything.

**A message back to the asker.** The target may answer with `thread.send` before its run ends.

| Purpose | Effect |
|---|---|
| `answer` | Is the result and settles the request at once, by one route only (see step 3) |
| `question` | A new request with its own result. Never settles the first one |
| `status` | Delivered as a note, settles nothing |
| `handoff` or missing | Is the result if the request settles at the end of this run and the run used no other tool after sending it. Otherwise it was a note, and the final answer is the result |

`answer` is a fourth purpose that the specification does not have. Without it, "Started, I will report" would be returned
as the result, or a real answer would be sent twice. An `answer` owes no result itself. If the hop limit refuses it, the
automatic wake delivers it.

The text of an `answer`, and of one the hop limit refused, is first written to the target's own log as a host-only event.
The ledger refers to that line, so the text survives a restart before the tool call has ended.

**Returning it.** `return` is `none`, `owed`, `done` or `dropped`.

1. The end state, a reference to the answer and `owed` are written in one save.
2. `waitForReply` registers its waiter before the message is sent, and `thread.wait` on that input registers when it
   starts. Settlement offers the result to a live waiter first and sends the automatic wake only when there is none.
3. The ledger picks one route for each result in a single step. With a live waiter, the result goes through the waiter and no
   input is made, also for an explicit `answer`. The sender's receipt then says that a waiter took it. Without one, the
   input is the return. If a message was already accepted as an input and turns out to be the result, a waiter is released
   with its input id and no text.
4. While the request is held, a reader gets "still working" and nothing is taken.
5. A wait that moves to the background gives up its claim. The automatic wake delivers, and the separate background wake is
   not sent for exchange requests.
6. Before a result is handed to a run, the id of that run is saved with `owed`. It becomes `done` when the run ends. Host
   start reads the asker's log. If that run finished there, the result is `done`. If the restart cut the run off, it is
   `owed`. Any failed delivery also puts it back to `owed`.
7. The automatic wake is a new host-only actor message. The actor looks up its key in the thread log before it accepts, so
   a second send after a restart finds the first (corrects E6).

**Permission.** The host checks the asker's `history` permission when it delivers. Without it the asker gets the end state
and no text, as `waitForReply` already refuses it (E12). The external boundary is checked for the return as for any message.
An answer from an external bot to a bot that serves its owner is therefore delivered as an end state without text. The
private-output mark is carried from the target to the asker. The result is framed as quoted material from the other bot. The
ledger keeps a reference and no answer text. The card's one line is redacted before it is cut, and left out when the target
thread holds private connector output.

### D5. Stop is decided in the target actor

Stop works on request places only. Work with a root place belongs to the person. It loses its hand-offs in this exchange
and otherwise goes on, retries included. It has its own stop button.

1. Stop saves its flag. Admission reads the same ledger, so later hand-offs are refused.
2. The actor refuses an input with a request place in a stopped exchange when it accepts it, and drops such inputs again
   before it writes `run.started`. Retries and wakes carry the place, so they are caught too.
3. Stop then sends one withdraw message to the actor of every thread that has a request place in the exchange. The actor
   cancels such inputs in the queue and interrupts the run by its id when all its inputs have one. A run that also carries
   other work goes on, and its hand-offs are refused.
4. An input accepted just before the flag was saved is ahead of the withdraw message, so it is withdrawn. A run between its
   start check and `run.started` is interrupted by the same message, which is handled next.
5. Workers and `completion` processes are stopped when they were started by a run that worked only for the exchange. One
   started in a run that also carried a person's message goes on. Owed results are `dropped`. A late result is kept in the
   record and wakes nobody.
6. On another machine the peer saves a stop marker, bound to the authenticated sender, before it confirms. It does so also
   for an exchange it does not know, so a message that arrives after the stop is refused. The sender repeats the stop when
   a receipt arrives late. The peer then does steps 1 to 5 itself, passes the stop on to every machine it sent work of this
   exchange to, and confirms only when they have confirmed. If a second machine asks a peer that is already stopping, the
   peer answers at once that the first one is waiting for it, so a circle of machines cannot wait for itself.
7. The state is `stopping` until every actor and machine has confirmed, then `stopped`. A run may still be ending while it
   says `stopping`. Once it says `stopped`, no run that works only for the exchange exists and none can start.

No lock is held across an actor call or a network call. Ids of stopped exchanges are kept for 7 days, at most 1,024. Markers
from one machine for unknown exchanges are limited to 256.

### D6. Continue and send again

Only an exchange stopped by the hop limit can continue. The request carries the `revision` on screen and is refused when it
is stale. It adds 4 hops, clears the refused request and wakes the bot whose hand-off was refused, at the refused place.
The limit of 64 requests cannot be extended.

A refused hand-off is stored as `not_sent` with its reason. The ring, crossing and 64-request checks ignore it. At most 16
are kept per exchange.

`resend` sends one `not_sent` or `delivery_unknown` request again with its original key, after every send check has run
again. It is offered only when the cause can go away (machine offline, bot unavailable, unknown delivery) and the host
still has the text. Otherwise the card shows the reason without the button.

The host keeps the full text of such a request in `<dataDir>/bot-exchange-text/`, with folder mode 0700 and file mode 0600
like the approval store.

- It is deleted when the request is sent or stopped, after 24 hours, and when either thread or bot is deleted.
- It is not kept when the sending thread holds private connector output, when redaction would change the text, or when the
  message had attachments.

### D7. States are derived in one place

Request states are stored. The exchange state is computed, first match wins.

| State | Rule |
|---|---|
| `stopping`, `stopped` | A stop is saved, and something is or is not still open. A machine that cannot confirm a stop keeps it at `stopping` |
| `waiting_person` | An open request's thread needs the person, or a send waits for approval |
| `active` | A request is queued, sent or working on a machine that can be reached, or a return is owed |
| `limit_reached` | The hop limit or the 64-request limit refused the last hand-off. The second has its own reason `request_limit` and no Continue |
| `attention` | The latest request to some bot is `delivery_unknown`, or `not_sent` for a machine, permission or availability reason, or its machine cannot report results. Also when every open request waits for a machine that cannot be reached. A ring or crossing refusal shows on its own row and does not count |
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
`bot_exchange_action` (`stop`, `continue`, `resend`) and `quote_source_resolve`. `bot_exchange_targets` lists the bots a
person can redirect to or mention, with machine, connection, and whether sending is possible, needs approval, or is refused
and why. It is a preview, and the checks at sending decide. Actions need `clientRequestId`. They are
person actions on the app connection and are not agent tools. They are relayed to the machine that owns the exchange.

`thread.send` takes optional `purpose` (`question`, `handoff`, `status`, `answer`) and `subject` (one line, 120
characters). The first three are from the specification and `answer` is added (D4). Without a purpose it is `question` with
`waitForReply` and `handoff` otherwise. Text is redacted before it is cut. Ids, hop, machine, bot and state come from the
host only.

### D10. Other machines

Mesh capability `remote_dispatch.bot_exchange/1`. `SendThread` carries the exchange id, request ids, hop, limit, visibility,
purpose and external boundary only when the peer has it. New peer calls return a result and stop an exchange. They are
accepted only from the authenticated machine recorded on that request, and only when exchange, request and thread match
together.

- The larger hop wins when the message and the local record differ.
- A machine reports its onward requests, their states and refusals to the machine it got the request from, up to the owner
  of the exchange. The card can then show them.
- The private-output mark travels with messages and results in both directions.
- Board calls and board wakes between machines carry the place as well. Without it, the woken run cannot hand on.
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
| B0 | Failing tests for the ten cases in the specification, plus every row of the place table, every ending, a restart between each pair of saves, and `TurnThreadCards` in an ordinary thread | Each fails for the stated reason |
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

Round 2, the same reviewer, 2026-12-25, on `454996d650`. FAIL with 1 P0 and 7 P1 open. 11 of the 16 earlier findings were
resolved.

| Finding | Answer |
|---|---|
| N0, N6 messages through ordinary threads and the first hand-off had no rule | D2 table, counting rule and participants |
| N1 a wake took the place of an unrelated run | D2, the place is saved when the work is created |
| N2 Stop reached the person's own run | D2 root and request places, D5 |
| N3 an interim answer could replace the real one | D4 settle test by request, D4 step 3 |
| N4 a result could be lost or miss its waiter | D4 steps 2, 4 and 5 |
| N5 a remote stop could overtake the message | D5 step 6 |
| N7 processes must hold a request | Accepted for `completion`. The reason given in the second version was wrong (E15) |
| N8 the run id does not exist yet | D2, the id comes from the person's input id (E16) |
| N9 requests to outdated machines fill the ledger | D4 endings |
| N10 kept text | D6 rules, D4 keeps a reference only |
| N11 an acknowledgement became the result | D4 message back to the asker, purpose `answer` |

Round 3, a new reviewer (`claude-opus-5-6`, high), 2026-12-25, on `3166646422`. FAIL with 1 P0 and 7 P1. All were
confirmed in the code. The specification allows three rounds, so a further round needs a decision.

| Finding | Answer |
|---|---|
| P0-1 loop through board posts of workers and ordinary threads | D2 board posts |
| P1-1 the place after a result was undefined | D2 rule and table, D3 |
| P1-2 a worker's report lowered the hop | D2 rule and table |
| P1-3 interim text or no settling at all | D4 list of holders, test runs again when one closes |
| P1-4 second delivery after a restart | D4 step 6 |
| P1-5 an explicit answer arrived twice | D4 step 3 |
| P1-6 the return skipped the external boundary | D4 Permission |
| P1-7 Stop did not reach a third machine | D5 step 6, D10 |
| P2 size of the records, routines, mixed runs, request limit, preview of targets, private mark | D1, D2, D5 step 5, D7, D9, D10 |

Found while checking P0-1: a board post by a bot in a visible conversation would have taken over that visibility. D2 keeps
board work internal.

Approved by the coordinating thread on 2026-12-25: the purpose `answer`, and no card for exchanges that start in an ordinary
thread, on the condition that `TurnThreadCards` there does not change. A test in B0 holds that condition.

Round 4, the reviewer of round 3, 2026-12-25, on `7c17b2d1c2`, one extra round approved by the coordinating thread. FAIL
with 2 P0 and 5 P1. Six of the eight findings of round 3 were closed.

| Finding | Answer |
|---|---|
| N1 loops through `board.wait` and boards on other machines | D2 table and board posts, D10 |
| N2 loop through the workers of two bots | D2 participants and hand-offs |
| N3 the test ran during an active run | D4 list of holders |
| N4 the text of an `answer` could be lost | D4, text written to the log first |
| N5 work outlived its place | D2, places in `bot-places.json` |
| N6 Stop discarded a person's result from a mixed run | D2 run with several inputs |
| N7 one internal input hid a normal reply | D2, kinds of work never share a run |

Every round found one more route that an earlier list had missed. D2 now refuses a run whose cause is not known and gives
each exchange one budget, so a missed route is a wrong refusal and no longer an endless loop.

Decision by the coordinating thread, 2026-12-25: Contracts, Host and Client-Core start on this version without a fifth plan
audit. Failing tests come first for the seven findings of round 4, the reviewer's ten invariants and random chains against
the budget. A new reviewer must find 0 P0 and 0 P1 in that code before work on the web, iOS and Android screens starts.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `goat/20dafff8` | This entry | Contracts and host in work |

## Verification Proofs

Phase B, contracts and host, on Linux. The counts are from runs on 2026-12-25.

| Slice | Failing first | Result |
|---|---|---|
| Visibility apart from counting | A run that took work of a conversation became internal | 11 ledger tests and 11 `board_bot_collab` tests pass |
| Limit on plain `thread.send` | Fifth send, repeated `waitForReply`, workers of two bots, board work from a conversation | All pass. One older assertion said that such a send passes unchecked. It now holds the count, the missing internal mark and the boundary |
| One result per request | No result, a second result after a wait, a remark in place of the answer, interim text | 8 of 8 `bot_exchange` tests pass, also in 15 repeated runs |
| Origin of each run | A host wake, a worker and a restart each started at the first hop again | 11 of 11 `bot_exchange` tests, 12 ledger tests and 11 `board_bot_collab` tests pass |
| One exchange per person's message | Waits, commands and pull request watches could not hand on, and a chain of waits would have got a fresh budget each time | 17 of 17 `bot_exchange` tests and 14 ledger tests pass. 574 tests of the bot services crate passed at this step |
| Boards and ordinary threads | Six tests. A board wake began at hop 0, messages through an ordinary thread had no limit, and a wait that timed out hid the bot's answer | 23 of 23 `bot_exchange`, 14 ledger, 11 `board_bot_collab` and 13 `board_mcp` tests pass, Clippy is clean on the changed crates |
| Hidden and visible work | One hidden message steered into a run hid the answer the person was waiting for | The hidden message waits for its own run. 397 `core_behaviour` and 127 `bot_runtime` tests pass |
| Card, Stop, Continue | Eight tests on the card, its place, Stop, Continue and the three frames | 32 of 32 `bot_exchange` tests passed at this step. Clippy is clean on the whole workspace. Contracts, client core and thread store suites pass |
| Other machines | Hop five reached the other machine, and results and Stop did not cross | 9 exchange tests in `remote_dispatch_pen2` at this step, 160 of 160 in the file now. They cover an older machine, a sleeping one, a lost receipt, a restart with a result owed, `waitForReply` and Stop over a circle of three machines |
| Launched threads | A bot woken by the end of a thread it had launched got `unknown_origin` when it asked another bot | Passes for a launch on this machine and on another |
| Old exchanges | None written first. The gap was found while reading the plan again | A request that is open for two days still brings its result, and the card of a forgotten exchange has no buttons |
| When a request is answered | A background command, a wait and a queued wake let an interim word pass for the result, and an explicit answer was not noticed until the run ended | 40 of 40 `bot_exchange` tests pass |

Tests that failed in long runs and what was found.

- Two `headless_browser_host_tests` fail with and without the limit on this machine.
- `auto_hub_idle_passes_send_no_heartbeats` also fails without the results slice, once in 8 runs.
- The `offload` tests also fail on `goat2` without this work. In full runs of the crate, one after the other, 1 of 5 runs
  failed there and 1 of 5 failed here. The message is "Its work did not end in time".
- `auto_hub_standby_is_off_until_a_person_turns_it_on_with_three_voters`, one stall monitor test and
  `a_silent_session_gets_the_55s_fixed_line` failed once each in long runs and passed when they were repeated. The last one
  waits a fixed half second.

Built differently from the plan. The place of an input is stored in the ledger by the hook that sees every accepted
input, and not in a new field of `input.accepted`. A stop between the two writes leaves the origin unknown, so hand-offs
are refused.

Decided while building.

- An ordinary thread whose run has no known cause may still ask a bot. All such work since a person last wrote there shares
  one exchange, one hop count start and one budget of 64. A refusal would have stopped threads that coordinate others.
  A bot's conversation and a bot's worker stay strict and hand nothing on.
- The place of a board wake does not travel to another machine. The woken bot can work and answer, and cannot hand on.
  This replaces the line in D10 that carries it.
- A post that a limit refused still wakes a thread that waits for it, at most up to hop 8. After that the wait ends without a
  wake, so two bots cannot keep waking each other.
- The 64-request limit has its own reason, `request_limit`.

Whole `goat2-host` suite, one run on 2026-12-26 before the last two small edits. Two files failed.

- `part2_mcp_events_policy_sandbox` needs the `goat2-sandbox` helper to be built first. With it, all 6 tests pass.
- `uninstall_keepalive` fails in one test, also when repeated. The purge finds a folder `artifact-shares` that is missing from
  its list of known names. This work does not touch that folder or that list. The test was not run on `goat2` alone.

Also decided while building.

- An `answer` that reaches a run waiting for the reply is delivered as a message. The waiting call then says so and repeats
  nothing. D4 step 3 delivers it through the waiter.
- All exchanges are in one new file, `bot-exchanges.json`, and not in one file each as D1 says. An older GOAT does not know
  the file, so it cannot read a visible exchange as hidden. Its own `bot-board-flows.json` is read once and never written.
- An exchange with an open request is kept for up to 90 days, any other for one day. The card of a forgotten one keeps its last
  state and loses its buttons. D8 asked for `attention`, which would have called finished work a problem.
- The card leaves out the link to the quoted answer until the quote type of pull request 7404 is on `goat2`. Its fields are the
  ones in D11, and the exchange already holds what is needed to fill them.

Other machines, built differently from D10.

- A machine tells the end of each request to the machine that asked. It does not pass on the list of its own further requests,
  so the card shows the direct requests of its machine only.
- The ring check looks at one machine. Work that goes round over several machines ends at the fourth hop.
- When a thread of another machine posts on a board, the woken bot may hand work on only if it launched that thread.
- Each machine counts the 64 requests of its own part.
- Stop on a machine with an older GOAT stays at `stopping` with the reason `remote_outdated`, because nobody can confirm it.
- The text of a message that did not arrive is kept for Send again only when it holds no secret, has no attachments, and the
  thread holds no private connector output.

Next: the independent review of contracts and host, then client core and the screens.

Whole `goat2-host` suite on 2026-12-26 at `87d5f7fc3a` plus lint fixes: 2286 tests in 200 files passed and two failed.
`uninstall_keepalive` passes since `goat2` was merged. `phone_ws` fails in one test because `goat2` added the capability
`ui_thread_control.set_project/1` to the phone hello (#7376) and not to the test. This work does not touch either.

NOT RUN: ratchets after these slices, the whole `goat2-host` suite after the merge of `goat2`, and everything on web, iOS and
Android.

### Host review, round 1

An independent review of contracts and host at `62cf757847` found 2 P0 and 12 P1, 13 of them with a test. All are changed in
`2832366c3f`.

| Finding | Change |
|---|---|
| Routines a bot makes start a new count at every firing | A routine keeps the place of the run that set it up, also on another machine. A person's request starts it afresh |
| A reply is hidden after a forgotten exchange of another machine | The id of an exchange says whether a person could see it |
| Engine continuations have no place | They go on from the run before |
| A usage limit settles the request | A limited thread keeps it open |
| A request stays open when a note or a further request closes late | A closed request looks at the one it was made for. Notes hold nothing back |
| A wait in the background brings the result twice and cannot ask a bot | The result comes once, by its own wake. Any other background wait keeps the place of its run |
| A result read on another machine is lost after a restart | It is taken for good only when the reading run ends |
| A lost receipt further on holds the answer back | A request with an unknown receipt holds nothing back |
| A restart inside Stop blocks the queue | The host finishes a stop that was cut short |
| Stop ends a worker the person's own message started | Such a worker goes on, and its report counts as the person's work |
| A deleted conversation leaves the request open | The request ends without an answer. The same holds for an archived one that had not started |
| The card commands are refused between machines | They are on the list of allowed frames |
| `thread.read` shows agents the card | The lines are left out |
| An approved message skips the exchange | The limits are checked before the person is asked and again when they approve. It then has a card, a result and a Stop |

The contract gained `result` on a request (one line without secrets, and where the whole answer is) and `inputIds` on the card line.
A target that holds private connector output gives no line.

Verified on `2832366c3f`. `bot_exchange` 65 of 65, `remote_dispatch_pen2` bot exchange tests 14 of 14, `board_bot_collab` 11 of 11,
`core_behaviour`, `bot_runtime`, `mcp_schedule` and `board_cycle08` without a failure, Clippy with `-D warnings` clean on the changed crates.
22 of the new tests were also run against the source of `6ba0563b90` and fail there.

Failures seen. Two `headless_browser_host_tests` fail on this machine, on `6ba0563b90` too. Two Pool tests of `goat2-host-bot` failed
once in a full run and pass alone.

NOT RUN: `check:parity` and `check:ratchets` to a green end, because the exchange commands have no screen yet.

### Host review, round 2

A second independent review at `2832366c3f` found 3 P0, 4 P1 and 4 P2, and called 13 of the 14 findings of round 1 closed. Two of
the P0 came from the changes of round 1. All eleven are changed in `fabe3f8270`.

| Finding | Change |
|---|---|
| P0. A routine and a background command start a new count at every firing | Only a message a person wrote in the run itself makes a routine theirs. A run that is started now always counts with the run that started it |
| P0. An answer is hidden when board work ran before the engine went on | When a visible run can also be the cause, the answer is shown and nothing is handed on |
| P0. Board work that changes a routine hides its answers | The routine of a person stays visible, whoever changes it |
| P1. `thread.wait` with only an input id loses the result | The wait takes the result only when it asked for the text |
| P1. Stop ends a run that also works for another exchange | The run goes on, and stands in the other exchange from then on |
| P1. A person's routine cannot ask a bot any more | A change by a bot holds for the next firing only, except a new schedule. A refused change stores nothing. A call to another machine says whether a person asked |
| P1. A stopped exchange opens again a day later | The host remembers the stop while saved work still leads there |
| P2. A wait by thread brings the result twice | It takes the result when one request is open and the reply is about it |
| P2. An archived bot at its usage limit leaves the request open | An archived conversation ends the request at once |
| P2. The card quotes a private answer that the bot sent back itself | The line is left out |
| P2. The place of a refused or joined "run now" stays | It goes when the call is over |

Known limits.

- The engines do not say which run began the work they go on with, so the host takes the last run. Stop can therefore take back
  engine work of a person when a run for a bot came after it.
- A bot that gives a person's routine a new schedule ties all its later firings to that exchange.

Verified on `fabe3f8270` plus one removed import. The whole `goat2-host` suite gave 2361 passed and 4 failed in 210 files.
Three of the four need the `goat2-sandbox` helper and pass once it is built. The fourth, in `phone_ws`, is corrected on `goat2` by
#7407. The suites of the six changed crates gave 3525 passed and 2 failed, the two headless browser tests named above. Clippy
with `-D warnings` is clean. The reviewer ran the new one-machine tests three times against `2832366c3f`, where the ones for its
findings fail.

### Host review, round 3

The same reviewer checked `721cea1a14`. Ten of the eleven findings of round 2 are closed. One P0 was still open by another way in,
with two new P1 and three P2. All six are changed.

| Finding | Change |
|---|---|
| P0. A run whose cause is in doubt starts a routine with a new count | The place "hands nothing on" is kept for the firing. A one-time place is dropped only when it is a day old and its exchange is over |
| P1. A reminder that a person asks for on a board is hidden | The answers of a routine are always visible, whoever set it up |
| P1. A note from another exchange keeps a stopped run alive | Notes and answered requests do not count as other work |
| P2. A wait by thread brings the result twice, in the background or from another machine | Both cases know the open request |
| P2. Stop ends the worker, command or wait of a run that also works for another exchange | What a run sets up remembers both. It ends when both are stopped |
| P2. An answer in a shared run is recorded in the wrong exchange | A message to a bot that asked belongs to the request of that bot. Within one exchange the place never moves |

Also changed, from the notes of the review. A person who edits a routine in Settings makes it theirs again.

The reviewer finds both known limits of round 2 acceptable. A third one follows from this round. A routine that hidden board work
set up now speaks in the chat.

One test for private answers failed about once in forty runs. It looked for the digits 4200 in the whole card, and seven of 900
further runs had them in a timestamp or a random id. The answer itself was never there. The test looks for its words now.

### Host review, round 4

The same reviewer checked `d1ca9a3edf`. All six findings of round 3 are closed and there is no P0. Four new P1 and two P2 came from
runs that work for two exchanges, and from waits that name only the thread. Rounds 2 to 4 each found faults in how a shared run was
divided, so runs are not shared between askers any more (D2, "One asker per run"). The code that divided them is gone.

| Finding | Change |
|---|---|
| P1. Questions back to an asker get past the limit in a shared run | One asker per run. A place never moves to another exchange |
| P1. Stop ends a run that holds a result from another machine | The result gets a run of its own, which Stop does not touch |
| P1. A remote wait by thread takes another reply for the result | The other machine names the run that answered. The wait takes the result only when its reply is from that run |
| P1. The second asker of a shared run gets an interim word | One asker per run. Several requests of the same asker are held open together |
| P2. A routine firing renews the exchange of an ordinary thread | Only a message a person wrote does |
| P2. The external mark is lost when the place moves | The place does not move |

The other machine also sends the name of its bot now. Before, a quote could show the name of the machine as its author.

What changes for a person. A bot that is busy for one bot answers a second one after that, where it used to take both into one run.
Agents that message a worker busy with its own bot's task wait for the end of that run too.

Nine new tests cover this. All nine fail on the source of `d1ca9a3edf` and pass now. One older test, two workers that message each
other, relied on joining a busy worker and lets it finish first now. Three older tests of shared runs are replaced.

### Shared quote type

#7404 is on `goat2`. The answer on a request is its `QuotedMessage` now, with the bot, the conversation and the machine it is
from. The type `BotExchangeResult` of round 1 is gone, so there is one format for quotes.

"Send again" never claims `insideOrigin` (#7402), because the run that could vouch for it is over. The other machine then asks for
an app as usual.

## Open Gaps

- Web and Desktop, iOS and Android show nothing of this yet. The host, the contracts and the shared client logic are done.
- iOS and Android builds, tests and captures need a Mac and run after the pull request is open.
