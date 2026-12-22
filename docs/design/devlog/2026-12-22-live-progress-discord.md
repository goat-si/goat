# Live progress for Discord, both modes

- **Date:** 2026-12-22
- **Base:** planned and reviewed on `goat2` at `041eafec5547e2a94bb20b41e5031f5589c0a242`, delivered on `a4d11dbbb1eb7a47c62d19a7c83bf8feecae9110`
- **Class:** C4 (outbox ordering, authorization of Stop, persistence of message ids)
- **Status:** Built, both modes
- **Parent:** [Unified live progress](./2026-12-22-unified-channel-live-progress.md), PR 3. This file is separate because PR 2 (Slack) edits the parent at the same time.

## Goal

A Discord turn shows typing, one message with phase, plan and Stop, and then the answer. Personal bots and one-click connections share the code. It works with the bridge that is deployed today.

## Surfaces

| Turn | Mode | Progress is shown in | Reached through |
|---|---|---|---|
| Normal message | Personal bot | A new channel message | Bot token |
| Slash command | Personal bot | The command's own reply (`@original`) | Interaction token, then the bot token once that expires |
| Slash command | One-click | The command's own reply | Bridge `edit_interaction_original`, then `edit_message` in servers |

The bridge passes `components` through on every edit, answers a button press with a silent acknowledgement (type 6) and forwards the button's id as text. Stop therefore needs no bridge change.

## The one hazard

The answer replaces `@original`. A progress write, a clean-up or a sweep that lands later would destroy a delivered answer. Rules:

1. Each interaction has one shared `OriginalReply`: a write lock, the flags `answered`, `closed` and `unsettled`, and the ledger row of the progress message in it.
2. A progress write holds the lock for at most 5 s. The outbox takes the same lock before it claims its row, so an answer waits for at most one write in flight, and a wait that is cancelled leaves the row pending.
3. `answered` is set before the answer is sent and taken back only when Discord clearly refused it. A sender that is cancelled halfway counts as delivered. Progress never writes or deletes the message again: an edit reports `Gone` (typing continues while the run goes on), a delete is done without a call, a closing text becomes a follow-up message.
4. `closed`: progress wrote its last words, or the message is gone. The next answer is a follow-up message.
5. `unsettled`: a progress write got no clear answer (timeout, 5xx, lost connection) and may still land. A later success does not clear it. The answer goes out as a follow-up. If no progress shows yet, Discord would put the first follow-up into the same message, so the outbox first deletes the reply, or closes it where the bridge cannot delete. This needs no access to the channel, which a slash command does not guarantee.
6. The ledger row is removed before the answer is sent and put back if it was refused. If the row cannot be removed, the answer is a follow-up. The driver writes the row right after a post and takes it back if an answer got there first. A crash can leave a progress message behind, not delete an answer.
7. The clean-up of a new connection looks up the interaction that still shows the message and uses its lock and flags. It also skips rows that are no longer in the ledger.
8. Every answer that edits `@original` sends `components: []`, because Discord keeps the Stop button otherwise.

The interaction token stays in memory. The ledger stores channel and message ids only.

## Deleting

| Case | Result |
|---|---|
| Run ended, message still holds progress | Deleted and `closed` |
| Superseded or disconnected while the run goes on, reply still waits for its answer | Text "Live updates have ended…" without Stop. The answer may still replace it |
| One-click, deployed bridge. It answers `delete_message` with `unsupported_action` and `delete_interaction_original` with `missing_target`, both 400 | The same text without Stop, through an edit |
| One-click direct message after a restart | Not reachable. The row is dropped |

## Two slash commands at once

Unchanged: the first command's reply takes the first answer and later answers follow it. A plan to give each answer its own reply was dropped after the audit, because notices and results of one run cannot be told apart from two runs. The second command shows progress in its own reply, which leaves when the run ends.

## Stop

- Button `custom_id`: `goat:stop:<128-bit token>`. The existing turn tracker checks connection, channel, initiator and single use. `TelegramStopControl` gains a `reason` with a default.
- Who may press: `admit_event` runs unchanged (lease, bot, server, channel scope, link, duplicate) and gives the runtime ceiling. An unlinked workspace member never gets more than `auto`, as in Telegram and Slack.
- Personal bots acknowledge the press with type 6. A refusal is a private follow-up message. The press never becomes a prompt.

## Files

