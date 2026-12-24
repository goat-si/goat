# Bot Home visual polish

## Goal
Bot Home reads as a calm conversation. The bot's words sit on the page without a box, the chrome says each thing once, and
the inspector shows what exists instead of what is missing. Light and Dark are equally finished. Nothing that works today
stops working.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `e3bc64ff81` (2026-12-24). Scene: `?fake=2R-1` (Reviewer), 1440x900 and 1024x768 at 2x, Korean
and English, Light and Dark.

- Observed: every bot reply is a bordered, filled bubble (`apps/web/src/bot-home/botChatPolish.css`), although DESIGN.md §3.4
  "NO 1" keeps agent prose on the open canvas.
- Observed: with one chat open, the 36px tab bar repeats the bot name that the top bar shows.
- Observed: an open decision has two header rows. "Not now" has a ruled row of its own above the row with the title, the
  fold button and the dismiss button.
- Observed: a message from another bot is a bordered card in the middle of the conversation.
- Observed: the activity counts show `0` for buckets that have nothing to filter to (`BotActivityBuckets.tsx`).
- Observed: on a host without routines and waits, the inspector shows two headed sections, each with a boxed sentence and a
  button that cannot help. DESIGN.md §4.4 asks for empty sections to be left out.
- Observed: one online computer is stated three times (count, tag, state).
- Observed: the sidebar rules off its pinned bots and cuts their names after a few letters.
- Reported by the owner (2026-12-24): the screen looks heavy next to a calm chat reference.

## Relation to open work
- #7249 (`c8012053b9`, open) already gives the inspector borderless cards, the shared segmented control and plain activity
  counts, makes the request drawer and the composer one card, and draws plain dots in the sidebar. This change does not
  repeat any of that and is checked on top of it with a trial merge.
- #7183 (`74d169e080`, open, conflicts with goat2) replaces the sidebar. The coordinator chose small CSS changes to today's
  sidebar here and a follow-up on the new one.

## Decisions
Design read: a daily tool, density as DESIGN.md sets it (D8), variance 3, motion 2. One raised thing on the screen, the
composer (PHIL-01). Defaults are silent (PHIL-02). Groups are visible from spacing alone (PHIL-06).

1. **Replies are prose** (coordinator). No fill, border or corner on the bot's answer. The person's bubble stays. Two answers
   sit 24px apart and speakers 28px, more than the 1rem between two paragraphs of one answer. This replaces the 4px and 16px
   of 2026-12-07, which were made for bubbles. A folded answer fades into the canvas colour. Over a theme's picture it
   brings its own surface, because the canvas is a veil there. Forced colors draw an outline around the person's bubble.
2. **A message from another bot is a break in the conversation.** Closed, it is one centred line between two hairlines with
   face, name, role, machine, preview, status and the Open button. Open, its text sits on a soft fill without a border.
3. **One chat has no tab strip.** New chat and Reopen stand in the margin beside the messages, or in a row of their own in a
   pane up to 800px wide. The strip is back with a second chat, a title of its own, a thread open beside the chat (it is
   that side's header), and while the name is edited. F2 and the tab shortcuts work as before, and the inspector's settings
   have a Rename chat row for a mouse or a finger.
4. **A question has one header row.** "Not now" ends the row with the title, the fold button and Dismiss. Approvals, sign-in,
   secrets, handoffs and the list of several requests keep their row.
5. **The inspector is silent about nothing.** Counts of zero are not drawn. When a pressed count leaves, the keyboard goes on
   from the task list. Routines that a host does not support are one muted line at the end. A bot without routines shows one
   New routine link (DESIGN.md §4.4). Active waits that a host does not support are left out. An answer without a list of
   waits is an error with Retry now, where it read as "not supported" before.
6. **Computers are counted from two on.** One computer has its state on its own row.
7. **Sidebar, CSS only.** Space replaces the rule under the pinned bots, a pinned name may take two lines, and the connection
   list at the foot loses its frame.

Rejected: hiding the tab strip with CSS only (a focusable tab nobody can see), moving New chat into the top bar (its order is
frozen, DESIGN.md §1.1), a rim on the person's bubble (#7249 removes it on purpose), and moving "Not now" in the DOM. That
needs the shared request panel, which #7249 is changing. The keyboard order is the same as before this change.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/4d329b1f` | Bot Home polish lane | Web only, no file under `crates/` | see the PR (2026-12-24) |

## Verification Proofs
Observed on a shared build Mac with a load of 35 to 90 on 16 cores, on 2026-12-24.

- Plan audit by an independent reviewer: two P1 (the strip is the header in split view, answers closer than paragraphs). Both
  fixed. Its P2 and P3 are fixed or answered under Decisions and Open Gaps.
- Type check, `check:i18n`, `lint:oxlint`, `check:frontend` and `check-discipline` pass.
- Unit tests of `bot-home`, `bot-inspector` and `ui-state`: 701 of 701. Browser tests of `bot-home` and `bot-inspector`: 73 of 73.
  `BotCalmChat.browser.test.tsx` is new.
- Playwright, 198 tests in the specs that touch these surfaces, compared with the same specs on `goat2`: 46 fail on both. Four
  described the old look and are updated. `bot-chat-activity-redesign` fails 8 of 10 runs on both. `bot-home-narrow` now closes
  the sheet from a control without a tooltip, because the first Escape closes an open tooltip on both versions.
- Entry bundle against `goat2`: raw 4,609,189 B (37 B less), gzip 1,379,835 B (87 B more). All budgets pass.
- Trial merge with #7249 at `c8012053b9`: two small conflicts (`BotOverviewComputers.tsx`, `botChatPolish.css`). Keep the deletions
  and use its count style with "two or more". 537 of 537 unit and 81 of 81 browser tests pass on the result.
- NOT RUN: the packaged desktop app, a physical touch device, Windows, a high contrast theme, the five other palettes and a
  theme with a picture on screen, CI.

## Open Gaps
- On `goat2` too, a long bot chat of many very short messages opens at its start instead of its end in the browser test
  harness. The cause is not found. It is in the shared timeline (`components/chat/MessagesTimeline.tsx`), so it needs its own
  change. The scroll tests of the bot chat pass here unchanged.
- A bot that was renamed after its chat was made keeps the old chat title, so its strip stays. The client cannot tell an old
  title from a chosen one. The host would have to rename the chat with the bot.
- The new sidebar of #7183 needs the same pass after it lands.
