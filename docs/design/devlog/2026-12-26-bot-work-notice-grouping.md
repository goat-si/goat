# Bot chat: results of background work are one line

Base `goat2` @ `e11229e8304`. Class C4 (an optional field on a log line), with web, iOS and Android.

## Cause

- When a worker ends and its bot does not report it in time, the host writes the result itself (`format_child_fallback` in
  `crates/goat2-host-bot/src/bot/guards/promise_and_reports.rs`). The line was only text, "title finished: first 240 characters".
- Web and desktop drew every such line as an answer of the bot (`apps/web/src/timeline/projectThread.ts`, `user.notified`), so each result was
  a message of its own, with whole commit ids and an English verb. A title such as "photo-app · #218" is the worker's title, set by the bot.
- iOS and Android already folded these lines and already read an optional `work` object. No host wrote it.

## Decisions

- `UserNotified.work` (`kind`, `title`, `state`, `threadId`, `runId`, `taskId`) names the work. Only lines the host writes itself carry it. The answer of
  a scheduled run never does. The field is optional, so older clients and older hosts keep working.
- The text stays for channels, previews and older clients. Its state word follows the language of the title and report.
- The same thread is the same work. Several results of it in one row are one line with the newest state; the earlier ones are inside.
- Results of different works that follow each other share one row with a count. A row ends at any visible message, so an answer keeps its place. The
  same work reporting again after an answer starts a new row there.
- A result that asks the person something has a row of its own. A failure shows on the closed row.
- A stored line without `work` folds only when it repeats a `child.reported` line of the log, or (web) starts with the title of one of the bot's
  workers. Any doubt leaves it a message.
- The opened report is the worker's whole report from `child.reported` (up to 8 KB), with a way to the worker's thread.
  The log keeps that text as the worker wrote it, so web redacts it with the shared rules before it shows.
- Web: while find is open every line is its own message again, as for messages of other bots. The chat export is unchanged.

## Not part of this

- The rule lives in each client (`botWorkNotices.ts`, `GoatBotWorkResult.swift`, `LiveGoatBotWorkResults.kt`). Moving it to `goat2-client-core` is open.
- iOS shows the report of `child.reported` without redaction, as before this change.
- iOS and Android start a new row after a long pause between results, because their chats show a time stamp there. Web has no such stamp.