| File | Change |
|---|---|
| `live_progress/discord.rs` | New. `DiscordTarget` (`LiveTransport`), `OriginalReply`, Markdown escaping, outcomes |
| `live_progress/hop_discord.rs` | New, at most 120 lines. `DiscordHop`: credentials, lease, route and cadence per mode, delete fallback |
| `live_progress/hop.rs` | `bridge_error` becomes `pub(super)` |
| `live_progress/mod.rs`, `ledger.rs` | Module lines, `disown` and `remember` for ledger rows, a re-check before each swept delete, a new sweep after a restart inside the process |
| `live_progress/render.rs` | `Closing::Ended` in both languages |
| `live_progress/tests.rs` | The boundary test knows the second hop file |
| `discord/rest_live.rs` | New. `DiscordLiveCall` and the direct call. It asks the shared limiter without waiting |
| `discord/rest.rs`, `rest_interactions.rs` | Trait methods `live_call` and `ack_component`, `components: []` on answers |
| `discord/outbox_store.rs` | `reply_state`, as for Telegram. Reading the next due row and claiming it are two steps |
| `unified_discord_turns.rs` | New. Event source, `follow`, sweep, Stop |
| `unified_discord_interactions.rs` | `original_edited` becomes the shared `OriginalReply`, lookup by message for the sweep |
| `unified_discord_outbox.rs` | Takes the reply before an answer, one-click sweep |
| `unified_outbox.rs` | `outbox_read` for Discord |
| `unified_runtime.rs` | `follow` after a local delivery, Stop before admission, sweep, breaker reset, leave on disconnect |

A turn that a Hub on another machine runs is not followed (PR 6).

## Cadence

Typing every 8 s, because Discord shows it for 10 s. Edits every 1.5 s in a direct message and 4 s in a server, or 2.5 s and 5 s on the shared one-click bot. One-click stops typing once the message is visible. First message after 1 s.

## Limits taken

- An interaction token is used for 14 of its 15 minutes. After that, servers are reached with the bot. A one-click direct message cannot be reached, so its last edit in that window says "Still running. Open GOAT to follow."
- After an interim answer took the slash reply, the rest of that run shows typing without a message or Stop.
- One-click direct messages show no typing, because the bridge only types in servers. Discord's own "thinking" line covers the first second.
- In a server channel the bot cannot see, a slash command works but the bot has no other way in. A run longer than 14 minutes leaves its last progress text and a Stop button there, and its answer cannot be delivered, as before this change.
- If the first progress write is lost and clearing the reply also takes longer than 5 s, Discord may put the answer into that reply and the late clearing can still remove it. This needs two slow calls that arrive out of order.
- One-click deletes leave the text "Live updates have ended…" until PR 4 is deployed.

## Proof

| Rule | Test |
|---|---|
| Same calls and outcomes in both modes | `both_modes_show_the_same`, `both_modes_read_discords_refusals_alike` |
| Late progress never touches an answer | `progress_never_touches_a_reply_an_answer_took` holds a write open while the outbox waits |
| Cancelled and refused answers | `a_cancelled_answer_keeps_the_reply_and_a_refused_one_returns_it`, `quitting_during_an_answer_leaves_nothing_to_clean_up` (real runtime) |
| Unknown progress write | `an_unknown_write_sends_the_answer_elsewhere`, with a success after the 502. `an_answer_after_a_lost_first_write_clears_the_reply_in_both_modes` |
| Delete fallback | `a_bridge_that_cannot_delete_gets_an_edit`, with the bridge's real codes |
| Crash and restart | `a_message_left_by_a_crash_is_deleted_by_its_id`, `a_clean_up_respects_a_reply_that_is_still_known`, `a_restart_cleans_up_in_both_modes` |
| Stop | `only_the_person_who_asked_can_stop_the_run_in_both_modes`, `an_unlinked_member_stops_with_a_lower_ceiling` |
| Whole turn | `a_slash_command_is_answered_in_its_own_reply_in_both_modes`, `a_normal_message_gets_its_own_progress_message` |

Each of these seven changes makes at least one test fail: marking `answered` only after the call, clearing `unsettled` on success, sweeping without the known reply, leaving out `components: []`, writing without the lock, keeping the ledger row, and admitting a press as a message.

## Reviews

- Plan audit (independent, read-only): go with fixes, three P1, all accepted. A cancelled answer was treated as refused, a later success cleared an unknown write, and the sweep ignored replies that were still waiting. Its notes on the claim order, the deleted reply, the closing follow-up, ledger errors and notices on a dead connection are fixed too.
- Diff review 1 (independent, fresh): one P1. After a lost first progress write the answer went to the channel, which a slash command may not reach. It now clears the reply and uses a follow-up. Also fixed: a retried delete forgot that the run had ended, a row written after an answer took the message, a bridge that cannot be reached counted as an unknown write (the check existed for answers but never matched a real connection error, so one-click answers are now tried again for a few seconds too), and Stop's ceiling had no test.
- Diff review 2 (same reviewer): PASS, no P0 or P1. Its P2, two slow calls out of order, is listed under the limits.

## Not run

- NOT RUN: calls to real Discord or the deployed bridge. The fake bridge follows `packages/channels-bridge` at `041eafec55`, and with its deletes switched on the actions and fields of PR 4 (`fbab10c1f9`), compared by reading the source.
- NOT RUN: the workspace test suite. This change touches one crate.
