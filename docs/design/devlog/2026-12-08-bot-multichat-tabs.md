# Bot multi-chat tabs and bot navigation shortcuts (#4246)

## Goal

A GOAT Bot can hold several topic chats at once, shown as a tab bar above its conversation, where each chat picks its own provider and model and shares the bot's identity, instructions, memory, tools and capabilities. A person can open, switch, rename, close and reopen chats on Web and Desktop, and switch, open, close and reopen them on Mobile. Bots without tabs behave exactly as before (`sessionThreadId`). The keyboard gains `bot.previous`, `bot.next`, `bot.jump.1..9` and `thread.rename` (issue section 2). Section 3 (fleet keybinding sync, service toggle) is out of scope.

## Baseline and audit

- Baseline `origin/goat2` at `3d5b73bc3f4ea9e9f8ade59337717cb698c01295` (2026-12-08).
- Inferred from reading code: a bot is one `bot`-kind card whose `botId` is set, and `BotProfile.session_thread_id` names it (`crates/goat2-contracts/src/bot.rs`). Every bot behavior keys on `registry::bot_of_thread` (57 call sites), so a lookup that knows the tabs gives a tab the bot's brief, memory ceiling, tools, archive refusals and worker parentage without touching each site.
- Hazards found while auditing: `change_thread` on a bot thread writes the bot's default model (`core/commands/execute_4_5.rs`); the deferred provider switch is one record per bot (`bot/registry.rs` `pending_deferred_switch`); the brief session record is one per bot (`bot/brief.rs` `Briefed.bots`, `bots/<botId>/session.json`). A tab would have overwritten all three.
- GOAT 1 had one fixed conversation per bot (`sessionThreadId`); there is no v1 code to lift. The tab bar follows the Orca reference in the issue.

## Decisions

- Contract: `BotProfile.chatTabs?: [{threadId, closedAt?}]` (the session thread is always the first tab and never listed), the closed `bot_chat_tab` client frame with `action` `open {title?, modelSelection?}` / `close {threadId}` / `reopen {threadId?}`, `host_status.botChatTabs`, and the phone hello capability `bot_chat_tabs` (mapped to the v1 environment capability `goatBotChatTabs`). At most 32 tabs; when full, the oldest closed tab leaves the list (its thread stays).
- Host (`crates/goat2-host-core/src/bot/chat_tabs.rs`): a tab is a new `bot` thread of the same bot. It starts on the bot's default model unless one is picked, and on the session thread's current runtime mode, so it never changes what the bot may do and stays clear of the per-bot runtime mode work in #4407. Close keeps the thread; reopen with no thread named restores the most recently closed tab. Archive stops runs in the tabs, and delete removes them.
- `bot_of_thread` returns the bot as seen from the chat (`session_thread_id` = the tab), and `primary_bot_of_thread` matches the session thread only. `change_thread` on a tab takes the plain thread path and never moves the bot default. The deferred-switch record and `sync_bot_after_deferred_switch` ignore tabs, and each tab keeps its own brief record (`bots/<botId>/tabs/<thread>.json`).
- Web: `BotChatTabs` and `BotChatTabBar` render flat, borderless tabs (DESIGN.md `FE-COLOR-RESTRAINT-01`, `FE-PILL-NEST-01`). The active tab is remembered per bot in localStorage; the bot row seen by `BotChat` becomes the tab's (`tabThreadId`). On a tab, the composer's model chip sends `change_thread` to the tab instead of `update_bot`, and the tab keeps its own draft and outbox.
- Keyboard: `bot.previous` / `bot.next` default to Alt+ArrowUp / Alt+ArrowDown, `thread.rename` to Alt+R; `bot.jump.N` has no default binding. The bot order is the sidebar's (pinned bots, then the roster). macOS Option+R already resolves to `r` through the existing Option-glyph table. A subagent's extra physical-key rule was reverted because it would have matched the wrong letter on non-QWERTY layouts. The command palette gains Previous bot and Next bot actions, and `thread.rename` appears as a shortcut on the palette's Rename row.
- Mobile: the v1 bridge maps `chatTabs` and adds `channel.botChatTab`; ingest sends to open tabs and refuses closed ones. `useMobileGoatBotSession` takes the selected chat (history, pending, sends, send registry). `MobileBotChatSwitcher` adds chips, New chat, long-press to Close, and Reopen, gated on `goatBotChatTabs`. Mobile has no per-chat model picker, and the header's bot model menu (`update_bot`) is hidden while a tab shows, so a tab keeps the model the host stores for it.

## Verification (observed on this branch before the PR; SHAs below)

