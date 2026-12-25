# Bot chat shows only what is for the person

## Goal

A bot chat holds the person's messages and what the bot says to them. It shows no notes the bot writes to itself, no
raw engine directives, one receipt for a burst of messages, and no "I finished without writing a reply" under an answer.

## Baseline & Audit Evidence

Baseline `6542e8a2c3` (2026-12-25). One production run was reported by the coordinator, the causes below were read in the code.

- Reported: a `commentary` message with `::browser-complete{...}` showed as a bubble and replaced the card's excerpt. A
  heartbeat that ended with `NO_REPLY` still showed its commentary. The owner saw this more on iOS than on the web.
- Reported: two quick steers gave two identical host receipts about one second apart. Three messages that were answered
  together were followed by the fixed no-reply line.
- Read: `goat2-thread-store/src/fold/event.rs` wrote the excerpt from every assistant message.
- Read: `goat2-host-bot/src/bot/guards.rs` settled one message per receipt and one per result.
- Read: Codex names a message's phase when it starts, but the driver dropped it, so commentary streamed unmarked.
- Read: the web folds settled commentary into "Worked for", and `botChatRows` leaves that row out. iOS used the phase for
  its status label only. The Android bot chat never looked at it and had no rule for text after an answered run.

## Decisions

- A result still answers the oldest open message (host and clients). Only the fixed no-reply line looks at every message
  the run carried when the last result was written. GOAT tells a bot to answer a steer first and then finish the earlier
  work, so the wider rule would drop that work's final message. Found by the plan audit, agreed by the coordinator.
- One line written for a run is the receipt of every message the run carries. A steer the engine gives back is owed its
  own receipt again.
- A failed run that still owes an answer says so, also after a result.
- `commentary` and `partial_answer` never show in a bot chat. A message without a phase does.
- A line that is only `::name{...}` comes off outside fenced code, except `::artifact-template{...}`. The rule is in
  `goat2-contracts/src/leaf_directives.rs`. Rust and TypeScript read the same vectors.
- The host keeps back the live text of messages Codex starts as commentary, and of bot runs that no person's message
  joined. That text stays in memory for a cut answer. Commentary that a provider retry cuts is dropped, because it would
  be stored without its phase and then read as an answer. Found by the code review.
- A partial answer is not the reply of a run that fails, and a working note is not the result of a scheduled run.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_bot_commentary_leak` | bot commentary lane | host, shared client core, web, iOS, Android | see the pull request |

## Verification Proofs

- Web, before the fix: 6 of the new cases failed. After it: 95 passed in the four touched files, 41 shared vectors passed.
- Rust at `789eb0abf5`: `bot_runtime` 127 passed, `core_behaviour` 397, `goat2-host-core` 739, `goat2-contracts` 1072. At
  `c92e66a5ca`: `goat2-host-ports` 680, `goat2-host-scheduler` 158. Clippy with `-D warnings` is clean for the changed crates.
- Without the fix (source `6542e8a2c3`): 12 of the 127 `bot_runtime` tests and the card excerpt test in `log_and_fold` fail on
  their assertions. The four tests added after the code review also fail on `8fffc06de8`, the commit that was reviewed.
- `core_behaviour` found that the first version of the mute took every assistant message that starts, also one without a
  phase. Fixed in `68bb393c5b`.
- iOS: `BotCleanChatTests` 9 passed, six related classes 114 passed. Android: four classes, 40 passed. A run of 27 related
  classes passed 522 of 523. The one failure, a custom avatar check in `LiveTF3AndroidGoatBotParityTest`, also fails in that run
  at `6542e8a2c3` and passes alone.
- NOT RUN: the full iOS suite, other Android flavors, and a check on a paired device.

## Open Gaps

- An engine that never names a phase (ACP text before a tool call) still shows that text once it settles.
- On Android, words the bot writes after an answered run can show again after the thread's log is reset, until an older
  page is read.
- Live Slack streaming sends raw text, so a directive inside an answer can still show there.
- The Live Voice context still includes commentary.
- Mobile coding threads also leave raw directive lines out, because they share the text cleaner. The web's do not.
