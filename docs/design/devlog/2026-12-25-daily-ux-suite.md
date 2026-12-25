# Daily web and desktop UX suite

Lane P2-02. Class C3. Base `origin/goat2` `bd2d82d892`. Scope: `apps/web` and this entry. No Rust, no wire change.
Issues: #6615, #6599, #6571, #6316.

## Goal

1. A bot's open chats and its closed chats are two lists. Closed chats can be searched and any of them reopened. A tab can carry one of 8 colours.
2. Up to 3 skills can be pinned from the `/` or `$` menu and inserted with one click from the composer footer.
3. A Markdown table opens in a full-width dialog.
4. A whole bot chat exports as Markdown. Finished one-time routines fold. A bot that alerts 10 times in 60 seconds offers a mute that can be undone.
5. Hovering a URL in the terminal shows where it leads, without any request.

## Baseline (observed at `bd2d82d892`)

- The host already stores 512 chats per bot, open and closed (`crates/goat2-contracts/src/bot.rs:582`), and deletes the oldest idle closed chat when full (`crates/goat2-host-bot/src/bot/chat_tabs.rs` `open_with_max`). `bot_chat_tab` `reopen` takes a `threadId`. No UI sends one (`apps/web/src/bot-home/BotChatTabs.tsx`).
- `BotChatTabBar.tsx` has no context menu. The active chat per bot is in `localStorage` (`botChatTabs.ts` `goat2.botActiveChat.v1`).
- A scheduled task has no one-time type on the wire (`ScheduledTaskSchedule.ts`). `ScheduledTaskView.expiresAt` ends a routine, and the host then turns it off (`crates/goat2-host-ports/src/scheduled_tasks/expiry.rs`). The web adapter drops `expiresAt` (`settings/routines/hostAdapter.ts` `parseRoutineEntry`).
- The terminal reports hovered links after 250 ms of stable rows (`terminal/ghostty/surfacePointer.ts` `updateLinkHover`), and `ThreadTerminalDrawer.tsx` drops URLs there.
- Bundle: first frame "threads with a terminal drawer" 2,949,736 of 2,960,000 B gzip. `goat.bot-inspector` 21,856 of 26,000. `live-voice-session` 20,880 of 21,000. `goat.media-studio` 22,435 of 23,000.
- File limits: `ThreadColumn.tsx` has 1000 lines, `BotChat.tsx` 994, `Workspace.tsx` 985 (limit 1000).

## Design

### 1. Tabs
- `bot-home/botChatTabs.ts`: `BOT_CHAT_TABS_OPEN_MAX = 32` (open `chatTabs`, the first chat not counted, as the host counts), `BOT_CHAT_TABS_HISTORY_MAX = 512`, `closedBotChatRows` (newest closed first).
- New chat or Reopen at 32 open sends nothing and shows a translated line. A bot that already has more than 32 open keeps them all.
- `bot-home/botChatTabColors.ts`: colour per chat in `localStorage` `goat2.botChatTabColors.v1`, keyed by machine-scoped thread key, validated on read, synced between windows by the `storage` event, at most 1024 entries (oldest dropped).
- Reopen and its shortcut stay as they are. Beside it a "Closed chats" button appears with two or more closed chats and opens `BotClosedChatsPicker.tsx` (lazy): search field, title, closed time, arrow keys, Enter, Escape.
- Right click, Shift+F10 or the Menu key on a tab opens `BotChatTabMenu.tsx` (lazy): Rename, 8 colour swatches and None (radio items with names), Export chat, Close chat (not on the first tab).
- The mark is an 8 px rounded square before the title. DESIGN.md forbids side stripes, so the 3 px bar of #6571 is not used. The colour name is in the tab's accessible name. The 8 colours are tokens in `botChatTabs.css` with a light and a dark value, each at least 3:1 against the tab.
- Owner-requested exceptions to DESIGN.md: a person-chosen tab colour (§1.2 limits hue) and the pinned skills in the footer (§5.1 freezes its controls). Existing controls keep their order. DESIGN.md is outside this lane's paths, so its text needs a follow-up.

### 2. Pinned skills
- `composer/pinnedSkills.ts`: `goat2.composer.pinnedSkills.v1`, at most 3, same storage rules. `promotePinnedSkills` moves pinned rows to a "Pinned" group for an empty query. `pinnedSkillsFor` keeps only skills this thread offers. While the catalogue is unread the stored pins show.
- `ComposerTriggerMenu.tsx`: each skill row has a visible pin target for the pointer only. It is hidden from assistive technology and out of the tab order, because a listbox may hold options only. It prevents the default on pointer and mouse down, so the editor keeps focus. The option names the action with `aria-keyshortcuts` and a description, and a live region outside the listbox says the result.
- Alt+P (matched by `event.code`, never during IME composition) pins or unpins the highlighted row. A fourth pin is refused with the reason, using `aria-disabled`.
- `ComposerFooterControls.tsx`: `ComposerPinnedSkillChips`, mounted outside the permission control's condition so bot chats show it too. No border or fill at rest. No pins draws nothing. A skill already in the draft is not inserted twice. Hidden below 560 px, where `/` still lists them first.
- `useComposerTriggerSources` resolves the pins, so BotChat and ThreadColumn pass one prop on an existing line.