- Red first, host: with the `change_thread` guard reverted (`primary_bot_of_thread` back to `bot_of_thread`), `a_tab_keeps_its_own_model_and_never_moves_the_bot_default` failed with left `gpt-5-mini`, right `gpt-5`. It passed with the guard in place.
- Red first, mobile: with the session hook ignoring the selected chat, both tests in `useMobileGoatBotSession.chatTabs.test.tsx` failed; they pass with the override.
- `cargo test -p goat2-host-core --lib`: 1364 passed, 3 failed under load (`external_mailbox_tests::stress_50…`, `stuck_folder_tests::a_stuck_thread_folder…`, `restore_overlap_tests::a_busy_thread…`). Re-run alone with `bot::chat_tabs`: 7 passed.
- `cargo test -p goat2-host-ws --lib`: 269 passed. `cargo test -p goat2-host --test bot_runtime --test remote_bots --test bot_model_policy_status --test admission --test phone_ws`: 24, 1, 102, 21 and 6 passed.
- `cargo test -p goat2-contracts` with generated TypeScript and schema blessed: all passed. `cargo fmt --all -- --check` and `cargo clippy -p goat2-contracts -p goat2-host-core -p goat2-host-ws --all-targets -- -D warnings`: clean.
- Web vitest (bot-home, ui-state, keybindings, palette): passed, including `BotChatTabs.test.tsx` (open, switch, rename, close and reopen over the demo host). Mobile `vp test run` over goat-bot, workspace, threads and keyboard: 319 files and 2259 tests passed. `packages/v1/shared` keybinding tests: 13 passed.
- `pnpm run check:ratchets`, `node scripts/check-discipline.ts`, `node scripts/check-web-i18n.ts` and `git diff --check`: clean.

NOT RUN: GOAT Dev iPhone or iPad simulator (Linux lane host); Windows or macOS host runs; full CI (`scripts/ci-full.sh`, coordinator only).

## Review (Codex gpt-6.1-terra, xhigh)

- Round 1 on `c0969584f0` found two P1s, both fixed in `c9d85d011f` with red-first tests. First, archiving did not hold or clear a tab's queue; `archive_holds_each_tab_queue…` failed with the hold reverted. Second, at the cap, the oldest closed tab was dropped while its thread lived on; the cap now refuses, and tabs whose thread was deleted are pruned. It also found two P2s, both fixed: the main bot's model menu still showed on mobile tabs, and the mobile work list missed tab-started work. The `botChannelMethods.test.ts` tab-work test failed with the old `botWorkCards`.
- Round 2 on `c9d85d011f`: no P0/P1. Two P2 fix-forwards remain open. Archive records a tab hold only after placing it, so a crash between the two leaves a hold restore cannot identify. Restore ignores `ResumeQueue` failures before it removes the record.
- After review: `7b62ef29fa` (lint reasons on two clippy allows, a comment-only change), then the palette's Previous bot and Next bot actions gated on the host port's `stepBot`, so GOAT 1 palette parity holds without it (`useForkPaletteItems.test.tsx`).
- Full web `npx vitest run`: 953 files passed and 4 failed. One was the palette parity test, now fixed and passing. The other three (`V1ChangesSurface.browser`, `RemoteReplayPaint.browser`, `notifications.perf`) passed when re-run alone, so they were timing failures under load.

## Rebase onto origin/goat2 c31eb00a89 (2026-12-08)

- Rebased the unpushed branch onto `c31eb00a89`, which includes #4407 (`BotProfile.runtime_mode`, `CreateBot.runtime_mode`, the mobile runtime mode picker). The `BotProfile` conflict kept both fields. The mobile `GoatBotScreen` conflict kept #4407's runtime picker together with the hidden model menu on tabs. A chat tab still starts on the session thread's current runtime mode.
- Follow-ups for the new base: `runtime_mode: None` in the tab tests' `CreateBot`, regenerated `BotProfile.ts` and `fixtures.gen.ts`, a `client_frame/bot_chat_tab.json` fixture (the round-trip inventory needs one per tag), and the `state/entities` mock in #4407's `GoatBotScreen.runtimeMode.test.tsx`.
- Re-verified on the rebased tree:
  - Rust: `cargo fmt --all -- --check`, clippy `-D warnings` (contracts, host-core, host-ws) and `cargo test -p goat2-contracts` all clean. `cargo test -p goat2-host-core --lib bot::`: 305 passed. `goat2-host-ws --lib`: 269 passed. `goat2-host` tests `bot_runtime`, `remote_bots`, `bot_model_policy_status`, `admission` and `phone_ws`: 24, 1, 102, 21 and 6 passed.
  - TypeScript: typecheck of web, mobile, client-runtime, contracts, shared and contracts-rs clean. `check:ratchets` clean. Web subset (bot-home, ui-state, keybindings, palette, `c52c`, providers): 567 passed. client-runtime `src/goat2`: 551 passed. shared keybindings: 6 passed. Mobile goat-bot: 1150 passed, and the `runtimeMode` test passes with the mock. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
