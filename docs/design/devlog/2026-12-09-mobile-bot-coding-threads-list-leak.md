# Mobile: bot coding threads leak into Threads after their run ends

## Goal
Mobile follows web #4739 (`d57f890b24`): with "Show GOAT Bot threads" off (the default), a thread whose lineage
reaches bot work never appears in the Threads list, whatever its kind and whether it runs: a bot's own conversations,
its general and coding work (`botWorkKind`, or a launch the bot made), local or on another machine, with their
subagents, delegated tasks and the threads they launched. Running coding work stays in the "Bots · N running" fold;
finished work stays reachable from the bot's Home. With the setting on nothing changes.

## Baseline & Audit Evidence
Baseline `origin/goat2` 26f5ca3f7b.

- Reported: web #4739's devlog (`docs/design/devlog/2026-12-09-bot-coding-threads-list-leak.md`, Open Gaps 1) names the
  same leak on mobile through `packages/v1/client-runtime/src/goatBot/visibility.ts`.
- Inferred from code: `apps/mobile/src/features/threads/goatBotThreadVisibility.ts` hides, with the setting off,
  `goatBotObservationThreadKeys` plus the fold's keys. `goatBotObservationThreadKeys` keeps GOAT 1's rule that coding a
  bot sends to a worktree is people's work: `isVisibleWork` stops the lineage walk at `botWorkKind: "coding"` and at any
  launch other than `delegate_task`, and `isGoatBotOwnWork` counts only chores and workers. So a finished bot coding
  thread leaves the fold and is listed.
- Callers audited: `goatBotObservationThreadKeys` is read only by `packages/v1/client-runtime/src/state/threadShell.ts`
  (`goatBotObservationThreadKeysAtom`), which only mobile's `hiddenGoatBotThreadKeysAtom` consumes. Web does not import
  it. `isGoatBotLaunch` (also used by `state/models.ts` for the "from GOAT Bot" label) and `isGoatBotOwnWork` and
  `goatBotListedWork` keep their behavior.

## Plan
Web's rule (`apps/web/src/threads/botCodingFold.ts` `botWorkOwnerOf`): walk up parent, then launcher (any via), and
hide when a card on the way is a bot thread or carries `botWorkKind` (any value). The shared helper takes the same rule:

1. Seeds (bot work itself): a conversation id or `botSession`; any `botWorkKind` (coding, general or a kind this
   client does not know); GOAT 1's own work (`isGoatBotOwnWork`); a launch a bot made (`isGoatBotLaunch`); a thread
   the bot's rows or Home list. A thread the user promoted is never a seed.
2. Edges: a subagent's parent and the launcher of every launch (`delegate_task`, `thread_launch`,
   `create_threads`, `ssh_thread_launch`). A promotion stops the walk. A launcher not loaded on this client still
   counts when its id is a bot thread id (today's rule for delegated launches).
3. `isVisibleWork` goes away. Tests that encoded the leak as intended are rewritten, as #4739 did on web.

Red first: tests in `visibility.test.ts` (finished coding by `botWorkKind`, by a bot launch, remote, with subagents
and the threads it launched) and a mobile list test (`threadListV2.botVisibility.test.ts`) that a finished bot
coding thread stays out with the setting off and is listed with it on.

## Decisions
- Follow web exactly: lineage to any bot work hides, the fold no longer decides with the setting off.
- Keep the promotion exemption: it is the user's explicit choice and web has no such launcher.
- Plan audit (Codex gpt-6.1-terra xhigh, round 1, FAIL on two P1s), both resolved:
  - P1 lift pins: `visibility.ts` and `state/models.ts` are hash-pinned adapted lifts. Their lines in
    `scripts/v1-lift.d/v1_packages.txt` are updated, with a `docs/PROVENANCE.md` row and the deliberate difference in
    `docs/parity/bot-work-list-visibility.md`.
  - P1 reachability: hidden threads stay reachable because mobile list search ignores the hidden set
    (`apps/mobile/src/features/threads/threadListV2.ts` `buildThreadListV2Items`), at any age; Bot Home lists current
    tasks. Pinned by the new list test ("still finds it in search").
  - P2s kept as decisions: mobile walks both the subagent parent and the launcher (a superset of web's one-edge
    walk), and a launcher without an environment resolves to the thread's own machine (the existing delegated rule),
    never a same-id thread elsewhere (test "matches a launcher only in its own environment").
- GOAT 1's "never stranded" fallback (bot coding back in Threads while Home cannot govern: list pending, failed,
  not permitted, capability withdrawn, other computer) no longer applies to threads whose own record names bot work,
  as on web. Home's rule still decides threads with no bot record (`goatBotHomeThreadHiding.test.tsx` `fw*`).
- Tests that encoded the leak were rewritten: `visibility.test.ts` (10), `homeThreadVisibility.property.test.ts`
  (bot-launched threads hidden off Home's list now count as `exception`; "everything Home lists is hidden" unchanged),
  `goatBotHomeThreadHiding.test.tsx`, `useThreadListV2.test.tsx` (the hold test split per setting, as web's
  `BotCodingFold.test.tsx`) and `threadListV2.botVisibility.test.ts`.
- C-gate review round 1 (Codex gpt-6.1-terra xhigh, FAIL):
  - P1 fixed: the walk now takes web's side-chat step (`sideChatOf`, on the thread's own machine), so what a side
    chat of bot work launches stays hidden. Red test "hides what a side chat of bot work launches" failed before.
  - P2 fixed: a promotion ends the walk on every edge, the subagent parent too (it was implied by `isVisibleWork`
    before this change). Red test "keeps a promoted subagent of bot work, and its children, the user's" failed before.
  - P2 kept (fix forward): the command palette lists hidden bot threads by design (a search surface); threads
    launched by bot coding now show there on their own instead of folded under that coding thread
    (`packages/v1/client-runtime/src/state/launchFold.ts` `paletteListedThreads` groups only under shown parents).

## Verification Proofs
- Red: `a83cc006c8` (tests only) on base `26f5ca3f7b`: `visibility.test.ts` 6 new cases fail; mobile
  `threadListV2.botVisibility.test.ts` "keeps it and everything under it out" fails with
  `['fix-login', 'fix-login-task', …]` listed. Rechecked after the fixture fix: base `visibility.ts` -> 5 failing there.
- Green at `27875a883d`: `@goat/client-runtime` vitest 463 files, 5170 passed; `@goat/mobile` vitest 837 files, 8050
  passed, 1 skipped; typecheck exit 0 for `@goat/client-runtime`, `@goat/mobile`, `@goat2/web`, `@goat2/client`;
  `pnpm check:ratchets` exit 0; `python3 scripts/v1-lift.py --check` 0 problems;
  `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- NOT RUN: iOS simulator (no `apps/mobile/src` production change; tests only); full CI suite.

## Open Gaps
1. Bot Home's task list on mobile drops unpinned finished tasks older than 3 days
   (`apps/mobile/src/features/goat-bot/MobileBotTaskList.tsx`); older bot work is reachable by search only, as on web.
2. Web #4739 Open Gaps 3-4 (observer machine without the bot, peers without lineage/`bot_work_kind`) apply here too
   for threads with no launch record.