### 3. Table dialog
- `MarkdownTable.tsx`: Expand button beside Copy. `timeline/MarkdownTableLightbox.tsx` (lazy, outside `components/` because of its file count ratchet) draws the same children in the app Dialog with Copy as Markdown and Copy as CSV. Escape, the backdrop and Close close it, and focus returns to Expand.
- The bot chat hides the table's own tools (`botChatPolish.css:307`). Expand is exempt.

### 4. Export, routines, alerts
- `bot-home/botChatHistory.ts`: reads the whole log with `client.readAgentHistoryPage(key, before, 256)` into a private map keyed by `seq`. It never touches the open chat's scroll-back and returns folded lines too. It starts above the newest line known when the export starts, so later messages are not included and the dialog says so. It stops on `hasMore: false`, fails when a page does not advance, times out per page, and starts over once if `epoch` changes (an absent epoch counts as unchanged). An unopened tab subscribes first and waits for its cursor.
- A chat on another machine waits for its card, else says the machine cannot be reached. A chat with `forkedFrom` says that the part before the fork is not in the file.
- `bot-home/botChatExport.ts` ships in the bot chat's own chunk (`app/BotChat.tsx` exports it and the dialog reads it from there). As part of the lazy dialog it split the shared timeline chunk into ten and put the first frame over its budget. It runs the chat's own steps, `projectGoat2Lines` as a bot thread, the timeline entries and rows with folds closed, then `botChatRows(rows, isPeerBotThread, false)`. It passes no result seed, because the full log is present. The person's text comes from `resolveUserMessagePresentation`. Another bot's message carries its name, without its sender note (`crossThreadBody`). Attachments, pages and artifacts are listed by name. Errors, answered questions and session resets are one quoted line each.
- `BotChatExportDialog.tsx` (lazy): progress, then Download .md and Copy. A failure says so with Retry and never offers a partial file. Opened from the tab menu and, because a lone chat draws no tab, from the inspector's settings through the shell's `onExportChat`.
- Routines: `isCompletedOneShot` (`slot-features/bot-inspector/oneShotRoutine.ts`) = timed schedule without a pre-check, off, `expiresAt` passed, exactly one run, it succeeded, and no further run was due between that run and `expiresAt`. These rows fold under "Completed (n)" in the inspector. A failed one, a paused one and an ended recurring one stay visible. Settings > Routines keeps listing every routine, because its cards hold edit and delete.
- `notifications/alertBurst.ts`: counts alerts really delivered (a sound or a banner) per source over a sliding 60 s. A source is a bot with its workers, or a thread, always with its machine. Count points: `presentThread`, `presentBot` (also through `flushDeferred`), `flushResults` and `presentAttention`. A summary, or one sound for a batch, counts once per source in it.
- The tenth alert raises `AlertBurstBanner.tsx` (lazy) from `ThreadNotifications`, at the place of the workspace status banner, as `role="status"`. It stays until Mute or Dismiss. A dismissed source does not raise it again for 10 minutes.
- Mute lasts one hour or until Unmute, in `goat2.notifications.muted.v1`. It drops that source's sounds, finished and failed banners, and the spoken announcement. Muted sources leave a summary before its sound, counts, title and click target are computed.
- A request that needs the person still shows from a muted source: one silent banner per waiting thread, each request with its own tag. The thread's older banner closes once the new one is up. A banner that takes over a tag closes the old one first, because the desktop closes banners by an id made from the tag. The banner is tried first. When none comes up (sound-only mode, no permission, window in front, Inbox open, banner refused), that request keeps its sound.
- The banner turns into "Muted until <time>" with Unmute, and Settings > Notifications lists muted sources with Unmute.

### 5. Terminal URL card
- `onLinkHover` gains the link's cell rectangle. `terminalUrlCard.ts` (pure) parses with `URL`, only http and https, and shows the punycode host and percent-encoded address, so look-alike names and hidden characters cannot mislead. `TerminalUrlHoverCard.tsx` (lazy) takes no pointer events and loads nothing.

## Acceptance

