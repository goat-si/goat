# Bot chat: a worker's raw report is no longer posted as the bot's message

Stacked on the work-notice change (`2026-12-26-bot-work-notice-grouping.md`). Class C4 (persisted state, results a person is owed).

## Cause

- A worker's report wakes its bot. `watch_child_report` then ran one timer for each report: after 120 s without an answer in that same run, the host
  wrote the title, a state word and the first 240 characters of the report as a result of the bot.
- A bot that ends the wake with `NO_REPLY` because more work is running looked the same as a bot that forgot. Two workers and a third one that merges
  their results gave two raw lines, and then the real answer.
- An answer settled only the reports of its own run, so a later answer that covered everything did not settle the earlier reports.
- The reports were kept in memory. A restart lost them. A person's Stop, and any question the bot asked, dropped them without a word.

## Decisions

- Results are held in `<dataDir>/bot-held-results.json` (`goat2_host_ports::bot::held_results`, pure rules; `guards/held_results.rs`, the host side).
  One task for each thread looks at them every check interval while something is held.
- Completed results wait while the bot has work left (`work_handed_on`: children, the work ledger with remote and launched work, questions to the
  person, pull request watches). Then the bot is woken once for all of them. Only without an answer to that wake does the host write one short line
  for each result, with `work` and without any text of the report.
- Upper bound for work that never ends: 30 minutes. It is longer than the watchdog's stall alert (20 minutes), so a hanging worker is dealt with first.
- Failed and stopped results do not wait behind other work: the wake goes out after the usual 120 s, or after 5 minutes when the bot is busy.
- An answer settles the reports its run carries. When the run read a worker's report, its answer also settles every other completed report the bot
  had read: that is how a bot sums up chained work. It never settles another worker's failed or stopped result. Any other answer (to the person,
  another bot, a routine, a pull request update) settles only what its run carries. The cost is that the bot can be asked once more about
  something it already said there; the wake lets it answer that in one sentence.
- A question the bot asks settles only the reports its run carries.
- A wake that still waits in the queue is taken back when its results are settled: by an answer, by the short line, or by the person's Stop. The
  thread checks before it takes its queue and right after a line was written; a wake still on its way is refused. When only some of its results are
  settled, the wake is taken back and a new one names the rest.
- Stop: the bot is not woken again. The lines go out at once.
- An engine that fails on a report, or inputs that no run takes, give the line without a wake. The line replaces the fixed failure line of that run.
- Restart: the log decides what was told. A wake the thread never took is sent again. One that waits in the queue counts its time from the start of
  the host, and is taken back when nothing it asks for is left.
- The answer to the wake rings the phone as the answer to a worker's report does.
- While another machine of the Pool speaks for the bot, nothing is written here and the result stays held for a day.
- The bot is woken only when the thread was quiet at two looks in a row: a worker that just ended may be about to report.
- iOS showed a result that asks the person something as a plain message. With the short line that hid the question. It is now a result of its own that
  starts open, as on Android.
- Android read the opened report only from the line's text. It now reads the bot's log, redacted, as web does.

## Not part of this

- Results of threads started with `thread.launch` and of workers on other machines reach the bot as a wake without this safety net, as before. They
  count as work that is left. If the bot stays silent on them, no line follows.
- The scheduler's own line for a routine is unchanged.
- A crash between the log line of a report and the write of the file (one call later) loses the hold. The report still wakes the bot.

## Merge with goat2 after v0.1.0 (2026-12-28)

- `goat2` @ `7a4540fd70c` is merged. It contains the work-notice change (#7463, landed in #7547).
- Whether a text is an answer is now decided by `visible_bot_reply` here too: for a worker's silent report, and when the log is read again at a host
  start. A stored `NO_REPLY` line settles nothing.
- `goat2` lowered the line ceiling of `goat2-host-core` to its exact size. `GuardOptions` moved to `goat2_host_ports::bot::guard_options`, and the
  callers of the held-result hooks, `may_send` and `sent` call the bot runtime directly. Behavior is unchanged and the ceiling was not raised.
- A reply that only delivers files has no text, so it does not settle a held result: the bot is asked once more or the short line follows.
