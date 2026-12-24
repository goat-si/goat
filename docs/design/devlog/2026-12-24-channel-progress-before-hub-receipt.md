# Progress and thread tracking no longer wait for the Hub

Class C3: `goat2-host-core`, `goat2-host-channels` and `goat2-host-slack`. Base `3fee35b6f3`. Follows the live progress of
[2026-12-22](./2026-12-22-unified-channel-live-progress.md) (#7084).

## What went wrong

A Slack mention was answered, but its delivery ended with `Hub writes still active`. No progress was shown, and the
conversation was forgotten, so a later reply without a mention was ignored.

With the automatic Hub, `ask` on a bot's thread returns only after the Hub receipt, and the actor holds that receipt
until the turn ends (`bot_write.rs`, `Writes::leave`). `deliver_inbound` then seals, which fails when another bot write is
active. The connectors started progress and settled the conversation after all of that, and took any error for "not
accepted". Moving the progress in front of `write.seal` alone would still have started it after the turn.

## Decision

| Layer | Change |
|---|---|
| Actor | `InputAck.repeated` tells a redelivery, answered from the log, from a new input |
| Host commands | `ask_answered` calls back when the actor accepted the input, before it waits for the receipt |
| Connector seam | `deliver_inbound` takes `OnAccepted`. An error after it means unconfirmed. An error without it means not accepted |
| Connectors | On acceptance they start progress and keep the conversation. Without it they undo what they reserved |

- The error still goes upstream and the deduplication keys are still recorded only after the seal. The message is
  redelivered until the Hub has it, and the thread answers a redelivery from its log.
- A redelivery gets progress only while its thread works and nothing is shown for it, as after a restart
  (`LiveProgress::wanted`).
- The runtime remembers which accepted inputs are unconfirmed, and in which thread (`Unconfirmed`, in memory, at most
  1024). A redelivery goes to that thread even after a `/new`, and one the Hub turns away posts no failure notice over
  the answer.
- Discord also dropped the conversation and posted a failure notice for a message it went on to answer. Both stop once the
  input is accepted. A `/new` thread id now comes from the message, so its redelivery finds the same thread.
- Telegram stored its conversation before the delivery already. Only its progress was late. Sidecars show no progress.
- The bridge handled frames one by one, so a Stop press waited behind the message whose run it should end. Stop presses
  now have their own queue.

## Left as it is

- A personal Telegram or Discord bot still handles its messages one by one, so its Stop button acts after the turn when
  the automatic Hub is on.
- One worker handles all one-click messages in order, so a message sent during a turn is accepted, and gets its progress,
  once that turn is confirmed or has failed to be.
- A conversation whose Hub is another machine still has no progress here, and an error from that machine does not say
  whether the input was accepted.
- Why the seal overlapped another write in the reported case is not known.

## Tests

| Test | Before the fix |
|---|---|
| `a_message_the_hub_does_not_confirm_keeps_its_progress_and_its_thread` (Slack) | Fails: no progress message |
| `an_unconfirmed_command_is_answered_in_both_modes` (Discord) | Fails: "couldn't process that request" |
| `a_stop_press_overtakes_the_message_whose_run_it_ends` (bridge) | Fails with one queue |
| `an_input_is_accepted_during_its_turn_even_when_the_seal_fails` (host) | Fails when the callback waits for the receipt |
| `a_message_the_bot_did_not_take_leaves_no_progress_and_no_thread` (Slack) | Passes: guards the refused case |

One independent review of the first version found that a refused redelivery on Discord could overwrite the running answer.
`Unconfirmed` is the fix, and the Discord test covers it. Its two other findings are the first and third points above.

NOT RUN: a real Slack, Discord or Telegram workspace.
