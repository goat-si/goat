# Proactive Slack and Discord channels the main bot can manage

## Goal

The person never has to open Settings to choose what the main bot reads. When Slack or Discord is
connected, the bot starts with a few public channels it already belongs to and says so in one message.
In the chat "watch this one too", "drop that one" and "turn that one back on" take effect at once. Every
change has an exact reverse, in the chat and in Settings > Proactive.

Class C4: it changes who may widen what a background reader sees.

## Baseline & Audit Evidence

Baseline `goat2` @ `9aa82b7676` (2026-12-23). Read in code unless marked otherwise.

| # | Finding | Where |
|---|---|---|
| 1 | `bot.proactive_update` refuses to unmute a channel and has no field to add or remove one. Its guide sends the person to Settings. | `crates/goat2-host-bot/src/bot/proactive/chat_tool.rs:275,347`, `crates/goat2-host-mcp-catalog/src/registry.json:2515` |
| 2 | The caller check is already strict: main bot, its own chat, a live run, and every input of that run written by the person in a GOAT client and not edited since. | `chat_tool.rs:54-135` |
| 3 | The Slack reader uses only the connection named `default` of the Socket Mode runtime. A workspace connected with one click is never read. | `harvester.rs:860-870`, `slack/tools.rs:372` |
| 4 | The Discord reader uses only a separate token typed in Settings. The connected Discord bot, the one `discord.channels_list` lists from, is never used. | `harvester.rs:1128`, `drafts.rs:22` |
| 5 | A channel without a cursor is read from its whole recent history, so an old message can look new. | `harvester.rs:900-960` |
| 6 | Items already collected from a channel stay eligible after the channel is removed. Only mutes are filtered. | `engine.rs:163` |
| 7 | Proactive messages are written by one model call without tools, so channel text never meets a tool. | `synthesis.rs:1-3` |
| 8 | Draft replies need a nonce, a hash of the text and a person's click. | `drafts.rs:117-200` |
| 9 | Settings writes replace the whole `proactiveBot` object. Native clients send only the fields they know. | `execute_8_9_14.rs:543`, iOS `LiveGoatCoreClientFrames+BotSettingsParsing.swift:165` |

Findings 3 and 4 mean that adding channels in the tool alone would list channels nobody reads.

## Decisions

Decisions marked (A1) changed after audit round 1.

- **D1 One list, details beside it.** `slackChannelIds` and `discordChannelIds` stay the lists that decide what is read.
  `sources` gains three optional fields, left off the wire when empty:
  `channels[]` `{source, id, connectionId?, name?, addedBy: person|bot, addedAtMs}`,
  `removedChannels[]` (`slack:<id>`, `discord:<id>`, at most 200) and `channelsChosen[]` (`slack`, `discord`).
  On every settings write of a client the host compares the old and new lists (`ProactiveBotSettings::following`): it keeps
  details a client did not send, remembers removed channels and records that the person chose.
- **D2 Tool fields.** `addChannels[]` and `removeChannels[]` (1 to 10 each, `{source, id, connectionId?}`), `slack` and
  `discord` (the source switches), `unmute` for channels, and `ownChoice` (the bot picked them itself, stored as
  `addedBy: bot`). Fields set a state, so a repeat changes nothing. Remove also clears the channel's mute. Add also
  unmutes. Remove, mute and unmute need no network.
- **D3 Add is checked against the platform (A1).** The host finds the channel on the named connection, or on every running
  one, and tries to read one message. No match, several matches, archived, not a member, a definite refusal to read or a
  kind without messages is an error with the one step that fixes it. A rate limit or a slow answer to that read is no
  refusal: the channel is saved and the answer says that reading is not confirmed yet (A2). Discord adds stay inside the
  connection's scope, as the Discord reading tools do.
  Nothing is saved when any channel of the call fails. The bot never joins a channel from here. The caller is
  checked under the run lock, the lookup runs without it under one 20 second limit, then the lock is taken again and
  every check repeats before saving. Stop never waits for Slack or Discord.
