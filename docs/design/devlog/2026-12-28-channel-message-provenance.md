# External Channel Message Provenance

## Goal
Ensure every external message or external trigger delivered to a GOAT 2 engine turn, mid-run steer, replay, or active session rule carries clear, uniform, untrusted-data-escaped provenance (platform, connection, workspace/server, room name+id+kind, thread id, sender name+id, message id, genuinely available read tools, and reply delivery) through one shared platform-neutral model, with compile-time and conformance-test guards that make omitting provenance for any new messenger fail immediately.

## Baseline & Audit Evidence
- Baseline commit: `9c315f11d927b223ae4fc35f5f9b5aac4787c683` (`goat2`, 2026-12-28).
- Observed in code at baseline:
  - `crates/goat2-contracts/src/log/input_events.rs`: `InputSource::{Slack, Discord, Telegram, Sidecar}` stored raw IDs only and lacked human-readable name or DM fields.
  - `crates/goat2-host-ports/src/core/instructions_framing.rs`: `MessageSender::from_queued` dropped `connection_id`, `thread_ts`, `message_ts`, `reply_address` (Slack), `connection_id`/`thread_id`/`message_id` (Discord), `connection_id`/`message_thread_id`/`message_id` (Telegram), and `conversation_id` (Sidecar), and rendered separate per-platform raw-ID lines without names, room kinds, or available GOAT tools.
  - `crates/goat2-host-channels/src/agent_rule.rs`: `session_rule` only generated an active-workspace rule for Slack; Discord, Telegram, and Sidecar conversations received only generic owner-conversation text.
  - `crates/goat2-host-channels/src/channel_tools.rs`: Discord and Telegram prepended a parallel `GOAT_UNTRUSTED_CHANNEL_IDENTITY` XML-like block (`channel_tools::with_identity`) directly into message text.
  - `crates/goat2-host-ports/src/core/handoff.rs`, `crates/goat2-host-ports/src/core/fork/history.rs`, `crates/goat2-host-ports/src/core/git_text_context.rs`: replay/digest paths formatted user messages without full external channel provenance.
  - `crates/goat2-host-ports/src/scheduled_tasks/app_events.rs` and `crates/goat2-host-scheduler/src/email_trigger.rs`: app-event and email webhook triggers lacked structured, escaped platform/connection provenance headers.

## Decisions
1. **One model** (`crates/goat2-host-channels/src/provenance.rs`). Channel messages (`InputSource`) and routine triggers (`TriggerSource`: email, app event, webhook, MCP event) map into `ExternalMessageProvenance`. `render_external_message_note` writes the note and `render_active_channel_session_rule` the session rule. Nothing else writes such text.
2. **Contract**: optional name and DM fields on `InputSource::{Slack, Discord, Telegram, Sidecar}`. Old logs decode. Bindings regenerated.
3. **Names never wait.** They are recorded with the message when it arrives, from the event or from data that step had already loaded. Later, only the in-memory Slack name cache can add one. The message itself never reads a store or the network for a name. Slack events carry no names, so decision 10 fills that cache.
4. **Read tools come from the executors' own checks** (`own_read_tools` for Slack, `read_tools` on the Discord and Telegram runtimes), run off the actor for at most 250 ms (`bounded_check`). Past that the note says `not checked` and the message goes out. The session rule has 2 s, then the session starts without it. At most 32 checks run at once, given-up ones included.
5. **Reply status**: `automatic` for a live channel message, `not automatic (parent thread's room)` for a child, fork or side chat, `none (earlier message)` for replays, `none` for triggers.
6. **Slash commands from a channel are always attributed.** `/new`, `/link` and `/goat` are handled by the channel before any engine. `/compact` still compacts on Codex, Pi and OMO, which classify the raw text. Other engines now read a bare command from a linked Slack sender as ordinary text; from Discord and Telegram that was already so, because their identity block followed the text.
7. **Literals**: `frame_literal` also writes currency signs, a leading `@` or `/` and the colon of `-context:` as JSON escapes, because routine prompts are scanned for skills, mentions and context links.
8. **Omission guards**: no wildcard arm in any match over the two enums. `external_platforms!` generates the platform enum together with `ALL`, and the conformance fixture match lists every platform.
9. **Replaced and deleted**: the per-platform fields of `MessageSender`, `channel_tools::with_identity` (`GOAT_UNTRUSTED_CHANNEL_IDENTITY`), `agent_rule::slack_rule`, and the second lineage walk in `slack_origin.rs` (`resolve` now reads `resolve_channel_origin`).

