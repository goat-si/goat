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
| E6 | The actor finds an earlier input by `clientRequestId` in the thread log, so a keyed input is accepted once across restarts. | `crates/goat2-host-core/src/core/actor/accept.rs` `prior_input` |
| E7 | A log line with an unknown `type` parses as `ParsedLine::Unknown`. | `crates/goat2-contracts/src/log.rs` |
| E8 | The mesh keeps remote thread cards, which name the kind and the bot. | `crates/goat2-mesh/src/remote.rs` `card` |
| E9 | `apps/web/src/app/BotChat.tsx` has 999 lines and the limit is 1,000. | file |
| E10 | The actor can interrupt one run by `runId` (`Msg::Interrupt`). It can withdraw queued watch wakes by key (`Msg::CancelWatchWakes`), which is the model for withdrawing a request. | `crates/goat2-host-core/src/core/actor/msg.rs` |

Work class C4: wire and disk contracts, permissions, persisted state.

## Decisions

### D1. Visibility is stored apart from membership

`Flow.visibility` is `internal` or `conversation`. A stored flow without the field is `internal`. Only an internal flow
marks inputs and runs `InternalBoard`. A worker's report is internal only when its flow is.

A run can take inputs of several flows. If one is internal the run is internal and its hand-offs belong to that flow. Its
hop is the highest of all inputs it took, so mixing flows cannot lower a count.

Conversation flows are stored in `<dataDir>/bot-exchanges.json`. Internal flows stay in `bot-board-flows.json`. An older
host does not know the visibility field and would hide the replies of a conversation flow, so it must never read one. The
rules and the in-memory ledger stay shared. If either file cannot be read, nothing is handed on, as today.

### D2. Which sends are checked

One admission function covers every path by which one bot's conversation reaches another bot's conversation.

| Path | Change |
|---|---|
| `thread.send` on this machine, attachments included | A run with no place in a flow opens a `conversation` flow at hop 1 |
| `thread.send` to another machine | Checked before the network call when the mesh card names a bot. The receiving host checks again and decides |
| Approved escalation | The sender's place is saved with the approval request and checked at delivery |
| Board post | Unchanged, `internal` |
| Child start, child round, report to a parent | Unchanged, these are workers |

A run with no place in a flow that took an input from another bot does not open a new flow. That input is recorded as hop
1 when the run binds it. This covers messages queued before an update and messages from hosts without the capability.

Workers a run started before its first hand-off join the flow when it opens. Otherwise their report would start a new
count.

### D3. The hop after a result

The next hop is 1 plus the highest of the run's own hop and the hop of any request this run sent that has settled. The host
derives it from stored requests, so it holds whether the bot learned the answer through `waitForReply`, `thread.wait`,
`thread.read` or a wake. Requests sent in parallel keep the same hop. The fifth hop is refused.

### D4. One result per request

Each request stores `return`: `none`, `owed`, `offered`, `sent`, `consumed` or `dropped`.

1. A request settles when a run standing at it ends with no open child request and no worker of the flow still at work. An
   answer written earlier is kept as provisional and used if the open child fails for certain.
2. The end state, the answer reference and `owed` are written in one save.
3. If the sender's run is waiting for this reply, the return is `offered`. It becomes `consumed` when the wait returns it,
   and `owed` again when the wait times out or that run ends.
4. If the target already sent the sender a message in this request with a purpose other than `status`, that message is the
   result. The return is `consumed` and no second wake is sent.
5. Otherwise the host sends one input keyed `exchange-return:<exchange>:<request>`. Host start sends owed returns again
   under the same key, and E6 makes that a single input.

The run that takes the return stands at the settled request's hop, with that request as its parent. The result is framed as
quoted material from the other bot. `status` requests owe nothing.

### D5. Stop

1. The stop is saved in the same critical section that admits hand-offs. Later hand-offs are refused.
2. Local delivery holds a shared guard from a second check of the stop until the target thread has accepted the input. Stop
   takes the guard exclusively, so every request is either refused or has a known input when the stop goes on.
3. For each open request the target thread's actor withdraws the input if it is queued. If a run holds it, the run is
   interrupted by its `runId`, and only when every input of that run belongs to this exchange. A run that also carries a
   person's message continues, and its hand-offs are refused.
4. Workers of the flow are stopped. Queued returns are withdrawn and owed returns are `dropped`.
5. The guard is never held across a network call. A remote request is marked `stopping`, and a receipt that arrives after
   the stop triggers the remote stop again.
6. The state stays `stopping` until every run has ended or the other machine has confirmed.

Guarantee: after the stop is answered, no new local run starts for this exchange. The root run the person started is left
alone and has its own stop button.

