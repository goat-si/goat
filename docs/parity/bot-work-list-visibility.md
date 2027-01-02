# Bot work in thread lists

Status (2027-01-02): the mobile paths below are the React Native app's, removed on 2026-12-23 (#7118). The native apps keep
the "Show GOAT Bot threads" setting with their own code: iOS `hidesGoatBotThreads`
(`apps/mobile-ios/Sources/Features/Threads/List/ThreadListPartitionModels.swift`), Android `threadsHiddenUnderBots`
(`apps/mobile-android/app/src/main/java/si/goat/mobile/features/threads/list/ThreadParentMove.kt`).

GOAT 2 keeps every thread a bot dispatched out of the Threads list while "Show GOAT Bot threads" (mobile) or "Show
bot conversations in Threads" (web) is off, coding work included, running or finished. GOAT 1 listed coding a bot
sent to a worktree as people's work. This is a deliberate difference (owner, 2026-12-09, web #4739 and its mobile
follow-up).

## GOAT 1

`packages/client-runtime/src/goatBot/visibility.ts` @ `916b5ccc1b2` hides a bot's conversations, its task workers
and its chores with their subagents and delegated children. Its lineage walk stops at coding work and at any launch
that is not `delegate_task` (`isVisibleWork`, `visibility.ts:115-120,132,186`), so a bot's coding threads, and whatever
they launch, are listed.
Home's current task links hid the coding a bot was working on while Home could govern; when Home's list read was
pending, failed or not permitted, that coding came back to Threads.

## GOAT 2

- Web: `apps/web/src/threads/botCodingFold.ts` `hiddenAsBotConversation` hides any card whose lineage (parent, else
  launcher, else side chat) reaches a bot's own thread or a card with `botWorkKind`.
- Mobile: `packages/v1/client-runtime/src/goatBot/visibility.ts` `goatBotObservationThreadKeys` hides a thread when it
  is a bot's conversation, carries any `botWorkKind`, is GOAT 1's own bot work, was launched by a bot
  (`isGoatBotLaunch`), or is listed by the bot's rows or Home; and every thread below one by subagent parent, by
  any launch, or as a side chat of it. A launcher with no environment is the thread's own machine. A promotion is
  the user taking the thread as theirs: it is never hidden for its launch and the walk stops there on every edge.
- With the setting on nothing changes: bot work is listed, and the "Bots · N running" fold keeps the coding it shows
  out of the list.
- Hidden bot work stays reachable: list search ignores the hidden set on both clients (mobile
  `apps/mobile/src/features/threads/threadListV2.ts` `buildThreadListV2Items`), and Bot Home lists the bot's current
  tasks.
