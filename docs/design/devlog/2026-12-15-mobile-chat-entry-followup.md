# Mobile chat entry follow-up: keep idle route warmups off an opening Bot chat

## Goal

Tapping a bot on Bot Home (or following a Bot deep link) should not make the opened chat's history
snapshot or the person's first touch wait behind speculative JavaScript. Idle-time route warmups
(the Thread route module and the Notes route group) now wait while the shown chat's history is still
arriving. A tap, a deep link and a route's own first render never wait.

## Baseline & Audit Evidence

- Baseline: `4e676e523da` (Bot Home feedback, touch targets and revalidation checks).
- Tap path read (inferred from code at the baseline):
  - `apps/mobile/src/features/workspace/useSelectWorkspaceDetail.ts` schedules the Thread and
    GOAT Bot route modules in idle time once Bot Home is up, and parks them only while Bot Home waits
    for its first roster. That hold ends when Bot Home leaves the screen, which is when the chat opens.
  - `apps/mobile/src/Stack.tsx` schedules the `goat-bot` detail group (Notes route) in idle time as
    soon as the GoatBot route becomes active, so it always lands while the chat is opening.
  - An idle callback that starts runs to its end. A route module graph evaluated then delays the
    history snapshot's processing and any touch handler queued behind it.
- Duplicate preparation was checked and not changed. A committed tap marks its preparation
  (`noteCommittedDetailPrep`) and `WorkspaceTabsContext` consumes it, and the lease store
  re-arms an existing lease instead of opening a second one.
- The full-screen skeleton for a named member with no resolved profile was checked and not changed.
  It is decided by `useMobileGoatBotMember` (`useMobileBotRoster.ts`), which is outside this
  slice's scope.
- Measured static module graph (scratch script with the same Babel walk as
  `useDetailRoutePreload.test.ts`, iOS resolution, workspace files only, packages counted by name;
  the baseline is `apps/mobile/index.ts` plus `GoatBotRouteScreen.tsx` and `GoatBotNativeFeed.tsx`):

  | Warmup | Workspace files not yet loaded | Source lines | New packages |
  |---|---|---|---|
  | Thread route (`ThreadRouteScreen.tsx`) | 565 | 90,596 | 10 (including `react-native-webview`, `expo-notifications`, `diff`) |
  | Notes group (`NotesRouteScreen.tsx`) | 65 | 6,903 | 2 |

- GOAT 1 comparison (`bd37d35b333b`, `apps/mobile/src/Stack.tsx:1`, `:74`, `:135`): v1 imports
  `NotesRouteScreen`, `ThreadRouteScreen` and `GoatBotRouteScreen` statically, so all three are
  evaluated at app start and nothing evaluates route modules while a chat opens. GOAT 2 defers them
  for cold start. This change keeps that deferral and moves the warmups out of the chat-opening window.

## Decisions

1. One shared hold for all speculative route warmups (`holdRoutePreloads` and
   `parkWhileRoutePreloadsHeld` in `apps/mobile/src/deferred-route-screens.ts`). The conversation
   warmups in `useSelectWorkspaceDetail.ts` and the detail-group warmups both park behind it. Bot
   Home's existing roster hold (`holdConversationRoutePreloads`) is now the same counter, so
   overlapping holds release parked work once, on the last release.
2. `GoatBotRouteScreen` holds while the chat it shows is focused, in the foreground, on a connected
   computer, and its thread status is `empty` or `synchronizing` with no error. It releases when the
   history is `live`, `cached` (an error is present), `deleted` or failed, when the person leaves,
   when the app goes to the background, when the computer goes offline, or after
   `OPENING_CHAT_PRELOAD_HOLD_MAX_MS` (4 s) so a stalled stream does not leave later routes cold.
3. The status is read from `environmentThreadDetails.statusAtom`/`errorAtom` for the same thread
   `useMobileBotPreview` already subscribes to (its `useThreadVisibleTurnItems` reads the same thread
   state). The change adds no request, lease or permission path. Task routes and an unresolved
   member have no chat, so they hold nothing.
4. The shell passes the hold into the Bot page as `holdRouteWarmups`, next to `questionCards`.
   Importing the shell module from the feature was a new layer violation, and importing it through
   `useSelectWorkspaceDetail` added a site to a capped feature import cycle. Both were rejected by
   `scripts/check-frontend-layers.py`.
5. Out of scope and untouched: `BotsTabScreen`, `useMobileBotRoster`, `GoatBotScreen`, composer and
   feed. Deep links, cold startup deferral, tap revalidation (`isWorkspaceDetailTapStillValid`) and
   lease cancellation are unchanged.

## Measurable Delta

- Speculative route-module evaluations that can run while an opened Bot chat's history is `empty`
  or `synchronizing` (connected, focused, foreground): before, up to 2 (the Notes group on every
  open; the Thread route whenever its idle job was still pending, such as a fast tap after a cold
  start or a roster hold released by leaving Bot Home), about 630 workspace files and 97,500 source
  lines. After: 0 until the history settles or 4 s pass. Each warmup still runs exactly once afterwards.
- Proven by the route tests below. The runtime wall-clock gain on a device is not measured here.

## Active Branches/SHAs

| Branch | Owner | Scope | Commit |
|---|---|---|---|
| `goat2_mobile1215_entry2` | mobile chat entry follow-up lane | Red tests | `0ade1eab9e94` |
| `goat2_mobile1215_entry2` | mobile chat entry follow-up lane | Implementation and devlog | see the lane report |

