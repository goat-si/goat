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

## Verification Proofs
(filled in as the work moves)

## Open Gaps
(filled in as the work moves)
