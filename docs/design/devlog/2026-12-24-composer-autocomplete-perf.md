# Composer autocomplete lag at 2,500+ threads

## Goal

Typing `@`, `$` or `/` in the composer keeps up with the keyboard in a workspace with thousands of threads on several
machines. The menu shows the same rows in the same order as before.

## Baseline & Audit Evidence

Baseline `0c1534da02` (goat2, 2026-12-24). Reported by the owner: the menu "feels like it scans every thread on every
keystroke". It does.

Read in the code on the baseline:

- `apps/web/src/composer/composerUnifiedMentions.ts`: `buildUnifiedAtMentionItems` makes one candidate per thread card on
  every call (project label, effective folder, translated description, `Date.parse`), then walks all cards twice more for
  machine names and known thread keys. Nothing is kept between calls.
- `apps/web/src/composer/mentionRanking.ts`: `scoreFieldToken` folds the target (`normalize` twice) for every field, folds
  each word start's character, and folds the rest of the string again from every word start. A title of ten words is
  folded about 30 times per key. Everything that matched is then sorted, although the menu keeps 3 threads (20 with
  `@thread:`).
- `apps/web/src/composer/useComposerTriggerSources.ts`: the list is rebuilt for each key, again when the file results
  arrive, again when the host's thread search answers, and again each time any card is published while the menu is open.
- `apps/web/src/composer/skillRanking.ts` and `composerSkillSlashSources.ts`: `$` and `/` read no threads, but merge,
  deduplicate, partition and re-fold the whole skill catalog per key (twice for `/`).
- `apps/web/src/composer/ComposerTriggerMenu.tsx`: every matching row is drawn. A bare `$` or `/` with 300 skills draws
  300+ rows, and each highlight change renders all of them again.
- The host lookups are already debounced and cancelled (80 ms files, 160 ms thread titles): they do not block typing.

Measured before the fix are the "before" columns under Verification Proofs.

## Decisions

1. **Keep a thread's candidate while its card object is unchanged** (`threadMentionIndex.ts`): a `WeakMap` from card to its
   prepared candidate, and one from the card map to the assembled list. The client publishes a new card object for each
   change, so identity is the invalidation. A keystroke reads no cards, and a published card reads one. Plan audit P1: the
   project bonus, the translated description and the open thread are not properties of the card. So a card holds one
   candidate for inside and one for outside the open project, the list is keyed by thread and folder, and descriptions are
   made only for the rows shown.
2. **Prepare searchable text once per candidate** (`mentionText.ts`): folded text, word starts, initials and a 32-bit letter
   mask, made on the first query that needs them. The mask rejects only text whose folding is one-to-one (ASCII, Hangul
   syllables, Han and a few punctuation marks). Choseong queries bypass it, because `ㅋㅋ` shares no letter with `크크`.
   Accented, decomposed and other text always takes the full path.
3. **Choose the top rows instead of sorting every match.** Plan audit P1: the order differs per list. `@query` keeps 3 per
   kind by score, text match and id (the order of its final sort) with apps uncapped, because a matching window is listed
   under its app. `@kind:query` keeps 20 in `rankMentions` order. A bare `@` looks only at threads picked there before.
   The chosen threads are kept for the current query, so late file and title answers do not score all threads again.
4. **Reuse the merged and partitioned skill catalog** while the catalog, provider skills and disabled lists are the same.
5. **Draw the menu in steps of 30 rows** (about eight are visible), more as the list is scrolled or the highlight moves past
   them. Rows are memoized. No row becomes unreachable, and `aria-setsize`/`aria-posinset` give the full count.
6. **Keep equal rows** (`keepEqualRows.ts`), so a rebuild that changes nothing does not render the menu.
7. **An open `@` menu reads the cards at most four times a second** (`menuCards.ts`). Before, each card publication rendered
   the composer and ranked the list. A rename shows up to 250 ms late while the menu is open; opening it reads at once.
