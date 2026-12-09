# Bot coding threads leak into Threads after their run ends

## Goal
With "Show bot conversations in Threads" off (the default), a thread a bot owns never appears in Priority or
Threads: its own conversations, its general work and its coding work, running or finished, local or on another
machine, with their subagents. Running coding work shows only in the "Bots · N running" fold; finished work stays
reachable from the bot's Tasks in Bot Home. With the setting on, bot work is listed, and a thread the fold shows is
never listed at the same time.

## Baseline & Audit Evidence
Baseline `origin/goat2` 578c8a5f1c.

- Reported (owner, 2026-12-09, screenshots): a bot launched 5 coding threads on remote machines; each left
  "Bots · 5 running" as its run ended and appeared as a top-level thread in Priority/Threads with the setting off.
- Inferred from code: `apps/web/src/threads/botCodingFold.ts:80-84` (578c8a5f1c) hid coding-owned threads only while
  `inBotCodingFold` held them (active run or BOT_CODING_HOLD_MS after it), so they were listed once the hold ended.
  The design comment called this intended ("coding work only while it runs"), from the S2c-web slice of D5.
- Inferred from code: the host keeps `botWorkKind` for the card's lifetime. It is recorded on `thread.created`
  (`crates/goat2-host-core/src/core/commands/create.rs`), copied when a creation line is rebuilt from a card
  (`crates/goat2-host-core/src/thread_actions/mod.rs:1171`) and relayed by mesh (`crates/goat2-mesh/src/cards_tests.rs:496`).
  A peer without `remote_dispatch.bot_work_kind/1` gets no kind; such a thread is still found through its launcher.
  No host change needed.
- Callers audited: `hiddenAsBotConversation` (only `apps/web/src/threads/listCards.ts`), `inBotCodingFold`,
  `botWorkOwnerOf`, `runningBotCodingRows` (fold and list only). No `packages/**` caller.
- Bot Home: the bot's Tasks list collects workers by lineage regardless of kind (`apps/web/src/host/cardSelectors.ts:180`),
  so finished coding threads stay reachable there.
- Mobile (inferred from code): it hides bot work through `packages/v1/client-runtime/src/goatBot/visibility.ts`
  (`isVisibleWork`: GOAT 1's rule that coding work is people's work), so finished bot coding threads are listed
  there too. That is separate code, which this change does not cover.

## Decisions
- `hiddenAsBotConversation(card, cards, localNodeId)` hides any card whose lineage reaches bot work; fold membership
  no longer decides visibility while the setting is off (the owner's report and brief, 2026-12-09). The setting-on
  path keeps its fold deduplication (`inFoldWithSubagents`).
- Tests that encoded the leak were rewritten: `threadListBotVisibility.test.ts` ("finished coding work is an ordinary
  thread again"), `botCodingFold.test.ts` ("once the hold ends the thread is listed again") and the screen-level
  `BotCodingFold.test.tsx` case, now split per setting. `listCardsIncremental.test.ts` keeps its descendant-update
  check with bot conversations shown, where a run start still changes visibility.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_bot_coding_th` | bot coding leak fix lane | web list filtering | see PR (2026-12-09) |

## Verification Proofs
- Red, on 600e1ce8da with the base fix below: 6 failing in the three target files, among them the screen test
  (`expected 'Threads…Fix login…' not to contain 'Fix login'`).
- Green after the fix: vitest `apps/web/src/threads/`, `apps/web/src/bot-home/` and
  `apps/web/src/v1/seam/goat2/sidebar/` -> 117 files, 793 passed, 1 skipped; `pnpm --filter @goat2/web typecheck` -> 0;
  `pnpm check:ratchets` -> 0; `python3 scripts/v1-lift.py --check` -> 0 problems.
- Base breakage: 578c8a5f1c exports `commandValueAnswer` and `type ThreadTarget` twice from
  `packages/goat2-client/src/index.ts`, so web vitest cannot parse and typecheck fails. Open PR #4730 removes both
  duplicates. The runs above applied that same two-line removal locally, left uncommitted.
- NOT RUN: mobile simulator (no mobile change); full CI suite.

## Open Gaps
1. Mobile lists finished bot coding threads (`packages/v1/client-runtime/src/goatBot/visibility.ts` `isVisibleWork`);
   it needs its own change with the simulator check from AGENTS.md.
2. Fast CI on this PR stays red on TypeScript until #4730 lands on `goat2`.
3. P2 (review, Codex gpt-6.1-terra xhigh, PASS): a client that holds a finished coding card but not the bot that
   launched it (an observer machine) hides it from the list, and Bot Home cannot reach it either, because Bot Home's
   Tasks only list workers under a loaded bot (`apps/web/src/bot-home/BotInspector.tsx`,
   `apps/web/src/host/cardSelectors.ts`). Next: an "unattributed bot work" entry in Bot Home, or a tested route.
4. P2 (review, older behavior): a peer without the lineage and `bot_work_kind` capabilities gets neither field
   (`crates/goat2-host-core/src/mcp/remote_dispatch/remote_launch.rs`), so its thread cannot be identified as bot
   work and is still listed while the setting is off. Next: carry the kind for old peers, or accept and document the gap.
