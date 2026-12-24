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
- #7249 (`ee21d93975`, open) already gives the inspector borderless cards, the shared segmented control and plain activity
  counts, makes the request drawer and the composer one card, and draws plain dots in the sidebar. This change does not
  repeat any of that and is checked on top of it with a trial merge.
- #7183 (`74d169e080`, open, conflicts with goat2) replaces the sidebar. The coordinator chose small CSS changes to today's
  sidebar here and a follow-up on the new one.

## Decisions
Design read: a daily tool, density as DESIGN.md sets it (D8), variance 3, motion 2. One raised thing on the screen, the
composer (PHIL-01). Defaults are silent (PHIL-02). Groups are visible from spacing alone (PHIL-06).

1. **Replies are prose.** No fill, border or corner on the bot's answer. The person's bubble stays, so the two speakers differ
   by side and by surface. Consecutive answers sit 12px apart (4px only worked between bubbles), speakers 20px apart. The
   fold's fade uses the canvas colour. Reply, Copy and time keep their place at the right of the text.
2. **A message from another bot is a break in the conversation.** Closed, it is one centred line between two hairlines with
   the face, the name and the preview. Open, its text sits on a soft fill without a border. Same button, same words.
3. **One chat has no tab strip.** When the only tab says what the top bar says, the strip leaves and New chat (and Reopen)
   float in the corner where they were. The strip comes back with a second chat, with a chat that was renamed, and while
   the name is being edited, so F2 and every tab shortcut keep working.
4. **A decision has one header row.** "Not now" joins the row with the title, the fold button and the dismiss button.
5. **The inspector is silent about nothing.** Counts of zero are not drawn, and the row leaves when all are zero. Routines a host
   does not support become one muted line at the end of the panel. Active waits a host does not support are left out, as
   an empty list already is. Failures and lost connections keep their card, their reason and Retry.
6. **Computers are counted from two on.** One computer has its state on its own row.
7. **Sidebar, CSS only.** Space replaces the rule under the pinned bots, a pinned name may take two lines, and the connection
   list at the foot loses its frame.

Rejected: hiding the tab strip with CSS only (a focusable tab nobody can see), and moving New chat into the top bar (its order
is frozen, DESIGN.md §1.1).

## Checks planned
Type check, unit and browser tests of `bot-home` and `bot-inspector`, `check:i18n`, `lint:oxlint`, `check:frontend`,
`check:ratchets`, `check-web-flat`, `check-discipline`, the entry bundle against the baseline, the Playwright specs that
touch these surfaces (compared with the same specs on the baseline), and before/after screenshots.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/4d329b1f` | Bot Home polish lane | Web only, no `goat2-host-core` | see the PR (2026-12-24) |
