# Unified live progress for Slack, Discord and Telegram

- **Date:** 2026-12-22
- **Base:** `goat2` at `0d6a765007cd3ffe4bef10f4c20489e06bd1ace5`
- **Class:** C4
- **Status:** PR 1 (engine and Telegram, both modes) merged. PR 2 (Slack, both modes) built. PR 3 to 6 planned.

## Goal

A person who messages a GOAT bot sees quickly that it is working, then what kind of work it is doing, then the answer. One-click (`OAuthManaged`) and personal-bot (`Byob`) connections behave the same and share one implementation.

## Baseline and audit evidence

Observed by reading source at the base commit.

| Surface | Personal bot | One-click |
|---|---|---|
| Slack status, answer streaming, progress message | Yes, status text is fixed | None |
| Telegram typing and "Working…" with Stop | Yes, text is fixed | Yes, text is fixed |
| Discord typing or progress | None beyond the slash-command spinner | None beyond the slash-command spinner |
| Conversations run by a Hub on another machine | None | None |

Facts that shape the design:

- The managed bridge is `packages/channels-bridge`. Its outbound allowlist is in `src/outbound.ts`.
- One-click Slack stores the workspace bot token on the host (`crates/goat2-host-channels/src/managed_slack.rs`) and calls the Slack Web API directly. Slack documents `chat:write` as sufficient for [status](https://docs.slack.dev/reference/methods/assistant.threads.setStatus) and [streaming](https://docs.slack.dev/reference/methods/chat.startStream). The one-click install already requests that scope.
- One-click Discord receives only interactions, so each turn has an `@original` message that the bridge can already edit.
- `ThreadLive` (`crates/goat2-host-api/src/api.rs:362`) carries started items, streamed text and log lines. `goat2-host-api` is layer 1 and `goat2-host-channels` is layer 2.

Defects found:

| # | Defect |
|---|---|
| F1 | A Telegram typing failure, or the 10-minute typing limit, removes the Stop button while the run continues |
| F2 | On one-click Telegram, a bridge credential error is treated like a rejected bot token |
| F3 | Typing has no backoff after 429 or 5xx |
| F4 | Slack's `feature_disabled` is missing from the errors that trigger a fallback status |
| F5 | Slack removes an assistant status after two minutes and the host does not refresh it |
| F6 | Loading messages allow 200 characters where Slack allows 50 |
| F7 | The Telegram progress message is deleted before the reply is queued |
| F8 | Progress messages are tracked in memory only, so a crash leaves them in the chat |
| F9 | The waiting text points to a card "above" that some connections never post |

## Decisions

### Structure

New module `crates/goat2-host-channels/src/live_progress/`:

| File | Job |
|---|---|
| `projector.rs` | Turns `ThreadLive` events into a phase and a plan, pure |
| `machine.rs` | Decides what to send and when, pure |
| `render.rs` | Labels, checklist, redaction, length limits |
| `mod.rs`, `transport.rs`, `ledger.rs` | Driver, transport trait and backoff, clean-up after a restart |
| `slack.rs`, `slack_stream.rs`, `telegram.rs`, `discord.rs` | Platform behavior |
| `hop.rs` | Credentials, route and cadence per connection mode |

The transport has four methods: `send_typing`, `set_status`, `post_or_stream` and `edit_or_delete`. Only `hop.rs` may name `ChannelConnectionMode`, and a test caps it at 150 lines. By estimate that keeps about 95% of the code shared.

`UnifiedChannelInboundSink` gains `watch_thread_live` and `live_output_allowed`. The host implements them in `crates/goat2-host-core/src/core/host_bot.rs` in about 20 lines, using the existing output checks. No contract changes.

### Behavior

- The durable outbox stays the only guaranteed path for the answer. Progress is best effort, never delays a reply and never marks a connection unhealthy.
- Labels come from a fixed table, such as "Reading files…" or "Running tests…". Commands, paths, arguments, output and reasoning text are never sent.
- Plan step text is redacted, shortened and escaped. Shared channels show step counts only.
- The progress message is removed after the outbox reports delivery. If delivery fails, it tells the person to open GOAT.
- 429 waits for the given time. A rejected bot token backs off from 1 s to 5 min and suspends typing after 10 in a row. A bridge credential error never counts as a rejected bot token.
- One-click Telegram and Discord share one bot across users, so they use a slower cadence. Slack limits are per workspace, so both modes use the same one.

### Per platform

- **Slack:** phase text through `assistant.threads.setStatus`, refreshed every 90 s, with `agents.sessions.setStatus` and then a reaction as fallbacks. The current streaming code and its duplicate protection serve both modes. A progress message appears when no text status is available or a plan has two or more steps.
- **Telegram:** typing, the Stop message with phase and plan, and draft streaming in private chats. The final answer is always a normal message.
- **Discord:** slash commands update `@original`, which the answer then replaces. A lock prevents a late progress edit from overwriting the answer. Normal messages on personal bots get typing and one edited message.

### Bridge additions

| Route | Addition |
|---|---|
| `/v1/channels/telegram/send` | `sendMessageDraft`, private chats only |
| `/v1/channels/discord/send` | `delete_message`, `delete_interaction_original` |
| both | Optional `lane: "progress"`, held back after an upstream 429 so answers go first. Not part of PR 4 |
| Slack events and interactions | Forward `agent_session_stopped`, and the action id, value and message of a click |

A host with an older bridge falls back to edits. No D1 migration is needed.

#### PR 4 build plan (managed bridge)

Class C4, because it adds to a public wire contract and deletes messages. Base `041eafec55`. Only `packages/channels-bridge` and this entry change.

**Telegram drafts.** `{chatId, method: "sendMessageDraft", payload}`. The payload accepts `draft_id` (a non-zero integer), `text` (may be empty, which shows Telegram's "Thinking…" placeholder), `message_thread_id`, `parse_mode` and `entities`. `chat_id` may be present and is always replaced with the verified chat. The answer is `{ok: true}` without a message id, because a draft is not a message.

| Refusal | When |
|---|---|
| 400 `invalid_draft_chat` | The chat id is not a positive number, so groups, channels and `managed_bot:` scopes are refused |
| 400 `invalid_draft_request` | A field has the wrong type, or the payload has any other field |
| 422 `unsupported_managed_outbound_attachment` | The payload has a file field, as for every other method |

`can_stop` is refused on purpose. It shows a Stop button that answers with a `stopped_message_generation` update, which the bridge does not route yet, so the button would do nothing. The progress message keeps its own Stop button.

**Discord deletes.** Both answer `{ok: true}`. An upstream refusal keeps today's shape, so a message that is already gone arrives as 404 with `upstreamCode` 10008.

| Action | Fields | Rules |
|---|---|---|
| `delete_message` | `guildId`, `channelId`, `messageId` | `channelId` and `messageId` must be Discord ids. The bridge reads the message first and deletes it only when GOAT's own bot wrote it, else 403 `message_not_owned`. A refused read is passed on, an unreadable answer is 502, and neither deletes anything |
| `delete_interaction_original` | `guildId` or `externalScopeId`, `interactionToken` | The checks of `edit_interaction_original`, no bot token, no body |

The author check exists because a server administrator can give the shared bot the right to delete anyone's messages. The strict id exists because a `..` path segment would turn the call into deleting the channel. The read needs `READ_MESSAGE_HISTORY`, which the invite requests. A server that took it away cannot use `delete_message`.

**Slack Stop.** `agent_session_stopped` becomes an `inbound_event` with `kind` and `eventType` `agent_session_stopped`, `channelId`, optional `threadId` and `senderId`, `eventTs` (when the person pressed Stop) and `streamingMessageTs` (a list that may be empty, at most 50 entries, which is the bridge's own limit). A malformed channel, thread or user drops the event, because a Stop without its thread could stop the wrong conversation.

**Slack clicks.** The existing `kind: "interaction"` event of a `block_actions` payload gains `action_id` and `value` (names agreed with PR 2, spelled as Slack sends them), plus `eventType: "block_actions"`, `messageId`, `threadId`, `blockId`, `actionTs` and `senderTeamId`. The limits are those of `slack_native/agent_routing.rs`. The channel, user, message timestamp, action id, value (may be empty) and trigger id are required. If one is missing or malformed, or a thread or user workspace is present but malformed, none of the new fields are sent and the event stays as it is today. The `response_url`, message text and blocks are never forwarded. `senderTeamId` lets the host apply its rule for people from other workspaces.

**Existing hosts.** Hosts since #5874 acknowledge and ignore both Slack kinds before they take a lease (`unified_runtime.rs`, `process_managed_slack_frame`). Six nightlies of 12 and 13 December have no such filter. Slack shows the Stop button only after a host has started an agent session, and those versions never do. They also never post buttons on one-click connections, so no click reaches them. Old requests keep their exact upstream payloads.

**For the host work in PR 5.**

- Delivery is at least once and can be up to 24 h late. The host must claim `dedupKey` before it acts, and compare `eventTs` or `actionTs` with the run or message. `receivedAt` is only when the bridge accepted the event.
- A missing `senderTeamId` means Slack did not say. The host decides whether to act on such a click.
- `bridge_client.rs` turns an upstream code into `discord_upstream_<code>`, so the hop must match that prefix to read 10008 as "already gone" and 50027 as "interaction expired".
- A successful draft has no message id, so it needs its own path beside `post_or_stream`.
- The Slack app must subscribe to `agent_session_stopped`.

**Plan audit.** One independent read-only audit, "go with fixes", no P0 and one P1. The P1 was that a strict field list without `chat_id` would have refused every draft of the shared Telegram code. The text above is the corrected plan.

**Proof.** On Linux with Node 22.24, without the pinned 26.12.1.

| Check | Result |
|---|---|
| Package tests | 139 passed |
| `liveProgress.test.ts` against the base source | 44 of 61 failed, before the last tests were added |
| Eleven guards removed one at a time | Tests fail for each |
| Unchanged suite, repeated | 4 of 16 runs failed in `auth.test.ts` |
| Suite with the shared wait, repeated | 40 of 40 passed |
| Typecheck, `pnpm lint:oxlint`, `check-ratchets.ts`, `check-surface-parity.ts`, `check-frontend.ts`, `check-discipline.ts origin/goat2 HEAD` | clean, 0 findings |

- Independent diff review of `8e79143d3a`: PASS, no P0, P1 or P2. Its three P3 notes were fixed after it, in tests, one comment and this entry.
- NOT RUN: calls to the real Telegram, Discord or Slack, and the bridge under `workerd` or deployed.
- NOT RUN: Rust tests. No Rust file changed. That hosts ignore the new events was read in the source.

| File | Change |
|---|---|
| `src/outbound.ts` | Draft method and the two delete actions |
| `src/slackAgentEvents.ts` | New. Pure parsing of a Stop and a click |
| `src/webhooks.ts` | Routes the Stop event and adds click details |
| `src/types.ts` | One event kind and the new optional fields |
| `src/liveProgress.test.ts` | New. Contract tests for the additions and their refusals. The existing suites cover old requests |
| `src/testing/harness.ts`, `src/auth.test.ts` | One `waitForCondition` that waits by time. 200 event-loop turns were too few in 4 of 16 runs of the unchanged suite |

## Plan

| PR | Content | Needs a bridge deploy |
|---|---|---|
| 1 | Engine and Telegram, both modes, F1 to F9 (F4 to F6 and F9 for personal Slack bots) | no |
| 2 | Slack, both modes | no |
| 3 | Discord, both modes | no |
| 4 | Bridge additions | yes |
| 5 | Telegram drafts, one-click Slack Stop and buttons | after PR 4 |
| 6 | Conversations run by a Hub on another machine | no |

Each platform lands both modes in one PR. `GOAT2_CHANNEL_LIVE_PROGRESS=off` keeps typing and the fixed working message with its Stop button, without phases or plans, for one release.

## PR 1 build plan (engine and Telegram, both modes)

Class C4. Decisions D1 to D6 of the design were approved as recommended on 2026-12-22.

### Shape

One task per followed conversation owns every progress write, so two writes for one message can never overlap. The task asks a pure machine what to do next, does it, and reports the outcome back.

```rust
enum Step { Do(Action), WaitUntil(Instant), Finished }
enum Action { Typing, Post(String), Edit(String), Close(String), Retire }

impl Machine {
    fn next(&mut self, now: Instant) -> Step;
    fn done(&mut self, action: &Action, outcome: Outcome<Option<LiveHandle>>, now: Instant);
    fn set_text(&mut self, text: String, waiting: bool, now: Instant);
    fn set_busy(&mut self, busy: bool, now: Instant);   // asked from the host, not guessed from events
    fn set_reply(&mut self, reply: ReplyState);
    fn answered(&mut self, seq: u64);
    fn outbox_read(&mut self, seq: u64);
    fn hold(&mut self, now: Instant);                   // Stop pressed, nothing is written
    fn close(&mut self, text: String);
    fn supersede(&mut self);                            // a newer message took over
}
```

### Files

| File | Change |
|---|---|
| `live_progress/projector.rs` | New. `ThreadLive` to phase and plan |
| `live_progress/machine.rs` | New. The state table, limits and per-run backoff |
| `live_progress/render.rs` | New. English and Korean labels, checklist, redaction, limits |
| `live_progress/transport.rs` | New. `LiveTransport`, `Outcome`, the per-connection typing breaker |
| `live_progress/ledger.rs` | New. `channels/live_progress.sqlite`, one table |
| `live_progress/mod.rs` | New. Registry and driver |
| `live_progress/telegram.rs` | New. Payloads and error classification, shared by both modes |
| `live_progress/hop.rs` | New. The only file that knows the connection mode. At most 150 lines |
| `telegram/turn_control.rs` | The typing loop leaves. Stop tokens, authorization and `precheck_stop_callback` stay |
| `telegram/bot_api.rs` | New `live_call(token, method, payload)` that keeps status, description, `retry_after` and whether the request was sent |
| `unified_telegram_turns.rs` | Becomes the runtime glue: event source, reply state, Stop callback |
| `telegram/config_store_outbox.rs` | New read `reply_state(connection, thread, since_ms)` |
| `unified_outbox.rs` | Reports the last log line it has queued. No longer deletes the progress message before the reply |
| `unified_runtime.rs` | Two sink methods with defaults, `follow` on inbound, breaker reset on reconnect |
| `goat2-host-core/src/core/host_bot.rs` | Implements `watch_thread_live` with the existing output check |
| `slack_native/error.rs`, `slack_transport.rs`, `slack_native/agent_api.rs`, `slack/progress.rs`, `goat2-host-slack` | F4, F5, F6 and F9 for personal Slack bots |

`set_status` and the streaming variants join the transport trait in PR 2, with their first caller. Shipping them now would leave unused code.

### Rules the machine enforces

1. **Start.** Typing goes out at once. The message with Stop follows after 1 s. If no run has appeared after 15 s, everything ends.
2. **Typing.** Every 4 s for at most 10 min. A refusal, a breaker or the limit ends typing only. The message and its Stop button stay until the run ends (F1). One-click stops typing once the message is visible.
3. **Edits.** An edit goes out at the later of the interval since the last write and 700 ms after the first unsent change. The newest text wins and unchanged text sends nothing. Every edit carries the Stop button.
4. **Intervals.** Personal bots use 1.5 s in a private chat and 4 s in a group. One-click uses 2.5 s and 5 s.
5. **End of a run.** The host is asked whether the thread is still busy (a run or queued input). Events only prompt the question, and it is repeated every 2 s, so a joined, queued, very short or missed run cannot strand the message. The run's finish line is written before the answer, so the message then waits for the answer's own log position (5 s at most), for the outbox to read past it, and for delivery (F7). An unconfirmed reply changes the text to say so.
6. **Outer limits.** 10 min for a pending reply, 5 s for a run without an answer, 2 h of live edits.
7. **Stop.** The callback handler authorizes as today and freezes the message before it interrupts. The task then writes "Stopped." itself, so an edit in flight cannot bring the button back.
8. **A newer message** retires the old progress message and starts a new one below it.

### Outcomes

| Source | Outcome |
|---|---|
| 429 | `RetryAfter`, and the shared Telegram limiter learns the wait of a message call. Replies of both modes wait it out without using up a delivery attempt |
| 401 from Telegram | `AuthRejected`. Breaker from 1 s to 5 min, suspended after 10 in a row until reconnect |
| Bridge error whose code is not `telegram_upstream_error` | `HopUnavailable`, retried after 5 s, never counted against the bot (F2) |
| "message is not modified" | `Done` |
| "message to edit not found" | `Gone`, one replacement at most |
| 5xx or lost connection on a post | `Ambiguous`, never posted twice |
| 5xx or lost connection on an edit or delete | `RetryAfter` with backoff (F3) |
| Other 400, 403, 404 | `Refused` for that surface |

### Clean-up after a restart (F8)

A row is written after a post and removed after the message is retired or closed. When a connection first holds its lease, rows no running task answers for are deleted in the chat. Rows older than 24 h are dropped. Disconnecting a channel deletes its live messages first, for at most 2 s.

### Plan audit

One independent read-only audit, verdict "go with fixes", no P0 and two P1. Both P1 were about rule 5: the finish line precedes the answer, and run starts are not visible for joined or queued input. The rule above is the corrected one. Its P2 notes on the Stop message id, ambiguous posts, limiter sharing, privacy and the off switch are covered by tests.

### Proof

Tests under a paused clock for each rule, a scenario table that runs once per mode against a fake Bot API and a fake bridge with equal visible results, canary strings for commands, paths, arguments and reasoning, and a boundary test for `hop.rs`. F1, F2, F3, F7 and F8 get tests that fail on the base commit's behavior.

## PR 2 build plan (Slack, both modes)

Class C4. Base `041eafec55`.

### What moves where

| Part | Before | After |
|---|---|---|
| Status, progress message | Personal bots only: `slack_agent/ops.rs`, `slack/progress.rs`, a refresh loop in `goat2-host-slack` | `live_progress/slack.rs` behind `LiveTransport`, both modes. The old code is deleted |
| Answer streaming | `goat2-host-slack`, personal bots only | `live_progress/slack_stream.rs`, both modes, same durable record of what Slack confirmed |
| Stop | Slack's own session Stop, personal bots only | Also a Stop button on the progress message, `live_progress/slack_stop.rs`, both modes |
| How a call reaches Slack | `TransportSlot` or nothing | `live_progress/hop_slack.rs`: the Socket Mode runtime, or the Web API with the stored workspace token |
| Web API methods for status, streams, edits | Methods of the Socket Mode runtime | Free functions in `slack_native/ops_agent.rs` that both callers use |

`slack_agent/live.rs` is the public face for both runtimes: `follow`, `clicked`, `sweep`, `leave`. `goat2-host-slack` and
`unified_runtime.rs` call the same functions with their own hop. `hop.rs` is not touched. Slack's files are submodules of
`slack.rs`, so `mod.rs` gains one line and the Discord PR adds its own next to it.

### Engine additions

Trait methods with defaults, so Telegram and a later Discord target compile unchanged:

```rust
trait LiveTransport {
    /// The platform shows a status text beside the conversation.
    fn shows_status(&self) -> bool { false }
    /// Some: show it. None: clear what this target showed.
    async fn set_status(&self, text: Option<&str>) -> Outcome { Outcome::Refused }
    /// Requests are answered with a card in the chat itself.
    fn asks_here(&self) -> bool { false }
}
```

`live_progress/status.rs` holds the pure rules, and `Machine` asks it first:

1. The status is the first line of the text. It goes out at once, again when it changes (1.5 s apart at least), every 90 s (F5) and after the progress message is posted, because Slack drops a status when the app writes a message.
2. While the status text shows, the progress message waits until 8 s after the person's message, or until the plan has two steps. Without a status text the message comes after 1 s, as on Telegram.
3. The status is cleared when the run ends, is stopped, or a newer message takes over. Three attempts at most.
4. Statuses share the per-connection breaker that typing uses, so a revoked token is not retried forever.

### Slack rules

- Order of the fallbacks: `assistant.threads.setStatus` with the phase text, `agents.sessions.setStatus`, then an `eyes` reaction. The last two show no text, so the message comes early.
- A newer message in the same Slack thread owns the status there. The older turn does not clear it. An `eyes` reaction belongs to one message and is removed when its run ends.
- The progress message is a plain-text section, so plan text cannot mention, link or format. The notification text is the phase line only.
- Stop: the button carries a random token. A click counts only when token, connection, channel and message match a live turn, and the connection's auth guard allows the person in that channel. The run is interrupted under that person's ceiling, the same rule as Slack's own session Stop.
- The deployed bridge drops the action id and value of a click. PR 4 (#7068) forwards them once it is deployed. This PR only changes the host, which reads `action_id`, `value` and `messageId` of an `interaction` frame when they are there, and the `agent_session_stopped` frame. With the bridge deployed today, a click names neither button nor message. It stops a run only when exactly one Stop button is in that channel, one of a run that just ended included, no button left the channel since the click, and no message of an earlier process is left there. Nothing else GOAT posts in one-click Slack can be clicked.
- The bridge may hold an undelivered event for 24 hours and may deliver one twice. A click is dated by `actionTs` and a session Stop by `eventTs`, or by `receivedAt` where the deployed bridge sends neither. One older than two minutes, or without a date, does nothing. Its `dedupKey` is claimed before it acts. One without a token never stops a run that started after it.
- A run that starts without a Slack message while the conversation is still watched (a follow-up, a message typed in GOAT) gets the same progress.
- Streaming, both modes: text goes out every 400 ms at most, each part is recorded before and after it is sent, and the outbox posts only what Slack did not confirm. One-click replies keep their `reply:` keys. The read cursor and the stream record change in one transaction, and one read of the replies runs at a time, because a fully streamed answer has no outbox row that would stop a second post.

### Host seam

The reply items carry `is_result`, so a result that is the end of a streamed text counts as shown. `UnifiedChannelInboundSink` gains three methods with defaults: `watch_thread_text` (events with the text so far), `thread_streams` and `active_run`. `Host::channel_sink()` gives `goat2-host-slack` the sink one-click already uses.

### Proof

- `status.rs` rules under a paused clock.
- One scenario table for Slack, run once per mode against a fake Slack, with equal visible calls: status, plan, Stop, stream, answer, clean-up.
- One-click end to end through the real runtime and a local Slack Web API: status text, stream, no second post, Stop by a new and an old bridge frame, sweep after a restart.
- The personal-bot tests in `goat2-host-bot` and `goat2-host-slack` keep passing. Only the order of the status fallbacks changes in them.
- The boundary test covers `hop.rs` (at most 150 lines) and every `hop_*.rs` (at most 120 each).

### Plan audit

One independent read-only audit, verdict "go with fixes", no P0 and six P1. Five changed the plan above:

| Finding | Answer |
|---|---|
| One-click cannot tell that a result is the end of a streamed text | The reply items carry `is_result` |
| Two one-click scans at once can post a streamed answer again | One lock from the cursor to the outbox and back |
| The cursor may fail to be stored after the stream record is gone | One transaction. Without a database nothing is streamed |
| A click without an id can stop the wrong run | Only with a single live button, no leftover message, a fresh date, and a run that started before it |
| Shutdown does not wait for the new tasks | The personal-bot runtime owns its engine, ends it first and waits for aborted tasks |
| The bridge forwards too little | PR 4 (#7068) owns the bridge and forwards button, message and time |

The audit also asked to drop the click without an id altogether. It stays, because with the bridge deployed today the button would otherwise do nothing.

### Decisions

- With a status text, `agents.sessions.setStatus` is not called. Slack's own Stop on a session may then not show, and the Stop button takes its place.
- Progress and answers of one-click do not share a rate limiter. A limited answer waits as Slack asks and is sent again by the outbox.
- Saving a personal bot's settings or reconnecting takes its progress messages away. Once the connection runs again, runs that go on show again.
- When a newer turn in the same Slack thread ends first, the status of the older one comes back with its next change, 90 s at most.

## Active branches

| Branch | Scope | Tip |
|---|---|---|
| `feat/unified-channel-live-progress` | This design and PR 1 | merged as `041eafec55` |
| `feat/slack-live-progress` | PR 2 | based on `04f0236463` |

## Verification proofs

PR 1, on macOS:

| Check | Result |
|---|---|
| `cargo test -p goat2-host-channels --lib` | 419 passed |
| F7 with the old behavior put back (message leaves when the run ends) | 6 tests fail, among them the end-to-end turn |
| `unified_live_progress_tests.rs` | One turn and one Stop through the real runtime, each in both modes with equal visible calls. The answer arrives before the progress message leaves |
| `cargo test -p goat2-host-slack --lib` | 45 passed, including the 90 s status refresh |
| `cargo test -p goat2-host-core --lib -- bot_channel_sink_tests` | 7 passed, including the live feed and the Hub freeze |
| Clippy with `-D warnings`, all targets, for the three crates | clean |
| `cargo fmt --all -- --check`, `check-layers.py --manifests`, `check-discipline.ts origin/goat2`, `check-ratchets.ts` | clean |

- Independent diff review of `b1754d7bb0b`: PASS, no P0 or P1. Three of its smaller notes were fixed after it: an earlier run's answer position, a Slack rate limit that ended the status refresh, and a bridge timeout read as a refusal.
- NOT RUN: F1, F2, F3 and F8 against the base commit. Their tests use the new interfaces.
- NOT RUN: calls to the real Telegram, Slack or the deployed bridge.
- NOT RUN: the workspace test suite and Linux builds. CI covers the changed crates.

PR 2, on Linux:

| Check | Result |
|---|---|
| `cargo test --locked -p goat2-host-channels -p goat2-host-slack -p goat2-host-bot` | 473, 46 and 501 unit tests and 4 integration tests passed, on base `04f0236463` |
| `cargo test -p goat2-host-core --lib -- bot_channel_sink_tests` | 7 passed |
| `slack_tests.rs` | One turn with status, plan, stream, answer and clean-up, and one Stop, each in both modes with equal visible calls |
| `managed_slack_live_tests.rs` | One-click through the real runtime and a local Slack Web API: streamed answer never posted again, rest of a broken stream posted once, Stop by the new and the deployed bridge frame, clean-up after a restart and on disabling |
| Without the scan lock | The streamed answer is posted again, the test fails |
| Without the rule for buttons of ended runs | An unclear click stops another run, the test fails |
| Clippy with `-D warnings`, all targets, for the three crates and `goat2-host-core` | clean |
| `cargo check --workspace`, `cargo fmt --all -- --check`, `check-layers.py --manifests`, `check-discipline.ts origin/goat2 HEAD`, `check-ratchets.ts` | clean |

- Independent diff review, round 1: one P1 (an unclear click on the button of a run that just ended could stop another run) and six P2. All are fixed, or listed under open gaps.
- Round 2 on `d9b3b22059`: PASS, no P0 or P1. Of its three P2, two were fixed after it (a click that arrives when its message is already gone, a mark whose call never answers) with tests, and one is open gap 10.
- After the last rebase one existing test failed once: `bot_notifications_are_posted_once_and_an_unknown_outcome_is_never_resent`. The outbox marks a row and then records the connection error, and the test read between the two. This PR does not change that code. The test now waits for the error. With a 300 ms gap put between the two writes the old test fails and the new one passes, and it passed 50 of 50 runs without the gap (no added CPU load).
- Joined with PR 3 (Discord, #7074), which landed first. Both changed when a message counts as active. PR 3's rule stays: a message on its way out keeps what it was. `the_button_of_a_leaving_message_does_not_stop_the_next_run` holds it for Slack and fails without it.
- Review round 2 did not cover the two fixes after it, the repaired test, or the join with PR 3.
- NOT RUN: calls to the real Slack or the deployed bridge.
- NOT RUN: macOS and Windows builds, and the workspace test suite. CI covers the changed crates.

## Open gaps

1. The central Slack app's agent settings and the deployed bridge version are not verified.
2. Slack plans to deprecate the text status. The successor would be task and plan chunks in a stream.
3. Slack DMs outside a thread cannot show a status line or stream. They get the progress message.
4. Load on the shared Telegram and Discord bots is not measured.
5. After Stop, a message that was queued behind the run starts without a progress message or Stop button, as before this change.
6. Input that cannot start yet (a signed-out provider, a usage limit) counts as busy, so "Working…" and Stop stay up while it waits.
7. A progress message whose deletion fails five times stays until the next reconnect or restart.
8. An `eyes` reaction or a "processing" session stays when the host stops in the middle of a run, because only messages are remembered across restarts. Slack drops a status text by itself after two minutes.
9. Until the bridge of #7068 is deployed, one-click Stop does nothing while two Stop buttons are in one channel.
10. The central Slack app must have interactivity turned on for one-click Stop, and must not define shortcuts: the bridge forwards one like a click that names no button. Neither is verified.
