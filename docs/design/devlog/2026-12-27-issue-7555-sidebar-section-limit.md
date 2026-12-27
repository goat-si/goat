# Threads per section: a limit for top-level sidebar sections (#7555)

## Goal

A person picks how many threads each open top-level sidebar section lists. The rest wait behind "Show N more", so several
sections stay in view at once. Someone who never touches the setting sees no change.

## Baseline & Audit Evidence

Base `929b8d5042` (origin/goat2), 2026-12-27. Class C2: the web renderer and one client setting. No host, Rust, native app
or dependency change.

- Observed: `apps/web/src/sidebar/TopSectionList.tsx` listed every member of an open section, sorted by the sidebar's
  thread sort.
- Observed: the matching project setting is `sidebarThreadPreviewCount` in `packages/contracts/src/settings.ts`, 1 to 15,
  saved in this browser by `apps/web/src/hooks/useSettings.ts`. Its label on screen is "Rows per project"; the issue calls
  it "Threads per project".
- Observed: only the Projects view shows top-level sections. The native apps have none, so there is no mobile counterpart.

## Decisions

Made by the lane where the issue leaves them open.

1. Setting: `sidebarSectionThreadPreviewCount` beside the project setting, with the same range and storage. `null` means Show
   all and is the default.
2. Control: a menu with Show all and 1 to 15. On the project stepper, going from Show all to 5 would take 11 presses.
3. One button per section reads "Show N more" or "Show less". It stays in place, so keyboard focus stays on it.
4. What a person reveals belongs to this window (`TopSection.showAll`). It is never saved, lasts through a search, and ends
   when the section folds, by any route, or the page reloads. Projects follow the same rule for a fold.
5. Two kinds of thread stay listed past the limit, in their place in the sort, as projects keep them: the open thread, and
   threads waiting on the person (their own request or a delegated child's). "N" counts only the rows that are hidden.
6. Running threads count toward the limit, which differs from projects. Many run at once, and a section that lists them all
   is what the issue is about.
7. "Reset to GOAT default" leaves this setting alone, as it does "Rows per project".
8. "Show N more" and "Show less" reuse the project strings. The two new strings are in all nine languages. German and
   Portuguese use a short "all" and Japanese a short label, because the longer forms were cut off in the popover. A browser
   test measures the label in every language.

## Review

Codex `gpt-6.1-terra` at xhigh, two rounds. Round 1 on `535c8c5298`: P0=0 P1=1. Round 2 on `e50fe26f0d`: P0=0 P1=0.

- P1, fixed. With "Hide section threads in project lists" on, a thread waiting for an answer past the limit showed nowhere in
  the list. Decision 5 covers it. The reviewer accepted decision 6.
- P2, not changed. A second window with older settings in memory can overwrite this setting when it saves another one. Every
  client setting has this.
- P2, not changed. If another window folds and reopens a section before this one handles either event, the reveal here stays.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `feat/sidebar-threads-per-section-limit` | all of it | `e50fe26f0d` (code, 2026-12-27), then this entry |

## Verification Proofs

Node 26.12.1 (the version the repository pins), Linux, Chromium. All on `e50fe26f0d` unless noted.

- Red first: on `929b8d5042` plus the tests, before any source change (not a separate commit), six unit tests and both browser
  tests failed for the missing behaviour.
- `pnpm --filter @goat2/web test`: 13,596 passed, 3 skipped, 0 failed. `packages/contracts`: 1,128 passed.
- `apps/web` browser tests under `src/sidebar`: 49 passed, with `sidebarSectionLimit.browser.test.tsx` new.
- `apps/web/e2e/sidebar-section-limit.spec.ts` in Light and Dark, with `sidebar-sections-collapse-all.spec.ts`: 6 passed.
- `pnpm -r typecheck`, `check:i18n` (9 languages, 0 problems), `check:ratchets` (no ceiling raised),
  `check-discipline.ts origin/goat2 HEAD` (0), `check-frontend.ts --changed origin/goat2`, `check:parity`,
  `check:regex-linear`, `lint:oxlint` and `check-web-flat.mjs` pass.
- Production build with `node apps/web/scripts/check-entry-bundle.mjs`: passed.
- NOT RUN: the packaged desktop app, macOS and Windows, Rust tests (no Rust change), the opt-in CI jobs.

## Open Gaps

- "Rows per project" and "Threads per section" now sit side by side and use different nouns. Renaming the first touches nine
  languages and was left to the owner.