10. **Slack names are looked up beside the message** (`slack/names.rs`, added after the first PR head). Slack's message events carry only ids, and nothing filled the cache, so managed Slack would normally have shown ids.
    - After a message is accepted, a separate task asks `conversations.info` for its room, on managed and personal-bot connections, through the connection's own rate limiter and lease fence. The first message of a new room may show the id, later ones the name.
    - Room names are saved per connection (`slack_room_names`), asked again after an hour, and dropped after a week without confirmation. One lookup per room runs at a time. A refusal (missing scope, unknown room) waits an hour, a rate limit pauses the whole connection, other failures back off from one minute to an hour.
    - Sender names come from `users.info` only while "Member lookup" is on. That setting covers reading members for people who write in Slack, and it is off by default, so the sender stays an id until the owner turns it on. Turning it off forgets the names. They are never saved.
    - The names of group messages are not shown: Slack builds them from the members' handles.
    - Only rooms of accepted messages are looked up. Nothing is fetched on connect, because the saved names already cover known rooms. No `slack.*` tool answers from this cache.
11. **Scopes**: the managed app has requested `channels:read`, `groups:read` and `users:read` since its first version (`packages/channels-bridge/src/oauth.ts`), so no change is needed. The recommended personal-bot manifest has them too. The minimal one lacks them, and there the note keeps ids.
12. **Managed Discord and Telegram**: the host reads the Discord server name from the sign-in. The bridge dropped the Discord channel name, and the name of Telegram people without a username. It now forwards both, and the chat title on a Telegram button press. This needs a deploy of the bridge worker.

## Independent review
Round 1 (Codex `gpt-6.1-terra`, xhigh, commit `1dc9ca420f`): changes requested.

| Finding | Result |
|---|---|
| P1 bare slash command loses attribution | Fixed (decision 6). Covered for turn, steer and replay. |
| P1 name lookup reads stores on the turn path | Fixed (decisions 3 and 4). |
| P2 `slack.thread_read` missing in a DM | Fixed. Tool list and executor share their predicates; a test compares them over every combination. |
| P2 history ignores the disclosure check | No change needed: the note names history of the conversation's own room, and `check_disclosure` accepts that room before any member lookup. The same test runs the executor and confirms it. |
| P2 replays and children claim automatic replies | Fixed (decision 5). |
| P2 email and app events bypass the model | Fixed. Plain webhooks and MCP events had no note at all and now use it too. |
| P2 wildcard arms in `slack_origin.rs` | Fixed, also in `capabilities.rs` and the Hub connector. |

Checking the replay paths also found the bot's recent-conversation brief, the proactive summary and remote thread reads showing channel messages without their origin. They now carry the note.

Round 2 (Codex `gpt-6.1-terra`, xhigh, commit `e5b65687d6`): changes requested. It confirmed the history rebuttal and native `/compact`.

| Finding | Result |
|---|---|
| P1 the session rule walks the lineage without a deadline | Fixed: the whole rule runs in `bounded_check` and fails closed to no rule. |
| P1 the Slack name cache uses a blocking lock | Not changed. The lock covers one in-memory map lookup or insert, never I/O and never another lock, so there is nothing to wait for. `try_lock` would only drop names at random. |
| P1 Pool replicas drop the origin of a channel message | Fixed as a guard. A replica reads only the bot's main chat, and channel messages always go to their own `thr_<platform>_` thread, so this could not happen yet. |
| P1 a webhook in post mode reads as the bot's own words | Fixed: `UserNotified.webhook` records the delivery. The brief, the proactive summary, Pool replicas and remote reads show it as external. |
| P2 given-up checks can pile up | Fixed: a check keeps its place until it ends, and with all 32 places taken the next one is skipped. |

Round 3 (Codex `gpt-6.1-terra`, xhigh, commit `477c5f3f95`), asked for by the owner's coordinator for the name lookup (decision 10) and the unreviewed round 2 fixes: changes requested.

| Finding | Result |
|---|---|
| P1 a name lookup waits for the connections lock, which is held across store writes | Fixed: the name state mirrors the member lookup setting, so a lookup takes only its own short lock. |
| P1 `users.info` can start after the member lookup was turned off | Fixed: check and reservation are one step, and turning it off drops the running request. A personal bot's room and user reads now end with their caller; before, a given-up read was retried in the background. |
| P2 saved room names grow without bound | Fixed: the newest 1,024 are kept on every save. |
| P2 a Pool replica labels a webhook post `Person` | Not changed. The replica text starts with the full external trigger note, so its origin is stated. A separate label needs a new field or role, which older peers refuse (`deny_unknown_fields`), and the replica would then not arrive at all. |

