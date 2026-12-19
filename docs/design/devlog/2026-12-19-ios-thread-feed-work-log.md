# iOS thread feed: work-log folding (lane s7, branch `goat2_nt_ios_s7_thread_feed`)

Base: `origin/goat2_native_ios_trunk` e7a04deceb7. RN truth: `origin/goat2` 65516bca12 under `apps/mobile/src/**`, plus the
work-log helpers it imports from `packages/client-runtime/src/work-log/presentation.ts` and
`packages/goat2-client/src/work-log/presentation.ts`.

## Owner complaint

The native feed drew every tool call as its own bordered card with a status glyph, a duration and a chevron, drew a
file edit as a second bordered card with the unified diff open inside the feed, showed a copy glyph and a time under
every assistant message, and middle-truncated commands and paths. RN draws none of these. RN groups a turn's work into
one-line rows, folds a finished turn under "Worked for …", and shows reply actions only under the turn's last reply.

## RN folding rules (file:line at 65516bca12)

Paths are under `apps/mobile/src/` unless they start with `packages/`.

### 1. What forms a group (`lib/threadActivityGroups.ts:57-161`)

- Adjacent activity entries join one group. Any non-activity entry (a user or assistant message, an html render, a
  sent message, an MCP app) closes the open group (`:127-132`). A message with no text and no attachments is
  skipped; an attachment-only message stays (`:45-51`, `:123-125`).
- A new group starts when the run changes, when the attempt changes (non-subagent items), when an item switches
  between subagent and non-subagent, or when two subagents belong to different provider turns (`:139-152`).
- Standalone items always sit in a group of their own: an answered question, a context compaction, a handoff, a
  notification, and every prominent item (`:134-157`). Prominent means fork, thread created, a warning or error
  system notice, human handoff, proposed plan, secret request, a running screen cell (`lib/threadActivity.ts:345-355`),
  and a failed provider error (`:596`).
- A delegate spawn (`task.create`, `thread.start`, `t3_thread_start`) that is running or completed, did not fail, and
  whose child shows up as a subagent in the same run is dropped, so the subagent row stands for it (`:92-121`). A
  declined or stopped spawn stays.

### 2. Which rows show (`lib/threadActivity.ts:651-662`, `:1572-1576`)

- A tool-like item that is still neutral (running, not failed) is hidden unless it is prominent, stopped, declined or
  idle, or it belongs to the active run while work is live.

### 3. Turn folds (`lib/threadActivity.ts:793-1023`)

- Entries after a user prompt belong to that prompt's run (imported runless messages key as `runless:<prompt id>`,
  `:740-750`, `:828-845`).
- A run never folds while it is the unsettled latest run, while a runless turn is live, when it was interrupted (it has
  a `run_interrupt_result` item), when it failed (latest run failed, or a top-level failed error item), or while any of
  its messages still streams (`:880-889`, `:672-692`).
- Inside a folded run everything hides except the run's last assistant message, every reply the provider marked
  `final_answer` and every finished substantive reply with no phase (`lib/threadActivity.toolCallVisibility.ts:76-94`;
  substantive means at least 260 characters, or a heading, fence, table row or list line,
  `packages/shared/src/assistantReplyText.ts`), the assistant message just before an answered question
  (`:763-791`), html renders, sent messages, MCP apps, the
  latest compaction divider, and any group holding a prominent item, an answered question, a notification, a handoff
  or a still-working subagent (`:896-922`).
- A fold appears only when it hides real work, compaction dividers aside (`:926-932`). It sits where its first hidden
  entry was (`:983-1003`).
- Label: "Worked for {duration}" (or "Worked"); "You stopped after {duration}" (or "You stopped this response") when the
  latest run is interrupted or cancelled (`:950-958`). Duration is the latest run's start-to-complete time, else prompt
  time to last entry time (`:937-949`), formatted by `packages/goat2-client/src/shared/orchestrationTiming.ts:51-69`
  (`850ms`, `4.2s`, `42s`, `1m 5s`, `1h 2m 0s`).
- Each steer after the run has output starts a segment with its own fold, "Continued for {duration}", keyed
  `<run>:steer:<steer id>` so each segment opens alone (`:959-981`). Back-to-back steers split once (`:834-840`).
- A group with deferred server history and no fold gets an "Earlier work" fold of its own (`:1005-1021`).
- While the active run works, a "Working for {live seconds}" row that does not respond to taps sits before the run's
  first output (`lib/threadLiveFold.ts:8-74`, `features/threads/RunFoldWorking.tsx:6-25`, ticking once a second).
- All folds start collapsed (`features/threads/ThreadFeed.tsx:226-231`).

### 4. Work rows inside a turn (`lib/threadActivity.ts:1553-1773`)

- Within a visible group, consecutive non-prominent, non-error, non-notification items form one run of work. A
  prominent item or a failed provider error breaks it and stands alone (`:1561-1571`, `:1613-1629`).
- A run of one non-reasoning item draws as that item's own row. It carries the group's id and label so an opened row
  stays open when a second call joins (`:1688-1699`; `features/threads/thread-feed/useThreadFeedRowActions.ts:44-59`).
- Two or more items, or a lone thought, collapse under one group header (`:1732-1756`): glyph, one-line summary, line
  counts for a settled all-edit group, chevron. Expanded, the items list below it (`:1757-1772`).
