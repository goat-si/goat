# Inbox rail empty states

On base `e3f1ed6b1628980d5aa6a8c3adb40896acb1b8b4`, Chromium showed the title and four lines of explanation in a 260px sidebar. The detail pane repeated the explanation. The new tests failed against that revision on the extra copy and a Questions pill stranded on its own row.

## Scope and result

At `f5c4da088ff2089ef8623d72cb287b2b1703058d`, `apps/web/src/inbox/InboxSidebar.tsx:287` groups filters in pairs so they share one row when space permits and wrap together otherwise. Lines 332 and 346 keep only a localized title and, for a miss, Clear filters. The header and titles use the same inset. The detail pane retains search guidance at `apps/web/src/inbox/InboxDecisionDetail.tsx:476` and uses the shorter description at line 511 in all nine languages.

The audit of `apps/web/src/i18n/translations/en/` found short titles for projects, threads, routines and search. Kept the terminal shortcut, bot attachment and task hints, partial search caveat and seven-day recovery window.

## Checks on the code revision

- `pnpm --filter @goat2/web test src/inbox/ catalogGroups.test.ts languageSwitch.screen.test.tsx` passed 76 tests.
- `pnpm --filter @goat2/web test:browser InboxScreen` passed both Chromium tests, including all nine catalogs at 168, 236, 260 and 300px.
- Captured the real InboxScreen sidebar before and after in light and dark using the browser test fixture. Waiting now has one line. Questions with a pending decision shows one line and Clear filters.
- `node scripts/check-discipline.ts origin/goat2 HEAD` reported zero findings.