8. The menu no longer measures its position again when its own list scrolls.
9. No host change, and no change to debounce times, ranking formula or row caps.

Each non-empty query still scores every prepared thread candidate once. That is the 3 ms below. A prefix index was not
added: it would have to reproduce acronym, choseong and scattered matches to keep the results equal.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/6e3b1021` | Irene lane 2 | web TS only | see PR (2026-12-24) |

## Verification Proofs

One list build per keystroke, `node apps/web/scripts/composer-autocomplete-bench.mjs` (300 skills, 100 commands, 50 files;
Node 22, 4 cores, idle machine):

| Threads | Menu | p50 before | p50 after | p95 before | p95 after | Titles read / key | Strings normalized / key |
|---|---|---|---|---|---|---|---|
| 2,500 | @ (typing composer) | 62.3 ms | **2.4 ms** | 71.8 ms | 5.2 ms | 2,499 -> 0 | 208,851 -> 0 |
| 2,500 | @comp open, card published | 63.8 ms | **3.8 ms** | 67.2 ms | 6.3 ms | 2,499 -> 1 | 250,843 -> 0 |
| 2,500 | @ (typing 자동완성) | 46.7 ms | **1.4 ms** | 63.8 ms | 3.7 ms | 2,499 -> 0 | 175,556 -> 0 |
| 2,500 | @thread:rev | 45.8 ms | **2.0 ms** | 62.5 ms | 5.5 ms | 2,499 -> 0 | 136,515 -> 0 |
| 2,500 | $ (typing review) | 16.3 ms | **0.3 ms** | 17.7 ms | 1.4 ms | 0 -> 0 | 39,341 -> 0 |
| 2,500 | / (typing review) | 18.0 ms | **1.6 ms** | 19.3 ms | 2.3 ms | 0 -> 0 | 39,850 -> 0 |
| 5,000 | @ (typing composer) | 109.7 ms | **3.2 ms** | 127.0 ms | 5.3 ms | 4,999 -> 0 | 367,909 -> 0 |
| 5,000 | @comp open, card published | 112.0 ms | **5.6 ms** | 120.2 ms | 10.1 ms | 4,999 -> 1 | 431,273 -> 0 |
| 5,000 | @ (typing 자동완성) | 93.5 ms | **2.3 ms** | 109.3 ms | 2.9 ms | 4,999 -> 0 | 320,195 -> 0 |
| 5,000 | @thread:rev | 89.2 ms | **4.2 ms** | 107.5 ms | 7.6 ms | 4,999 -> 0 | 256,434 -> 0 |
| 5,000 | $ (typing review) | 16.3 ms | **0.3 ms** | 17.7 ms | 1.2 ms | 0 -> 0 | 39,341 -> 0 |
| 5,000 | / (typing review) | 18.0 ms | **1.5 ms** | 19.5 ms | 2.3 ms | 0 -> 0 | 39,850 -> 0 |

The first typed character after opening prepares the threads' text. Its cost is the "first pass max" the script prints.

Key press to painted frame in Chromium, `composer-autocomplete-browser-bench.mjs` on production builds of the base and of
this change, taking turns round by round (fake host, 300 skills). Another job used the machine during the 2,500-thread half, which slows
both builds; plain typing is the control:

| Threads | Typed | p50 before | p50 after | p95 before | p95 after | Long tasks before | Long tasks after | Rows drawn |
|---|---|---|---|---|---|---|---|---|
| 2,500 | `hello wor` | 9.5 ms | **7.5 ms** | 35.9 ms | 32.5 ms | 0 | 0 | 0 -> 0 |
| 2,500 | `@investig` | 38.6 ms | **20.1 ms** | 60.2 ms | 37.3 ms | 5 | 0 | 13 -> 13 |
| 2,500 | `@thread:inv` | 44.0 ms | **15.4 ms** | 57.0 ms | 34.0 ms | 5 | 0 | 20 -> 20 |
| 2,500 | `$review` | 23.8 ms | **10.4 ms** | 115.8 ms | 38.2 ms | 9 | 0 | 300 -> 30 |
| 2,500 | `/review` | 28.3 ms | **17.4 ms** | 115.1 ms | 41.8 ms | 8 | 0 | 307 -> 30 |
| 5,000 | `hello wor` | 7.0 ms | **7.1 ms** | 20.4 ms | 20.8 ms | 0 | 0 | 0 -> 0 |
| 5,000 | `@investig` | 56.7 ms | **17.4 ms** | 94.9 ms | 35.5 ms | 36 | 0 | 13 -> 13 |
| 5,000 | `@thread:inv` | 70.7 ms | **20.6 ms** | 101.9 ms | 34.1 ms | 65 | 0 | 20 -> 20 |
| 5,000 | `$review` | 22.6 ms | **9.6 ms** | 121.1 ms | 38.0 ms | 8 | 0 | 300 -> 30 |
| 5,000 | `/review` | 27.6 ms | **17.6 ms** | 118.3 ms | 40.9 ms | 8 | 0 | 307 -> 30 |

Every thread of that scene matches `@investig`, so it is the worst case for `@`.

- Same results: old and new builders gave identical rows for 36,000 random menus (652,848 rows) with Korean, choseong,
  decomposed and accented text, usage history, apps, windows and host title matches. This was a one-off script against the
  base's sources. `src/test/composerAutocompleteGolden.json` keeps 19 of the base's lists as a regression test.
- Red first: `composerAutocompleteScale.test.ts` on the base failed its five work-count tests (17,500 titles read and
  785,491 normalizations where 0 are allowed, 300 rows drawn where 30 are, a new list for an unrelated card; the highlight
  test counts a row component the base does not have). The other 21, with the recorded lists, passed on the base.
- Plan audit, Opus 5.6 high: CHANGES, 2 P1, both handled above. Code review, Opus 5.6 high: APPROVE, 0 P0/P1, 4 P2. Three
  are fixed (row equality with an absent key, a test of the live subscription, the wording above) and one is below.
- On the rebased head (base `f93a18f618`): web typecheck, `pnpm lint:oxlint`, `pnpm check:i18n`, `pnpm check:ratchets`,
  `pnpm check:parity`, `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings) and
  `node apps/web/scripts/check-entry-bundle.mjs` exit 0 (entry 1,377,909 B gzip, ceiling 1,428,000). Unit and compiled unit
  tests of `src/composer`, `src/host`, `src/bot-home`, `src/threads` and `src/palette`: 2,249 passed, 1 skipped. Browser tests
  of the composer, provider composers, popups and remote surfaces: 104 passed.
- Whole `pnpm test` in `apps/web` before the rebase: 11,527 passed, 6 failed. The six (`developerSettings` x4,
  `ProofTimelineCard`, `liveVoiceV2`) fail the same way on `origin/goat2` `44a307a0a7`.
- `node apps/web/scripts/check-web-flat.mjs` exits 1 for `ThemeStudio.tsx` and `SidebarRowSlotLines.tsx`, which this change
  does not touch.
- Menu screenshots, old and new build, Light and Dark, for `@`, `@inv`, `$`, `$skill-1`, `/` and `/sk`: identical files.

NOT RUN: whole `pnpm test` after the rebase, the full Playwright e2e suite, a real host, Rust checks (no Rust change).

## Open Gaps

- The row limit grown by scrolling or by wrapping to the last row stays until the menu closes, so later queries in the same
  menu can draw more than 30 rows. This affects speed only.
- The menu's state lives in `ThreadColumn` and `BotChat`, which still render on every trigger key and highlight move. Their
  children are cached; the profile showed about 2 ms per key.
- Not measured against a real host with thousands of threads: the fake host answers searches inside the page.
