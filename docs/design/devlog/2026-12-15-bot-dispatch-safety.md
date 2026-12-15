# Bot dispatch safety, reply sinks, empty input footers and bounded briefs (2026-12-15)

Lane B3 of Wave 1. Base `goat2` 6d9cc461a3. Branch `goat2_board_c1c_bot_guards`.

## What changed

- **Dispatch safety without the switch.** With `GOAT2_BOT_WATCHDOG` on, the work ledger decides a
  bot's delegation as before. With it off, the ledger and its supervisor stay off (no lanes, no
  fan-out pause, no ledger entries), but a bot's `task.create` / `thread.start` still passes a
  safety gate: a duplicate of work the bot runs, or that another call of this process is starting,
  gets JOINED_NOTE (`DispatchDedup::SharedInflightResult`); work the person stopped gets
  STOPPED_AGAIN (`DispatchGuard::UserStopCooldown`) for 24 hours unless the person resumed it.
  The gate reads the bot's workers from the store under the ledger's lock and keeps only the
  in-process claims (`crates/goat2-host-ports/src/bot/dispatch_safety.rs`,
  `crates/goat2-host-bot/src/bot/work_ledger/safety.rs`). The ledger now remembers the person's
  resumes (`WorkLedger::resumes`, `resume_at`), so a stop the store shows from before a resume
  no longer blocks.
- **Reply sinks.** `ExecutionOrigin`, `ReplySink`, `DeliveryTarget` and the durable
  `ReplyObligations` live in `crates/goat2-host-ports/src/bot/reply_sink.rs`. The guards
  (`crates/goat2-host-bot/src/bot/guards/reply_sink.rs`) enforce them: a run whose input or run
  is marked `InternalBoard` is refused `goat_send_to_user`, its final answer is withheld (so a
  channel mirroring the bot chat gets nothing either), and `bot.notes_change` refuses it. A
  person's message carried by such a run becomes an obligation in
  `<dataDir>/bot-reply-obligations.json`, waits for the workers still at work, wakes the bot,
  and is settled exactly once by the run that carries its own wake input, after that reply is
  written (or the fixed no-reply line when that run had nothing to say and no work is left); an
  unrelated reply on the thread never settles it. At start the host releases obligations whose
  workers reported while it was down, settles one whose wake reply is already in the log, and
  wakes the bot for the rest.
- **EmptyPromptFilter.** `crates/goat2-host-ports/src/bot/empty_prompt.rs` (46 phrases in 13
  languages). Wired into the bot's final answer and child fallback lines (an empty
  `NEEDS INPUT:` footer is dropped) and the proactive harvester (a question that asks nothing is
  not surfaced as Needs You; approvals and real questions still are).
- **Bounded brief children.** `brief_select::select` keeps the newest 15 children in a bounded
  heap and every open child, so a brief no longer sorts all of a bot's historical workers.

## Open items

- Board work marks its inputs with `guards::reply_sink::mark_input(.., ExecutionOrigin::InternalBoard)`
  when the board lane lands; until then no production caller marks a run internal.
- With the switch off, remote work is deduplicated only while its call is under way (its worker
  has no card here).

## Verification

See the PR for the exact commands and results on the final head.