## Verification Proofs

- Red on `0ade1eab9e94` (tests only): `vp test run GoatBotRouteScreen.test.tsx useSelectWorkspaceDetail.test.ts`
  gave 4 failed and 22 passed. The route tests failed with `expected "vi.fn()" to not be called at
  all, but actually been called 1 times` for history `empty`, a blur before history arrived, and the
  bounded wait. The shared hold test failed with no `holdRoutePreloads` export.
- Green after the change: the 7 related files (`GoatBotRouteScreen` test, member, back and pool
  tests, `instantRoute.test.tsx`, `useSelectWorkspaceDetail.test.ts`, `useDetailRoutePreload.test.ts`)
  gave 41 passed.
- `pnpm --filter @goat/mobile typecheck` exited 0. A planted type error made it exit 2, which shows
  it checks.
- `pnpm lint:oxlint` exited 0. `pnpm check:ratchets` exited 0 (`frontend-layer-violations` 0/0,
  `mobile-file-lines-over-1000` 26/26). `python3 scripts/check-frontend-layers.py` was ok with 0 new
  violations. `git diff --check` exited 0.
- Full mobile suite (`vp test run --project unit --project react --maxWorkers=2`, 680 s) exited 0 with 1142 files, 11125 tests passed and 1 skipped. The skipped test is not one this change adds or touches.

NOT RUN: iOS Simulator, Android emulator and device runs, and the Release Hermes simulator
screenshot. The lane brief forbids devices, and the parent coordinator owns PR evidence on the exact
head. Wall-clock tap-to-first-touch timing on a device. GitHub CI (`ci:mobile`).

## Open Gaps

- The parent coordinator should get device timing on the pushed head: a cold start, a fast tap on a
  bot, then the first scroll in the chat, with and without this commit.
- A multi-chat bot whose shown tab is not its main session thread holds on the main session thread's
  status, which the route already reads. It is bounded by the same 4 s, but it is not the shown tab's
  own history.
- The remaining tap-to-chat item in this area is the full-screen skeleton for a named member with a
  prepared conversation. It lives in `useMobileGoatBotMember` and needs the roster owner.


## Follow-up: hold per arriving conversation, and multi-chat bots (2026-12-15)

An independent review of `2f9a756a494` found that the effect depended only on a boolean. When a
route moved from one arriving chat to another without unmounting, it kept the first hold and the
first chat's 4 s bound. The second chat could lose its hold early, or never get one if the first
bound had already fired.

- The hold is now keyed by the arriving conversation (`environmentId` and `threadId`). Moving
  to another arriving chat releases the old hold and takes a new one with a fresh bound.
- Multi-chat bots: the tab the person picked is kept where the route cannot read it, so the route
  parks nothing when the shown bot (main or named member) has more than one open chat. A closed
  side chat does not count. This follows the existing rule for conversation leases
  (`goatBotConversation`). A main bot whose profile is not known yet is treated as one chat, as
  that rule does. The check is a structural read of `chatTabs` on the profile the route already
  has. It adds no import, no request and no subscription.
- Named members keep their behaviour: a member with one open chat parks warmups, and an
  unresolved member has no chat to hold.

Proofs:
- Red with the tests only: `GoatBotRouteScreen.test.tsx` gave 2 failed and 13 passed. The
  switching test saw the warmup run during the second chat's own bound, and the multi-chat test
  saw the main chat with two open chats park its warmup.
- Green: the 7 related files gave 43 passed. Mobile typecheck, `pnpm lint:oxlint`,
  `check-frontend-layers.py` (0 new) and `git diff --check` exit 0. `pnpm check:ratchets` exits 0 (`frontend-layer-violations` 0/0). The goat-bot, workspace and layout folders give 212 files and 1972 tests passed, with no skips.

The previous residual about multi-chat bots holding on the main session thread's status is closed.

NOT RUN: devices and simulator, device timing, GitHub CI.

## Follow-up 2: no status reads where the hold cannot apply (2026-12-15)

An integration audit of `8ccb5c8d02d` saw the route read the thread status and error atoms even
when no hold could apply. The route now reads them only for the shown conversation while it is
focused, in the foreground, connected, a single open chat, and the shell passed a hold function.
Otherwise it reads the constant "none" atoms. The chat preview (`useMobileBotPreview`) keeps its
own subscription in every case. The per-conversation key and its fresh 4 s bound are unchanged.

Proofs:
- Red with the tests only: `GoatBotRouteScreen.test.tsx` gave 1 failed and 16 passed. Off screen,
  the route still read `status:opening-thread` and `error:opening-thread`.
- Green: the off-screen, background, offline, several-open-chats and no-hold cases each record 0
  status or error reads. Each still shows the preview reading the chat and runs the warmup once. A
  shown, connected chat reads exactly that conversation's status and error.
- Composition: with Bot Home's roster hold and the history hold both active, parked work waits for
  whichever ends last, in both release orders, and runs once. `holdConversationRoutePreloads` wraps
  the same counter, as `useSelectWorkspaceDetail.test.ts` already shows.
- The 7 related files gave 45 passed. Mobile typecheck, `pnpm lint:oxlint`,
  `check-frontend-layers.py` (0 new) and `git diff --check` exit 0. `pnpm check:ratchets` exits 0 (`frontend-layer-violations` 0/0). The goat-bot, workspace and layout folders give 212 files and 1974 tests passed, with no skips.

NOT RUN: devices and simulator, device timing, GitHub CI.
