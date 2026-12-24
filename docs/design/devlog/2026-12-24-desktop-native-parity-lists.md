# Lists and card pages (lane D)

Part of [Desktop and web in the visual language of the native apps](2026-12-24-desktop-native-parity.md). Base: 37c8a5546e. Branch: feat/desktop-native-parity-lists.

## Goal

Rows of threads and bots read as two quiet lines. Pages made of cards show light cards on one page floor. Empty pages follow one pattern.

## Decisions

- Every thread title is 600, so weight no longer tells unread apart. An unread row shows a 6px `--signal-unread` dot. A row that needs the person shows its amber dot instead, and a running row shows none.
- A running or waiting row has a 400 title in `--fg-muted` without opacity. This replaces the part-by-part dimming of 2026-12-08 (docs/parity/sidebar-row-recede.md).
- Row heights, `content-visibility` and the intrinsic height hints are unchanged.
- The card is one constant, `apps/web/src/cardSurface.ts`. The floor is one option of the page frame, `floor="page"`. Threads and chats keep `--surface-well`.
- Usage keeps its title in the top bar and has a heading for screen readers in the page.
- The OS permissions are the rows of one card. They were loose rows on the page before.
- The four counts of the bot inspector have no border and less padding, so they fit on one line in English at the default width.
- The routine switch of the bot inspector is ink when on.
- `EmptyState` is for a page and `EmptyList` is the line inside an empty list. Their styles are plain CSS, because Terminals, Artifacts and Media draw outside the `[data-v1]` boundary.
- An empty thread list says so only after the host has sent every card.

## Fewer pills (owner, 2026-12-24)

- A card one line high takes `--radius-control` (`STRIP_SURFACE`, `.bh-strip`). The 16px card corner made it a capsule.
- Plain facts of the bot inspector (counts, cadence, kind and source of a wait, online count, roles, the machine of a task) are quiet text (`.bh-fact`). A worker source that opens a thread stays a button.
- The states in the top strip of Fleet are text with their dot. None of them was a control.
- States in Settings, Routines, Memory and the machine tables are quiet text with a dot when the state has a colour. A failure also colours its words. `StatusPill` keeps its name, because about 40 files use it, and copies written by hand now follow the same look. The sign-in panels in `auth/` and `hosted/` use it for plain states only.
- Facts side by side have a middle dot between them (`FactRow`).
- A bot that needs you shows one dot at the end of its row. The dot on its face is hidden there and stays everywhere else.
- Kept as they were: plan names, filters, keyboard keys, number badges, chips that hold a button.

## Proof before the merge of lane A (2026-12-24)

- Web type check, `check:ratchets`, `check:i18n` and `check-discipline` pass.
- Unit suite of the web app, 11068 passed, 3 skipped, 1 failed. `paper/parts.test.ts` reports the same missing `RailBadge` overlay colour on the base. That check stops at its first finding, so it has to run again after the merge.
- Browser tests of the touched areas, 47 files and 166 tests passed.
- Looked at in light and dark at 1440x900 and in a 1024x768 window, 2x, with Korean text, settings for another machine and empty pages.

## Open

- Merge the integration branch once lane A is complete, then repeat the proof on the final head.

NOT RUN: the packaged desktop app, Windows, the Playwright specs, the performance suites, CI.