- Settled summary (`packages/client-runtime/src/work-log/presentation.ts:808-930`): all thoughts read "Thought" or
  "Thought (×N)". Otherwise items count by action ("Ran 3 commands", "Changed 2 files", "Read 4 files", "Listed files 2
  times", "Searched code 2 times", "Searched the web 1 time", "Used browser …", "Used device controls …", "Created 1
  thread", "Used 2 tools", "Received 1 update", `:671-708`). Edits and reads count distinct files (`:634-669`). Two or
  more of read, list and code search merge into "Explored 3 files, 2 searches, 1 list" (`:710-728`, `:851-872`). At
  most three phrases show, chosen by priority (command, edit and thread actions first; other and update last,
  `:745-789`) and kept in feed order. The rest becomes "performed N other actions" (`:889-920`). Phrases join as "A and
  b" or "A, b, and c" (`:921-929`).
- Live summary (the group holds the active run's latest in-progress item, or is the feed's tail while working): the
  latest item's present-tense label, or "Thinking"/"Thought" for reasoning (`lib/threadActivity.ts:1670-1679`,
  `lib/threadLiveToolSummary.ts:10-37`). While collapsed and live, the latest thought's bold heading or first sentence
  shows above the header, up to four lines (`:1653-1669`, `features/threads/thread-work-log.tsx:1615-1634`,
  `packages/goat2-client/src/work-log/presentation.ts:85-92`).
- Header glyph by summary kind (`features/threads/thread-work-log.tsx:1832-1866`): read and list use file, edit uses
  diff, command uses command, search, code search and browser use search, reasoning uses thought, device uses iPhone,
  thread create uses a bubble, everything else uses fanout. Glyphs are the six 14pt, 1.5px micro-glyphs
  (`features/threads/WorkLogMicroGlyph.tsx`).
- After the last row, a "Thinking" row (or "Waiting on N subagents") holds the place of the next output while the turn
  works and no reply streams (`lib/threadActivity.ts:1360-1385`, `features/threads/thread-work-log.tsx:1699-1721`).
- A turn's diff stat (+N −N, chevron) rides on its fold row or its first work header, else under its last reply
  (`lib/threadActivity.ts:1386-1418`, `features/threads/thread-feed/renderFeedEntry.tsx:95-100`, `:246-253`).

### 5. Errors and approvals

- A failed provider error is prominent. It never folds into a group and draws as a red row with the message, log and
  time (`features/threads/thread-work-log.tsx:1022-1109`). A usage limit draws in the warning tone.
- A run that failed never folds, and its groups split into one row per item (`lib/threadActivity.ts:1319-1341`).
- A failed tool call (non-zero exit, failed lifecycle, error output) stays inside its group. Its row draws the glyph at
  40% danger tint (`thread-work-log.tsx:1340-1348`). The header only adds "tool call failed" to its spoken label
  (`:1605`).
- Pending approvals and questions are not feed rows. They sit above the composer (TICKET-10). Answered questions are
  standalone rows that never fold.

### 6. Taps, long-presses, motion and state

- Group header tap toggles the group with a selection haptic (`thread-work-log.tsx:1642-1645`). Headers are at least
  44pt tall (`features/threads/work-log-layout.tsx:8-12`).
- Row tap expands its details when it has any (command and arguments, output, inline diff for edits, reasoning text,
  answer history), with a selection haptic. A notification row for a child agent opens that thread instead
  (`thread-work-log.tsx:1297-1309`). Rows without details show no chevron (`:1417-1426`).
- Row long-press copies the row text (summary, detail, full detail) with a selection haptic and shows "Copied" for
  1.2 s (`:1310`, `thread-feed/useThreadFeedRowActions.ts:14-29`). Error rows copy on long-press and do not expand.
- Run fold tap toggles the turn (`thread-feed/RunFoldButton.tsx:50-54`). Its chevron points right and turns 90°. Row
  and group chevrons point down and turn 180° (`thread-work-log.tsx:214-252`) over 180 ms
  (`packages/motion/src/tokens.ts:11`).
- An expanded group lists its rows in a box at most 256pt tall that scrolls on its own, with 12pt fades at the edges
  that show only when there is more to scroll (`thread-work-log.tsx:441-442`, `:654-872`).
- Subagents: one subagent draws as its row in a card. Two or more draw a header ("N subagents", status counts such as
  "2 working · 1 done", elapsed time, up to three provider avatars) that opens the rows
  (`features/threads/thread-subagent-group.tsx:94-235`, `packages/client-runtime/src/state/subagentDisplay.ts:27-42`).
- Opening or closing anything keeps the toggled row where it is (`thread-feed/useThreadFeedDisclosureMotion.ts:96-141`).
- Fold state lives as long as the thread screen. Scrolling away and back keeps it, and leaving the thread resets it
  (`ThreadFeed.tsx:226-232`). When the latest run changes, the previous run's opened fold closes. A run that goes from
  running to interrupted opens (`thread-feed/useThreadFeedSettleAnchor.ts:30-53`). Jumping to a message inside a closed
  fold opens it (`ThreadFeed.tsx:364-374`). An expanded group remembers its inner scroll position
  (`thread-work-log.tsx:707-716`).

### 7. Reply chrome

- User message: the bubble, then a right-aligned row with the time and then a copy button
  (`thread-feed/renderMessageEntry.tsx:527-583`).
- Assistant message: the copy, fork and read-aloud buttons and the time show only under the turn's last reply once the
  turn settled (`renderMessageEntry.tsx:85-93`, `:650-683`). Earlier replies in the turn have no footer.
- Labels truncate at the tail on one line (`features/threads/work-log-layout.tsx:71-92`).

## Native rebuild

The pull request description lists the row-by-row difference against the trunk and the native look deviations.

