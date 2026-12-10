# Multi-desktop GOAT Bot: secondary desktops open the Pool's main bot

## Goal

When the owner opens GOAT on a second desktop, its Bot home shows the one GOAT conversation of the
Pool's main bot, live, instead of an empty local `GOAT` ("What can GOAT help with?"). The Pool
(`GOAT2_POOL=1`) stays off by default until its remaining parts below land.

## Baseline & Audit Evidence

Baseline `origin/goat2` `31e6027c777` (2026-12-10).

- Reported (owner, 2026-12-10): a second Mac on `goat2-v0.1.0-nightly.20261210.2`, mesh healthy,
  showed an empty local GOAT instead of the main Mac's GOAT Bot conversation.
- Inferred from code: the Pool switch is off by default, so every desktop creates its own main bot
  `goat` at start (`crates/goat2-host-core/src/bot/registry.rs:861`). That is the reported state.
- Inferred from code: with the Pool on, the desktop that loses the main claim makes no local main
  (`crates/goat2-host-core/src/bot/pool.rs:237` `blocks_local_main`, journal `main_elsewhere` at
  `pool.rs:152`), but nothing told a client where the main lives. `host_status` had no Pool field
  (`crates/goat2-contracts/src/subscribe/host_frame_status.rs`), and the web picks the main row
  from `botRows` (`apps/web/src/host/cardSelectors.ts:146`), which keys remote bot cards by bot id
  only. Every machine's main bot is `goat`, so the main row was missing, the archived former
  main, or the `goat` card of whichever machine came last. `Workspace.tsx` also read this host's
  profile by bot id for the chat tabs of a remote row.
- Inferred from code: the remote cards feed already carries other machines' bot cards
  (`subscribe_cards includeRemote`), `list_bots` with `machine` reads another machine's bots
  (`host_status.remoteBots`), and `BotChat` already runs a bot whose card has `machine`.

## Decisions

- The host serves `host_status.poolMain {botId, nodeId}` while the switch is on and the join
  journal names a main on another machine (`crates/goat2-host-core/src/bot/pool_view.rs`). The view
  is refreshed after every join run, finished or cut off, and once at start from the last journal,
  and wakes `subscribe_host_status` when it changed. A main whose ids a `MachineRef` would refuse
  is left out, so the status frame still serializes.
- The record does not carry the main's session thread; changing the raft entry format was out of
  scope. The web reads it with `list_bots` on that machine (`apps/web/src/bot-home/poolMainBot.ts`),
  once the host status names a main. A failed or empty read is tried again after 2 s, doubling up to
  60 s, without waiting for another status (that machine may come online with no status change
  here); a read profile is read again every 60 s. A new main or the last watcher leaving stops the
  timer and drops older answers.
- A bot whose card is on another machine opens in `BotChat` under its machine-scoped thread key
  (the store keys remote threads so): its view subscribes on that machine, and sends and queue
  commands keep the raw thread id with the machine named. Before this, the remote bot path
  subscribed with the raw id on this host and sent without the machine (review round 1 P1). Like
  any remote thread, the chat now opens that machine's link once on mount.
- The Pool main row replaces this desktop's rows with the same bot id (the archived former main is
  still listed under Settings > Bots) and is not applied while this machine still has a live main
  of its own or before the main's card arrives.
- `GOAT2_POOL` stays off by default: items 2 and 3 below are open.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat2_multidesktop-bot-pool-sync` | Lane B | `host_status.poolMain` + Bot home main row | see PR (2026-12-10) |

## Verification Proofs

- RED (observed, `pool_view::for_clients` answering `None` as on the baseline):
  `cargo test -p goat2-host-core --lib bot::pool::tests::view`: 4 failed, 3 passed.
- RED (observed, `withPoolMainRow` returning the rows unchanged): `vitest run
  src/bot-home/poolMainBot.test.ts`: 1 failed, 6 passed.
- GREEN: `cargo test -p goat2-host-core --lib bot::pool`: 54 passed;
  `cargo test -p goat2-contracts --test pool_main_status`: 3 passed; `vitest run
  src/bot-home/poolMainBot.test.ts`: 7 passed. Final-head gates are listed in the PR.
- Review round 1 (Codex gpt-6.1-terra xhigh): BLOCK, two P1s (remote thread identity in `BotChat`,
  retry only on a later status). Fixed in `82cb4baf1a9`. RED for the first: the new
  `apps/web/src/bot-home/BotChatPoolMain.test.tsx` failed on the old `BotChat` (`subscribe_thread`
  without the machine), passes after. Three `BotModelDock` tests now answer the `open_machine`
  the remote chat sends on mount; the #4778 test checks that Enter adds no `open_machine`.
- Review round 2 (same reviewer, final round): BLOCK, one P1. The feed replays a cached status
  synchronously inside `watchHostStatus`, before the reader counted as watching, so that read was
  skipped; a watch after the last watcher left never restarted the refresh. Fixed in the next commit
  (the reader is active before it watches and reads once after). RED: the new reader test failed on
  the round-2 head, passes after. Per the two-round limit (AGENTS.md "Review rules") there was no
  third round; the fix is covered by that test.
- NOT RUN: a live two-desktop session with `GOAT2_POOL=1` (the switch is off on the owner's
  machines; turning it on is an owner decision while items 2 and 3 are open).

## Open Gaps

1. Stand-in replies: copy the main bot's conversation and memory so a stand-in can answer live
   while the main's machine sleeps (`docs/lanes/goat2_bot_redesign.md`, `GOAT2_POOL=1` item 2,
   Step 4). Host side: Lane B2, `docs/design/devlog/2026-12-10-pool-standin-replication.md`.
2. UI callers for `PoolPrimarySet` (`crates/goat2-control/src/state.rs:303`) and
   `failover_notice` (`crates/goat2-host-core/src/bot/pool_brain.rs:286`): none in `apps/web`.
   Lane B3 (`goat2_pool-ui-failover-tray`): `host_status.poolBrain` + `pool_primary_set`, see
   [2026-12-10-pool-primary-failover-ui.md](./2026-12-10-pool-primary-failover-ui.md).
3. Rows outside the workspace: tray menu, notifications and the shortcut dispatcher still read
   `botRows` alone, so a notification of the remote main thread opens it as a thread, not in the
   Bot home.
   Lane B3: tray and notifications follow the Pool main; the shortcut dispatcher and deep links remain.
4. Known limit (ledger item 1): an effect still running when its permit ends is not called back.
5. `worker_only_model` needs per-worker provider catalogs in the Pool record.
6. Turn `GOAT2_POOL` on by default only after 1 and 2, with a live two-desktop run.