- **D4 A source switched off with channels still listed** is not turned on by an add, because that would reopen the
  others. The error says so, and `slack: true` or `discord: true` does it on purpose.
- **D5 First channels (A1).** The host does this itself in the proactive loop, without a model, once per platform. It needs a
  platform with no listed or removed channel and no earlier choice. A changed list, a source switched off, or either switch
  named in the chat is a choice. Switching an empty source on in Settings is not: that person wants channels. It takes the public channels the bot belongs to (Slack:
  `users.conversations`, inside the connection's channel list), ranks them by project and repository names and by work
  words, skips social ones and threads, and adds at most 5. On Discord a bot sees every open channel, so only a name
  match counts. No model means no tokens, the same behaviour with every provider, and no reader for hostile names. An
  install connected before this release looks the same as a new one, so it gets first channels once, with the message.
- **D6 No message, no change (A1).** The step is skipped while the person chose cards only, while paused, off or in quiet hours,
  and while the chat is busy. It runs under the same write admission, main bot check and fence as other proactive messages.
  A pending record with the ids and the text is saved first, then the settings, then the chat message, then the record is
  closed. After a stop or a failed append, the next pass looks for the message in the chat and sends it once for the channels
  that are still listed, or drops the record. Channels in an open record are not read (A2). Failed or empty looks wait 15
  minutes, doubling to 4 hours. The message names each channel, why it was picked, and how to undo it.
- **D7 Readers follow the connection.** A channel is read through the connection stored with it. Without one, or when
  it is gone: the default Slack connection or the Discord token of Settings, else the only running one, else
  the first that knows the channel. Slack may allow one short history page a minute (A3). So the channel whose last
  turn is longest ago goes first, a connection that lets nothing more through is not asked again in the same check, and
  the pages that did arrive count at once. A channel the platform refuses is left alone for an hour. Channels that were
  not fully read are reported as incomplete.
- **D8 Start at one day back (A1).** A channel without a cursor starts 24 hours back, also when an old row exists without
  one. Before each check the host drops the cursors and dismisses the collected items of channels that are not
  listed, switched off or muted. Old items can neither crowd out new ones nor return after a later add. This is skipped
  while the settings file cannot be read, because the defaults list nothing.
- **D9 Drafts stay where a sender exists (A1).** A draft reply is offered only for channels read through the `default` Socket Mode
  connection or the Discord token of Settings, the two senders that exist today. Other connections are read only.
- **D10 Audit (A1).** One function compares the channel state with the last one logged, so chat, first channels, Settings and
  phones all leave a row. Rows carry the source `channel_change`, keep their own limit of 200, do not count as
  the last run, and use an outcome older clients know. While proactive is off no channel is read and no database is
  created. A change made then is still logged when a database already exists.
- **D11 What the person removed stays removed (A1).** First channels never pick a removed channel. In the chat it needs to be named
  by the person, like a private one. Listing it again clears the entry. With `ownChoice` the bot can neither bring back a removed
  channel, nor unmute a muted one, nor turn on a source that was turned off (A3). A Hub move carries removals, choices and a source that was turned off (`quieter_of`), and the quieter side wins.
- **D12 Naming (A2).** A private or removed channel counts as named only when its id, `#name` or whole name is in the person's own
  messages of this run, or in the bot's last message right before it ("yes, that one", "put it back"). That message counts only when it answered the
  person's own messages, because a reply to a worker's report can repeat it (A3). A name of one word needs its `#`. Older messages do not
  count, so "drop #x" is no reason to add it next week. Proactive messages never count, because they can repeat channel text.
- **D13 Discord visibility (A1).** Public means the `@everyone` role can view the channel: base role permissions, then that role's
  overwrite. A thread follows its parent, a private thread is private, and anything missing is private. The bridge for
  one-click connections returns the same answer as `visibility`. Until that bridge is deployed those channels count
  as private: the person can name them in the chat, and first channels skip them.

## Audit rounds

- **Round 1** (independent, read only, 2026-12-23): GO-WITH-FIXES, 6 P1. All folded: naming rule (D12), crash and Hub
  safety (D6), stored choice (D1, D5), Discord visibility (D13), lookup outside the run lock (D3), dismissed items (D8).
  P2 and P3 folded into D1, D5, D8 to D11 and the tests. Kept as open gaps: stale phone saves, wake on connect.
  Not taken: limiting an add the person asked for to the Slack connection's channel list. That list says where the
  bot answers, and the owner's reading tools are not limited by it either.

- **Round 2** (same reviewer): the 6 P1 are closed. 1 new P1, folded: a Slack rate limit could refuse a valid add (D3). P2 and P3
  folded into D5, D6, D8, D12 and the gaps.

- **Round 3** (independent, on the finished diff at `d139398b98`): GO-WITH-FIXES, 0 P0, 1 P1. Fixed: a busy Slack channel under a
  tight rate limit was never read and kept the others waiting (D7). All P2 fixed (D3, D7, D11, D12), and P3 in D6, D10, D12 and the
  Settings list.

- **Round 4** (same reviewer, on the fixes at `5ad2266c88`): GO-WITH-FIXES, 0 P0, 1 P1. Fixed: a move to a machine that never read
  Slack and back turned Slack off, because "off by default" looked like "turned off". Turning a platform off is now stored on
  its own (`slack:` or `discord:` in `removedChannels[]`). The P2 are fixed too: a reply from a run that a report also joined, focus
  that kept jumping to Undo, and a backlog that never ends (given up after three days).
- **Confirmation** (same reviewer, on `6c59fed706`): GO, 0 P0, 0 P1. Fixed after it: a backlog that is only deep is no longer given
  up, and the record of a platform turned off is not pushed out of a full list. One P2 is kept as an open gap (Hub moves).

## Four-layer wiring

| Layer | Files | What | Proof |
|---|---|---|---|
| 0 Moves between machines | `silence.rs`, `store.rs`, `store/ledger.rs` | D8, D10, D11 | unit tests |
| 1 Contracts | `goat2-contracts/src/proactive.rs`, generated TS and schema, `packages/contracts/src/goatBotSessionRouting.ts`, `packages/goat2-client/src/proactive.ts` | D1 types, normalize, keep records | contract tests, fixtures, `check:parity` |
| 2 Host | `goat2-host-channels` (`discord/tool_watch.rs`, `managed_slack.rs`, `slack_native/tools.rs`), `packages/channels-bridge/src/discordTools.ts`, `goat2-host-mcp-dispatch` (run lock), `goat2-host-bot/src/bot/proactive/` (`channels.rs`, `discovery.rs`, `chat_tool.rs`, `harvester.rs`, `engine.rs`, `engine/run_loop.rs`), `goat2-host-core` settings write | D2 to D10 | unit tests and whole-host tests with a fake platform |
| 3 Agent surface | `goat2-host-api/src/api/mcp_args.rs`, `registry.json`, `goat2-host-ports` prompts and settings reasons, `packages/contracts/src/agentSurface/settingsAccess.ts` | schema, guide, standing rule | registry, prompt and settings access tests |
| 4 Client | `apps/web/src/settings/bot/ProactiveBotCard.tsx` and a channel list component, 9 languages, fake host | rows with name, who added it, mute, unmute, remove, add | component tests, real screenshots |

Field chain of `sources.channels`: created in `chat_tool.rs` and `discovery.rs`; serialized by `HostSettings` and the
Hub copy; read by serde default; consumed by `harvester.rs`, `chat_tool.rs::answer` and the web card. React Native keeps
it by spreading the object. iOS drops it and Android keeps the JSON object; the host restores it (D1).

## Threat model

| Actor or path | Can it change what is watched? | Enforced by | Test |
|---|---|---|---|
| Slack, Discord or Telegram message | No | input source check | caller matrix |
| Worker, peer, board, routine, agent-written or edited message | No | same check, plus run origin | caller matrix |
| Any of these joining the run while the platform is asked | No | the check runs again right before saving | joined during lookup |
| Another bot or another tab | No | main bot and its own chat only | caller matrix |
| `environment.settings_update` | No | `proactiveBot` stays person-only | settings access test |
| Channel names and topics | No instructions reach a model in D5. In the chat they are cleaned, clipped data. | D5, `neutralize_channel_text` | hostile name test |
| A page or message the bot read earlier in the person's own run | Residual, see below | caps, D3, privacy rule, log | |

- **Watch is not post.** Nothing here calls send, reply, react or join. Drafts keep their click, nonce and hash.
- **Direct messages** and group messages are refused, always.
- **Private channels** are never chosen by the host. In the chat they need to be named (D12). Unknown visibility counts as private.
- **Capabilities.** Adding needs the same chat and history access that the reading tools need.
- **Residual risk.** A model steered by a page it read in the person's own run could call the tool. The result is bounded: a
  channel the bot can already read appears in a private briefing, or a channel goes quiet. It is logged, it is
  visible in Settings, and one sentence undoes it. The same limit already applied to mutes.
- **Bypass record.** Tier: host code. Surface: `chat_tool.rs` and `discovery.rs`. Known bypass: a person's own Settings write, by
  design. Final layer: the host.

## Acceptance

1. Add, remove, mute and unmute for Slack and Discord, with one and with several connections. Repeats change nothing. Each pair is a reverse.
2. Unknown, archived, not joined, ambiguous, direct and unnamed private channels are refused, and nothing is saved.
3. The caller matrix is refused for every new field, also when the message joins during the lookup.
4. After an add, the reader asks the stored connection. After a remove, nothing collected from the channel is sent.
5. First channels: at most 5, public, joined and readable only, one message, once per platform, never after the person chose, undone by one call.
6. Settings shows bot-added channels and has all four actions. No text says that only a person can add channels.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `feat/proactive-autonomous-channel-config` | channel management lane | all of the above | see the PR |

## Verification Proofs

Full Rust run on `287557006f`, macOS. After it only the pinned rules fingerprint in a test and this file changed.

- `cargo clippy --all-targets -- -D warnings` on the 9 affected crates: pass. `cargo fmt --all --check`: pass.
- `cargo test --no-fail-fast` on the same crates: 4448 passed, 11 failed.
  - 7 in `goat2-host-mcp` `stdio_pool`: the mock server uses a `sed` pattern macOS does not support. Crate not touched here.
  - 1 pinned fingerprint of the bot rules: moved on purpose, 34 instruction tests pass now. Every live bot session restarts once.
  - 2 Hub tests with real-time waits: 5 of 5 passes on their own.
  - `force_stop_answers_when_the_engine_never_stops`: unstable, failed 2 of 5 runs on its own. Code not touched here, base not run.
- `check:ratchets`, `check:parity`, `check:frontend`, `check:i18n`, `check-layers.py --manifests`, `check-discipline.ts`: pass, 0 findings.
- Web: typecheck, 2230 unit tests, Playwright `proactive-bot.spec.ts` 4 passed. Contracts 1114, client 2881, bridge 140 passed.
- NOT RUN: live Slack or Discord calls, a real move between two machines, opt-in CI jobs.

## Open Gaps

- Draft replies through one-click Slack workspaces and the connected Discord bot (D9).
- When Slack lets one page of 15 messages a minute through, several busy channels are more than the checks can read. Reading then
  restarts a day back after three days, and the briefing names those channels as incomplete.
- A Hub move only makes settings quieter. "Read Slack again" said on one machine does not undo "stop reading Slack" stored on
  another, as with the main switch. Storing when each decision was made would let the newest one win.
- Native mobile settings show ids only.
- Clients save the whole settings object. A phone with an old copy can undo a newer channel change, and the host then keeps
  that as the person's removal or re-add. It shows in the activity log. A revision check on settings writes would fix it for
  every setting.
- First channels start within 15 minutes of connecting, at the loop's next pass.
- The channels bridge has to be deployed before one-click Discord servers get first channels.

