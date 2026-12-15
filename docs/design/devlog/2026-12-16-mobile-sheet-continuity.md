# Mobile GOAT Bot chat behind its own Reasoning sheet

## Goal

On iOS and Android, opening the GOAT Bot chat's Reasoning/model sheet keeps the conversation, its
typed draft (Korean IME included) and its "New" boundary drawn behind the translucent sheet, and
brings them back unchanged when the sheet closes. Anything else that covers or leaves the chat still
releases it, and nothing is marked read while the sheet covers it.

## Baseline & Audit Evidence

Baseline `03034c610dd` (#6114 integration head).

- Reported (owner, 2026-12-16, iOS Release on the baseline): a populated chat with a typed Korean
  draft turned into the empty sleeping "Ask GOAT for anything" state behind the presented Reasoning
  sheet and stayed empty for over a minute; history and draft came back after dismissal.
- Inferred from code at `03034c610dd`:
  - `apps/mobile/src/features/goat-bot/useGoatBotSettingsSheet.ts:86` pushes `ThreadSettingsSheet`,
    a `formSheet` route (`apps/mobile/src/Stack.tsx:970`, options at `Stack.tsx:268`), onto the
    root stack, which blurs the chat route.
  - `apps/mobile/src/features/goat-bot/GoatBotRouteScreen.tsx:253` passes `visible={focused}`, and
    `GoatBotScreen.tsx:189` hands it to the session.
  - `apps/mobile/src/features/goat-bot/useMobileGoatBotSession.ts:936` and `:942` drop the
    conversation's items and history reads while not visible, and `:1136` turns sending off.
  - `GoatBotRouteScreen.tsx:157` ends the visit snapshot on blur, so the "New" boundary was retaken
    after the sheet closed.
- GOAT 1 (`origin/dev` `bd37d35b333`): the same focus gating (`GoatBotRouteScreen.tsx:157`,
  `useMobileGoatBotSession.ts:654`), but its model pill opened a native `Menu`
  (`GoatBotModelPill.tsx:57`) and pushed no route, so the chat never blurred. The pushed sheet came
  with GOAT 2 (`00b1f22aa24`), which is where the regression starts.
- Observed now: the two regression tests below fail on the baseline code with the reported symptom
  (the empty "Ask GOAT Bot for anything" state; a null visit snapshot under the sheet).

## Decisions

- Display is separated from focus. Three local commits record how the design narrowed under
  integration review. `f396efb13e7` drove the session's whole `visible` input from the sheet state.
  The review rejected it because sending, typing, ensure, acknowledgements and the work-list refresh
  stayed on behind the sheet. `592c37bbeca` added a display-only session flag. The review then noted
  that its owner (environment and bot) did not tie the sheet to the keyed chat or the live connection.
  `de4a73d68e0` is the design below, and `ad9291fd838` moved the owner read out of
  `features/threads` to clear two ratchet regressions (a store hook called without a selector, and a
  new import from the GOAT Bot feature into `features/threads`).
- The route (`GoatBotRouteScreen.tsx:175` at `de4a73d68e0`) hands the session `coveringOwner` only
  when all of these hold:
  - exactly `ThreadSettingsSheet` sits straight above the chat's route key, with at most one
    `ThreadModelPicker` over it, and the stack's index is the last of them
    (`goatBotSheetDirectlyAbove`, `:64`). It is read with `useNavigationState`, which reads the
    navigator state on every render, so there is no polling and no global snapshot;
  - the presented settings session's owner was presented by this route
    (`goatBotSettingsOwnedByRoute`, `goatBotSettingsSession.ts:21`). The route reads the owner through
    `useGoatBotPresentedSettingsOwner` in `useGoatBotSettingsSheet.ts`, which reads the existing
    settings route session. The route therefore adds no new import of `features/threads`, and
    `features/threads` is unchanged;
  - the app is in the foreground.
- The settings sheet's owner is the route key plus the conversation the session shows:
  `goatBotSettingsOwnerId(routeKey, environment, thread, botId)` (`goatBotSettingsSession.ts:11`). The
  session computes it (`useMobileGoatBotSession.ts:941`), and the screen hands it to the composer's
  sheet (`GoatBotScreen.tsx:1279`), so there is a single source. A changed conversation changes the
  owner, which clears the presented session and closes the sheet, as a changed owner did before.
- The session keeps the chat drawn (`useGoatBotOwnSheetCover`, `useMobileGoatBotSession.ts:944`) only
  while the covering owner equals its own and the conversation is live. Live means the same connection
  key (generation, home and account), operate permission, a target, an active member, and a bot shell
  that is not deleted. The bot's shell is now also read under a sheet (`:887`), while the re-ensure it
  can lead to still waits for focus (`:898`). Any change while covered releases the chat for the rest
  of that cover, even if the old state comes back late.
- Behind the sheet the session keeps only display reads on: the conversation's items, history shell,
  projection and status, the worker activity, the replying line and the live status. `visible` still
  gates the ensure effect, `canSend`/`canType` (`:1158`), `queue.acknowledge` (`:1017`) and the
  work-list refresh, which runs once when the chat is back in front (`:1029`).
- `GoatBotScreen` uses `visible || session.behindOwnSheet` (`GoatBotScreen.tsx:199`) for the model
  policy (reply captions, dock) and the approval and question cards, which only act on a tap that the
  modal sheet blocks. Presence (`useBotChatOnScreen`, which decides push suppression), the composer's
  `visible` (voice, the + menu, the photo picker), find, the connection sweep, media priority and
  Android Back still follow focus.
- The route's visit snapshot runs through a sheet this route presented (`GoatBotRouteScreen.tsx:193`).
  `reading` stays `focused && active`, so no visit is written under the sheet and a reply that arrives
  there is an away interval, read when the sheet closes. The snapshot does not check the session's
  live conditions, but it only keeps the "New" boundary of the same conversation key and writes nothing.
- No API, config, style, transport or presence change, and no new startup import (the route module is
  deferred, and its new imports were already in the GOAT Bot screen's module graph). Test-only
  additions: mocks for `useRoute`, `useNavigationState` and the owner selector; an opt-in on the screen
  harness that mimics the session's owner check; and focus, sheet, connection and bot-shell inputs on
  the session harness.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_mobile1216_sheet_continuity` | mobile sheet continuity lane | goat-bot route, screen, session, cover hook, settings-sheet owner read, tests, this entry | local `f396efb13e7`, `592c37bbeca`, `de4a73d68e0`, `ad9291fd838` and this entry on `03034c610dd` (2026-12-16), not pushed |

## Verification Proofs

From `apps/mobile`, React Compiler test project, `nice` and `--maxWorkers=1` unless noted.

- Red first at `de4a73d68e0`: the seven production files reverted to `03034c610dd`, with the new
  tests kept. `vp test run --project react useMobileGoatBotSession.test.tsx GoatBotRouteScreen*
  GoatBotScreen.keyboard.test.tsx` gave 4 failed and 57 passed. The failures were the route visit test
  (null snapshot under the sheet), the real-session display test (history read released), the
  real-session release test, and the mounted screen test (empty "Ask GOAT Bot for anything" state in
  place of the conversation and the Korean draft).
- Green at `de4a73d68e0`: the same command gave 61 passed.
- Mutation checks on the release test, run on the session test file: ignoring the connection key in
  the cover hook, or ignoring a deleted bot shell, each makes it fail (1 failed, 25 passed); files
  restored.
- At `ad9291fd838`: the route, settings-sheet, session, keyboard and instant-route suites gave 65
  passed in 6 files. `tsc --noEmit` for `apps/mobile` (new files and tests included): exit 0.
  `oxlint` on every changed file: exit 0. `pnpm check:ratchets`: exit 0.
  `node scripts/check-discipline.ts 03034c610dd HEAD`: 0 findings.
- At `de4a73d68e0`, before the owner-read move: the whole GOAT Bot folder (unit and React projects),
  thread settings, deferred routes, instant route and the startup module graph gave 174 files and
  1814 tests passed.
- Independent review: Codex `gpt-6.1-terra` xhigh, read-only, on `f396efb13e7`: PASS, no P0/P1. Its
  P2s were fixed later: repeated sheet routes in `592c37bbeca`; identity and live checks in
  `de4a73d68e0`. Not re-reviewed after `592c37bbeca`.
NOT RUN: iOS Simulator or device Release run, screenshots, Android, `ci:mobile`, the whole mobile
suite, and an integrated mounted route-plus-session test (owned by the parent lane).

## Open Gaps

1. Integrated device proof: open the Reasoning sheet over a populated chat with a typed Korean draft
   on a Release build. Rows, draft and the "New" line stay behind the sheet. A reply that arrives
   under it is not marked read until the sheet closes. A reconnect or a thread opened over the chat
   releases it.
2. The tests drive navigation and the session through mocks. A real native-stack transition and the
   integrated route-plus-session mount are the parent lane's.
3. Reported by the parent lane (2026-12-16), not reproduced in this lane: at `de4a73d68e0`, revoking
   the read grant while covered (still authenticated, operate scope only) keeps the old timeline drawn.
   The parent lane owns this fix together with the remaining grant, delete, test and landing steps.