| # | Check | How |
|---|---|---|
| 1 | 32 open refuses New chat and Reopen without a command; picker reopens the chosen thread; colours survive a reload and reject bad data | `botChatTabs.test.ts`, `BotChatTabs.test.tsx`, `botChatTabColors.test.ts` |
| 2 | Pin, unpin, limit, missing skill, no double insert, focus stays in the editor | `pinnedSkills.test.ts`, menu and footer tests |
| 3 | Opens, closes three ways, copies both formats, visible in the bot chat | `MarkdownTableLightbox.test.tsx` |
| 4 | Exported message ids equal the rendered rows' (agent echo marked `user`, watchdog wake, `<remote_reports>`, injected context, rewound branch, commentary); unopened tab, folded turn, 1,500 lines, disconnect, epoch change, remote chat; routine cases with a missed day and a pre-check; the 10th alert in 60 s and not the 9th or a slow 10th; an approval from a muted bot in modes `off`, `sound` and `notification`; mute, expiry and unmute | `botChatExport.test.ts`, `BotOverviewRoutines` test, `alertBurst.test.ts`, coordinator test |
| 5 | Host shown for `https://good.example@evil.example`, no `fetch`, no image, gone on leave | `terminalUrlCard.test.ts`, component test |
| All | typecheck, ratchets, i18n in 9 languages, oxlint, discipline, entry bundle with every cap unchanged | the named repository scripts |
| All | Light and dark captures of each surface | Playwright `e2e/daily-ux-suite.spec.ts` |

## Plan audit

Round 1 (independent reviewer, 2026-12-24): no P0, three P1, five P2. All accepted. The first plan paged through scroll-back, which can end early or lose lines. It filtered raw log lines, which can mislabel or leak hidden messages. Its mute had no end and could hide an approval.

Round 2: near-pass. Export paging and content closed. One banner per muted source could still lose a request, so it is one per waiting thread (above). Also taken from round 2: halve a page the host refuses as too large, check the epoch from the starting cursor, time out the wait for an unopened tab and release its subscription, compute missed runs in the host's time zone and keep the row when it is unknown.

## Code review

Independent reviewer, two rounds.
Round 1: two P1, one P2, five P3. An export of an already open chat started at the position where its view caught up and missed every line that came in live since then. A muted request could arrive with neither banner nor sound while the window was in front or the Inbox was open. Both are fixed, with tests that fail on the reviewed code.
Round 2 at `1c2420036d`: pass, three P3. All are closed: a message for an unreachable machine, a mute text that is true in every case, and the missing tests.
Not reviewed independently, because it came after round 2: the P3 fixes, and the moves listed under Bundle.

## Bundle

No cap changed. Plain `goat2` at `039284051d` leaves 252 B in the tightest state, a thread with a terminal drawer (2,959,748 of 2,960,000 B gzip). This branch leaves 5,128 B (2,954,872 B).
- The chat export builder, the bot tab bar and the bot sidebar's Computers and Channels block load from the bot chat's chunk (`app/BotChat.tsx`). `preloadWorkspaceRoute` fetches them before the first frame of a page that starts with a bot.
- A bot's first frame grew by about 9 KB gzip for it and stays under its cap (2,570,475 of 2,593,000 B).
- `live-voice-session` is 20,935 of 21,000 B.

The web typecheck needs more memory than its 6144 MB. `goat2` alone uses about 6.70 GB when it may, this branch 6.75 GB, and at 6144 MB it ran out in all four runs. The script now gives 7168 MB.

## Verification

At `d5b8d73a5f`, merged with `goat2` `039284051d`, one step at a time on a 4-core Linux machine:

| Check | Result |
|---|---|
| `pnpm check:ratchets` | exit 0 |
| `pnpm check:i18n` | exit 0, 9 languages, 0 missing keys |
| `pnpm lint:oxlint`, `pnpm check:frontend`, `pnpm check:parity` | exit 0 |
| `node apps/web/scripts/check-web-flat.mjs` | exit 0 |
| `node scripts/check-discipline.ts origin/goat2 HEAD` | 0 findings |
| `pnpm typecheck` in `apps/web` | exit 0 |
| `pnpm check:entry-bundle` in `apps/web` | exit 0 |
| Vitest, the folders this branch touches | 516 files, 3,669 passed, 3 skipped |
| Playwright `daily-ux-suite.spec.ts` | 14 passed, light and dark |
| Playwright `bot-remote-tabs`, `bot-pending-list-and-suggestion` | passed |

Failures that `goat2` has too on this machine: 11 specs in `terminal-drawer.spec.ts` (the same 11 at `039284051d`), and 6 unit tests in `developerSettings`, `FinalScreenshotCard` and `ProofTimelineCard` (`object.stream is not a function` under Node 22.24).
The whole web unit project ran once, at `7c36a2aa3f`: 11,581 passed, 7 failed, which are those 6 and one string group import that is fixed since.

NOT RUN: Rust, mobile and Pen checks (no such files changed), the `*.browser.test.tsx` project, a real desktop build with system banners, a live export from another machine, a screen reader.

## Out of scope

Rust, `artifacts/`, `sidebar/`, `voice/`, `scripts/ratchets.json`, the task-list basis of #6615, colours synced between devices, colour shortcuts and the Card style of #6571.