The same reviewer checked those fixes at `cd2176fa01` and asked for changes again:

| Finding | Result |
|---|---|
| P1 the lease fence of a managed lookup reads stores on a Tokio worker | Fixed: the lookup's request runs on a blocking thread, at most four per connection. The other managed Slack calls ran their fence on a worker before this branch and still do. |
| P1 a personal bot's `users.info` can still start in the moment before the cancellation arrives | Not changed. The message was accepted while the setting was on, the answer is thrown away, and no request starts once the cancellation has arrived. The `slack.*` tools check the setting once before their request in the same way. |
| P2 the Pool replica label | Not changed, as above. A version handshake for one label is left for a change of that contract. In the brief the marker is written with a full-width bracket, and the origin stays readable. |

These last changes are covered by tests and were not reviewed again.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Reviewed SHA (date) |
|---|---|---|---|
| `fix/channel-message-provenance` | channel-provenance lane | Shared provenance of external messages and triggers, guards, replays, ruleset | round 1 `1dc9ca420f` (2026-12-28) |

## Verification Proofs
For the name lookup (decisions 10 to 12), on macOS arm64 on the branch merged with `goat2` at `6fb06edf28`:
- The same nine crates as below: 6,048 passed, 2 failed, 4 ignored. `auto_hub_7510_standby_on...` and `force_stop_answers_when_the_engine_never_stops` failed under load and passed alone. After the round 3 fixes `goat2-host-channels` and `goat2-host-slack` ran again in full: 605 passed. Clippy with `-D warnings` and fmt pass.
- `pnpm --filter @goat2/channels-bridge test`: 160 passed, typecheck clean.
- Regression proof: without the call in the managed inbound path the 8 tests of `managed_slack_names_tests.rs` at that point fail. With the request on a worker, `a_lookup_that_waits_for_a_store_holds_up_nothing_else` fails. They start from frames without names against a local Slack API. Without the abort, `a_room_lookup_ends_with_its_caller` fails.
- `NOT RUN:` a live Slack, Discord or Telegram message, the scopes of the installed managed Slack app, and the deploy of the bridge worker.

For the first PR head, run on macOS arm64 at `d2d55f1cab` (or on the same tree just before that commit), with `TMPDIR` inside `~/.cache/goat2/scratch`:
- `cargo test --no-fail-fast` for `goat2-contracts`, `goat2-host-channels`, `goat2-host-ports`, `goat2-host-scheduler`, `goat2-host-bot`, `goat2-host-slack`, `goat2-host-mcp-dispatch`, `goat2-host-core`, `goat2-client-core`: 6,033 passed, 3 failed, 4 ignored.
  - `claude_tui_hands_off_a_private_instance_and_releases_it_on_exit` fails the same way on `goat2` at `1f3037478a`.
  - `force_stop_answers_when_the_engine_never_stops` and `ticker_loop_backs_off_on_claim_error...` failed in the full run and passed alone (timing under load).
- `cargo test -p goat2-host --test bot_runtime`: 147 passed, 4 failed. Three of them also fail on `goat2` at `da23612faa`. The fourth, `a_result_before_the_read_report...`, passed alone.
- With the default macOS `TMPDIR` more tests fail on any branch since #7628: `/private/var` counts as a sensitive workspace root.
- `cargo clippy --no-deps --tests ... -- -D warnings` for those crates plus `goat2-host-kit` and `goat2-host`, `cargo fmt --all -- --check`, `cargo check --workspace --tests`, `pnpm check:ratchets`, `check-layers.py --manifests`, `pnpm check:parity`, `pnpm -r typecheck`: pass. `pnpm --filter @goat2/client test`: 5,035 passed.
- Regression proof: with the old slash-command exemption put back, `a_bare_slash_command_from_any_channel_keeps_its_provenance` fails.
- Guard proofs, each restored afterwards:
  1. Without the Telegram arm in `provenance_from_input_source`, `goat2-host-channels` does not compile (E0004).
  2. With a new `Matrix` platform and no fixture, `channel_provenance_conformance` does not compile (E0004).
  3. Without the room field in the renderer, three conformance tests fail.
- `NOT RUN:` live Slack, Discord or Telegram round trip, a live webhook or email, the full workspace test run, and the host on Linux or Windows.
