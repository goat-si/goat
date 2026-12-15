# Keep a GOAT Bot conversation visible behind its model sheet

## Goal

Keep the same conversation and unsent draft in place while someone checks the model or
reasoning level. A message arriving behind the sheet stays unread until the chat has focus.

## Baseline & Audit Evidence

In the paired iOS Release check of `03034c610dd` (landed as `fcab6047db0`, #6114), the
conversation changed to the empty sleeping bot under the Reasoning sheet. It stayed empty
for over a minute. Closing the sheet restored the messages and Korean draft.

In `apps/mobile/src/features/goat-bot/`, `useGoatBotSettingsSheet.ts` pushes a form sheet.
The underlying route loses focus, so `GoatBotRouteScreen.tsx` passes `visible={false}`.
At the baseline, `useMobileGoatBotSession.ts:936–942` then released both history and rows.
GOAT 1 (`bd37d35b333`, `GoatBotModelPill.tsx:57`) used a native menu that kept route focus.
The GOAT 2 sheet requires a separate decision about what remains visible.

## Decisions

- The route checks the navigator's current index and the route immediately above it. Only
  the settings sheet opened by this chat, optionally followed by its model picker, qualifies.
  The existing settings provider publishes an owner identifier to the chat. Editing a prompt
  inside the sheet leaves that subscription unchanged.
- The session derives the owner from the route key, environment, displayed thread and bot.
  `useGoatBotOwnSheetCover.ts` remembers the focused identity, connection, account and whether
  the conversation has appeared in the live list. It stores no copies of messages.
- An explicit read denial, expired roster, connection or account replacement, deletion,
  removal from a live list, unrelated navigation or backgrounding releases the covered
  timeline. A late result cannot reactivate it. Local retry rows disappear with the timeline
  and stay in the outbox. The first list entry may arrive after the sheet opens.
- The initial approach reused chat focus for the sheet. That would have enabled sending
  and acknowledgements. Only drawing history and activity continues in the final version.
  Sending, typing, approvals, questions, visits, notification presence, worker refresh and
  queue acknowledgements keep their focus checks. The existing visit snapshot preserves
  the unread boundary. Control order, navigation gestures and transport are unchanged.

## Active Branches/SHAs

| Branch | Owner | Scope | Source on 2026-12-16 |
| --- | --- | --- | --- |
| `goat2_mobile1216_overlay` | Mobile | Bot chat, session and settings owner | `8bdc1fd2e78..9a32158d36f` |

## Verification Proofs

- The mounted route test on the baseline lost the thread when the sheet opened. The new
  regression for a shell first seen under the sheet and then removed failed before the
  review fix. Separate history-denial and expired-roster tests also failed before the
  final guard. All three selected the old thread after it should have been released.
- At `9a32158d36f`, `pnpm --filter @goat/mobile test --maxWorkers=2` scoped to the GOAT Bot
  folder, thread settings, deferred routes, startup graph and React Compiler coverage
  passed 3,881 tests in 171 files. The route test mounts the real settings provider,
  presenter, route, screen and session with controlled navigation, native and host boundaries.
  It checks a new reply, stale submit, dismissal, approval visibility, grant loss and
  delayed data. Direct main and member addresses and an unsent retry row have session tests.
- Mobile typecheck, changed-file oxlint, surface parity, i18n, frontend layers, ratchets,
  discipline and diff whitespace checks passed. The second independent source review
  confirmed the late-removal correction and found no remaining P0 or P1 issues.

## Open Gaps

The paired Release simulator screenshots and final CI results belong to the pull request.
The denial and removal sequences use controlled events in the mounted tests.

NOT RUN: Physical devices, Android emulator, production accounts or distribution.