Ids of stopped exchanges are kept for 7 days, at most 1,024, so a late message cannot reopen one after the 24-hour limit.

### D6. Continue

Only an exchange stopped by the hop limit can continue. The request carries the `revision` on screen and is refused when it
is stale. It adds 4 hops and wakes the bot whose hand-off was refused, with a keyed input that stands at the refused place.
Without that wake the button would change a number and nothing would happen. The limit of 64 requests cannot be extended.

A refused hand-off is stored as a `not_sent` request with its reason. It is ignored by the ring, crossing and 64-request
checks. At most 16 are kept per exchange.

### D7. States are derived in one place

Request states are stored. The exchange state is computed, first match wins.

| State | Rule |
|---|---|
| `stopping`, `stopped` | A stop is saved, and something is or is not still open |
| `waiting_person` | An open request's thread needs the person, or a send waits for approval |
| `active` | A request is queued, sent or working, or a return is owed |
| `limit_reached` | The hop limit refused the last hand-off |
| `attention` | A request is `not_sent`, `delivery_unknown`, or its machine cannot report results |
| `completed` | Everything else |

Time alone never settles a request.

### D8. The card is a log event

A new log event `bot_exchange.changed` in the original thread carries the whole `BotExchangeSummary`. The first one places
the card and later ones update it. It is written only when the summary changes, never for streamed text. This gives live
updates, reload, remote viewing and the last known summary after 24 hours through paths that exist. Older hosts and clients
skip it (E7).

`input.accepted` and the stored `thread.send` row get an optional `exchangeId`, so clients can fold those messages into the
card without guessing. Search still finds folded messages. When the ledger no longer has an exchange, a last summary that
says `active` is shown as `attention`.

### D9. Wire

Capability `bot_exchanges/1`, sent in host status. Frames `bot_exchange_list`, `bot_exchange_read` (pages of at most 50),
`bot_exchange_action` (`stop`, `continue`) and `quote_source_resolve`. Actions need `clientRequestId`. They are person
actions on the app connection and are not agent tools. They are relayed to the machine that owns the exchange.

`thread.send` takes optional `purpose` (`question`, `handoff`, `status`) and `subject` (one line, 120 characters). Without a
purpose it is `question` with `waitForReply` and `handoff` otherwise. Text is redacted before it is cut. Ids, hop, machine,
bot and state come from the host only.

### D10. Other machines

Mesh capability `remote_dispatch.bot_exchange/1`. `SendThread` carries the exchange id, request ids, hop, limit, visibility,
purpose and external boundary only when the peer has it. New peer calls return a result and stop an exchange. They are
accepted only from the authenticated machine recorded on that request.

- The larger hop wins when the message and the local record differ.
- A peer without the capability gets the first request only. The next one is refused with `remote_outdated`, and the card
  says that machine needs an update.
- A bot message without exchange data is hop 1 of a new exchange and falls under 20 messages in 5 minutes.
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
| 5 | Result after restart | keyed input | host start | ledger | none | card |
| 6 | Stop | `stopping`, `stopped` | `stop.rs` | ledger | allowed buttons | card, panel |
| 7 | Continue | `maxHops`, `revision` | `continue` | ledger | allowed buttons | card |
| 8 | Not sent | `not_sent` | admission, remote send | ledger | reason key | card, Send again |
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
| B0 | Failing tests for the ten cases in the specification, plus E4, E5 and a double result | Each fails for the stated reason |
| B1 | Contracts and generated types | contract drift tests |
| B2 | Visibility, admission, hop rule, returns, stop, continue on one machine | `goat2-host-bot`, `goat2-host` board and exchange tests |
| B3 | Other machines | `remote_dispatch_pen2` |
| B4 | Client core, FFI, TypeScript pairs | golden and parity tests |
| B5 | Web: card, panel, redirect, rooms, remote bots in `@`, approval notice | unit and browser tests, bundle check |
| B6 | iOS and Android, one to one | unit tests here, builds and captures on a Mac |
| B7 | Quote source, then people-only filter, usage, export | tests per item |

B7's quote part starts when the shared quote type is pushed. Everything before it does not depend on that.

## Risks the audit should attack

1. A second result when a run ends while `waitForReply` returns.
2. A run that starts between the saved stop and the withdrawn input.
3. A way to lower a hop: workers, mixed runs, approvals, expiry, restart, a peer that lies.
4. An internal answer that becomes visible, or a visible one that disappears.
5. A peer that settles, stops or reads an exchange it is not part of.
6. A request that can never settle.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `goat/20dafff8` | This entry | Plan, before audit |

## Verification Proofs

NOT RUN: everything. No code is written yet.

## Open Gaps

- The shared quote type is not pushed yet.
- iOS and Android builds, tests and captures need a Mac and run after the pull request is open.
