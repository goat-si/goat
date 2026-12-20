# Lift 32 Bot Chat Tab Limit & Auto-Evict Oldest Idle Closed Tabs

## Goal

Users were permanently blocked from creating new GOAT Bot chats after 32 chats (open or closed) because `BOT_CHAT_TABS_MAX` was `32` (`crates/goat2-contracts/src/bot.rs`) and `chat_tabs.rs` counted closed tabs toward the cap without any UI path to delete old closed bot chat threads.

## Baseline and Audit

- Base: `origin/goat2` at `716c8854d9e5f5679220f6cc291ee869aa19326d` (2026-12-20).
- Audited all consumers across `crates/`, `packages/`, `apps/web`, `apps/mobile`, `apps/mobile-ios`, and `apps/mobile-android`:
  - `crates/goat2-contracts/src/bot.rs`: `BOT_CHAT_TABS_MAX = 32` (no generated TS/schema constant; `ClientFrame.schema.json` doc comment references `BOT_CHAT_TABS_MAX` symbolically).
  - `crates/goat2-host-bot/src/bot/chat_tabs.rs`: counted open + closed live tabs against `BOT_CHAT_TABS_MAX` and refused once full; also had no serialization lock around concurrent `bot_chat_tab` mutations.
  - `crates/goat2-host-bot/src/bot/auto_hub/archive.rs`: validates `p.chat_tabs.len() <= BOT_CHAT_TABS_MAX` alongside the total Hub cap `MAX_CHATS = 2048` and `MAX_BYTES = 128 MiB`.
  - `crates/goat2-host-bot/src/bot/pool_sync.rs`: `PoolReplicaProfile` does not include `chat_tabs`.
  - `crates/goat2-host-ws/src/ws/phone_roster.rs`: strips `closed_at.is_some()` tabs before sending the roster to phones.
  - `apps/web`, `apps/mobile`, `apps/mobile-ios`, `apps/mobile-android`: zero hardcoded 32 tab caps; web `.bct-bar` and mobile `MobileBotChatSwitcher` already use horizontal scrolling. Web `BotChatTabBar.tsx` did not scroll newly activated tabs into view when overflowing horizontally.

## Decisions and Headroom Math

1. **Raise `BOT_CHAT_TABS_MAX` from `32` to `512`** (`crates/goat2-contracts/src/bot.rs`):
   - One `BotChatTab` serializes to ~52 B open / ~92 B closed (~110 B worst-case).
   - 512 closed tabs add ~55 KiB; even with maximal `BotProfile` instructions (16 KiB) and purpose (4 KiB), one `BotProfile` / `BotChanged` WS frame stays under 80 KiB — <1% of `HOST_FRAME_MAX_BYTES` (`8 MiB`).
   - In Fleet Hub archives (`auto_hub/archive.rs`), 512 tabs per bot is 1/4 of `MAX_CHATS = 2048`, leaving 1,535 chats for other bots and channel bindings inside `MAX_BYTES = 128 MiB`.
   - Fully backward-compatible with all existing profiles (`0..=32` tabs) and Hub archive import/export.
2. **Safe oldest-closed-tab auto-eviction at cap + serialized tab mutations** (`crates/goat2-host-bot/src/bot/chat_tabs.rs`, `mod.rs`, `waits.rs`):
   - Added `BotState::chat_tabs_lock` (`tokio::sync::Mutex<()>`) so concurrent `bot_chat_tab` calls cannot race past `BOT_CHAT_TABS_MAX` or race `close`/`reopen` against eviction.
   - `open_with_max` validates `model_selection` **before** evicting anything so an invalid open request never deletes an existing chat.
   - When `live >= max_tabs`, evicts the oldest idle closed tab(s) deterministically in `(closed_at, tab_index)` ascending order (exact inverse of `BotProfile::last_closed_chat()`):
     - Protects any closed tab that has an active run, queued input, busy runtime, live child/side-chat thread, bound scheduled task, active `bot.wait_until` watch/pending wake, or thread board (`board.jsonl`).
     - Deletes the evicted tab's thread via `host.delete_thread` (preserving 7-day soft-delete recovery when enabled) and removes its cached brief record via `brief::forget_record` before pruning its entry from `bot.chat_tabs` — never orphaning a living `ThreadKind::Bot` thread.
     - Re-checks bot existence and `archived_at` after awaited eviction; cleans up any newly created thread if `append` or `update_tabs` subsequently fails.
     - Refuses with `Reason::NotAllowed` only when all `BOT_CHAT_TABS_MAX` tabs are open or every closed tab is still busy / bound to active work.
   - Split `chat_tabs` unit tests into `crates/goat2-host-bot/src/bot/chat_tabs_tests.rs` to keep production Rust files under the 1,000-line ratchet.
3. **Web active-tab scroll** (`apps/web/src/bot-home/BotChatTabBar.tsx`, `botChatTabs.test.ts`):
   - Added a React 19 ref callback on the active tab (`scrollActiveTabIntoView`) calling `node.scrollIntoView({ block: "nearest", inline: "nearest" })` with zero `useEffect` hooks.

## Verification

- **Red-first proof** (on base `716c8854d9e5f5679220f6cc291ee869aa19326d` before code changes):
  - `cargo test -p goat2-host-bot --lib bot::chat_tabs::tests::bot_can_open_more_than_32_chat_tabs_and_persist_them` failed at tab index 32 with:
    `open tab 32 failed: a bot keeps at most 32 more chats, open or closed; delete an old chat's thread first`.
- **Green verification**:
  - `cargo test -p goat2-contracts`: all unit, integration (incl. `bot_lifecycle` headroom test & `generated` drift check), and doc tests passed (0 failures).
  - `cargo test -p goat2-host-bot`: 395 passed, 0 failed (incl. 8 `bot::chat_tabs` tests and `hub_archive_exports_and_restores_more_than_32_bot_chat_tabs`).
  - `cargo clippy -p goat2-contracts -p goat2-host-bot --all-targets -- -D warnings`: clean.
  - `cargo fmt --all --check`: clean.
  - `pnpm --dir apps/web exec vitest run src/bot-home/botChatTabs.test.ts src/bot-home/BotChatTabs.test.tsx src/bot-home/BotChatTabShortcuts.test.tsx src/ui-state/imeEnterGuards.test.tsx`: 4 files, 22 tests passed.
  - `pnpm --filter @goat2/web typecheck`: clean.
  - `pnpm check:ratchets`: clean (`rust-file-lines-over-1000` 134/134, `react-effect-hooks` 139/139).
  - `git diff --check` and `node --experimental-strip-types scripts/check-discipline.ts origin/goat2 HEAD`: clean.

NOT RUN: macOS/Windows host tests, iOS Simulator / Android emulator (`apps/mobile/` production code untouched), full workspace CI (`scripts/ci-full.sh`).
