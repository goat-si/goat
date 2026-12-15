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
  `crates/goat2-host-bot/src/bot/work_ledger/safety.rs`). Only the person's resume lifts a stop:
  a person's message to the worker they stopped is recorded as their resume
  (`WorkLedger::resumes`, `resume_at`, both with the switch on and off); another worker of the
  key finishing lifts nothing.
- **Reply sinks.** `ExecutionOrigin`, `ReplySink`, `DeliveryTarget`, the durable
  `ReplyObligations` and `InputMarks` live in `crates/goat2-host-ports/src/bot/reply_sink.rs`.
  The guards (`crates/goat2-host-bot/src/bot/guards/reply_sink.rs`) enforce them: a run whose
  input (`mark_input`, stored in `<dataDir>/bot-reply-sinks.json` before the input may be sent,
  refused when it cannot be stored) or run (`mark_run`) is `InternalBoard` is refused
  `goat_send_to_user`, its final answer is withheld (so a channel mirroring the bot chat gets
  nothing either), and `bot.notes_change` refuses it.
- **Owed replies.** A person's message carried by an internal run becomes an obligation in
  `<dataDir>/bot-reply-obligations.json` (when that write fails, the person gets the fixed
  no-reply line at once). It waits for the workers still at work; then one wake at a time per
  thread asks the bot to answer, and only the run that carries that wake settles the obligations
  bound to it, after its reply is written. A wake run without a reply releases them (to wait for
  work left, or for another wake); after three wakes, or when a completed wake run left no work,
  the fixed no-reply line answers them. At start the host releases obligations whose workers
  reported while it was down, settles those whose wake run's reply is in the log after the seq
  stored when the run took the wake, releases lost wakes and wakes the rest.
- **EmptyPromptFilter.** `crates/goat2-host-ports/src/bot/empty_prompt.rs` (46 phrases in 13
  languages). Wired into the bot's final answer and child fallback lines (an empty
  `NEEDS INPUT:` footer is dropped) and the proactive harvester (a question that asks nothing is
  not surfaced as Needs You; approvals and real questions still are).
- **Bounded brief children.** `brief_select::select` keeps the newest 15 children in a bounded
  heap and every open child, so a brief no longer sorts all of a bot's historical workers.

## Decisions

- Messages between two bots are not marked internal automatically: the first version did, and
  review round 1 showed it withheld the answering bot's reply with no path back to the asking
  bot. Internal work is marked explicitly by whoever starts it; the board lane calls
  `guards::reply_sink::mark_input(.., ExecutionOrigin::InternalBoard)` when it lands.
- With the switch off, remote work is deduplicated only while its call is under way (its worker
  has no card here).

## Verification

See the PR for the exact commands and results on the final head.
