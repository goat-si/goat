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

## Review (Neon x Neon: `antigravity` / `gemini-4-neon`, `thought_level: "high"`)

- **Round 1** on `a6058bdb4fb919ffe97c719856b47bae01dc1a54`: **FAIL** (3 P1, 2 P2):
  1. **P1-1 (`is_safe_to_evict` incomplete `Fold` checks & fail-open reads)**: Switched `is_safe_to_evict` to `host.store().fold_checked(thread_id)` (failing closed on `Err` or `None`), checking `peer_exec::fold_is_idle(&fold)` plus `open_requests.is_empty()`, `running_child_ids.is_empty()`, `running_child_registrations.is_empty()`, and `pending_handoff.is_none()`. Made `waits::has_thread_wait` fail closed (`true`) when `!state.loaded`. Added regression test `is_safe_to_evict_protects_open_requests_remote_children_and_unloaded_waits`.
  2. **P1-2 (dangling `chat_tabs` entries on post-eviction failures breaking Hub archive export)**: Immediately prune each evicted tab from `bot.chat_tabs` right after `host.delete_thread` succeeds, so any subsequent error in `create_thread`, `append`, `update_tabs`, or concurrent archive cannot leave a dangling `chat_tabs` entry.
  3. **P1-3 (restoring a soft-deleted evicted bot chat tab created an orphaned `ThreadKind::Bot` thread)**: Updated `Host::restore_deleted_thread` (`crates/goat2-host-core/src/thread_actions/mod.rs`) to peek the receipt's bot ownership, serialize under `lock_bot_lifecycle`, validate bot existence, unarchived status, and `BOT_CHAT_TABS_MAX` BEFORE mutating the store, and re-attach restored `ThreadKind::Bot` chat tabs back into `bot.chat_tabs` (including crash-recovery reconciliation) BEFORE finalizing the receipt and purging the snapshot. Added regression test `restoring_soft_deleted_evicted_tab_reattaches_without_orphaning_and_respects_cap`.
  4. **P2-4 (RFC 3339 lexicographic ordering)**: Added zero-dep chronological `parse_rfc3339_utc` + `closed_at_order_key` in `crates/goat2-contracts/src/bot_chat_tabs.rs` shared by `BotProfile::last_closed_chat()` and eviction sorting. Added unit tests in `bot_lifecycle.rs` and `chat_tabs_tests.rs`.
  5. **P2-5 (lock granularity & TOCTOU narrowing)**: Switched `BotState::chat_tabs_locks` to per-bot mutexes and re-checked `is_fold_and_runtime_idle` immediately before `host.delete_thread`.
- **Post-fix verification**:
  - `cargo test -p goat2-contracts`: all unit, integration (incl. `bot_lifecycle` 7 passed & `generated` drift check), and doc tests passed.
  - `cargo test -p goat2-host-core --lib thread_actions`: 41 passed, 0 failed.
  - `cargo test -p goat2-host-bot --lib bot::chat_tabs`: 11 passed, 0 failed; `bot::auto_hub::archive`: 28 passed, 0 failed; `bot::waits`: 41 passed, 0 failed.
  - `cargo clippy -p goat2-contracts -p goat2-host-core -p goat2-host-bot --all-targets -- -D warnings`: clean.
  - `cargo fmt --all --check`, `pnpm check:ratchets`, `git diff --check`: clean.
- **Round 2** on `5f268d9726dfe27b3e757925a2c6bfec16658bb4`: **FAIL** (2 P1, 2 P2, 2 P3 on the new soft-delete restore integration):
  1. **P1-1 (misclassifying external channel / unlinked / child `ThreadKind::Bot` threads as chat tabs)**: Added explicit `was_bot_chat_tab: bool` provenance to `ThreadRestoreBundle` (`crates/goat2-host-ports/src/thread_actions/mod.rs`) set during `delete_thread_with_receipt_inner` iff the thread was actually in `BotProfile.chat_tabs` (with `parent.is_none()`, `side_chat_of.is_none()`, and `!is_external_channel_thread_id` / `!is_unlinked_external_channel_thread_id`). Restoring channel threads, unlinked channel threads, session threads, and child/side-chats no longer touches `bot.chat_tabs` or hits `BOT_CHAT_TABS_MAX`. Added `restore_deleted_channel_and_unlinked_bot_threads_never_pollutes_chat_tabs`.
  2. **P1-2 (`RestoreDeletedThread` Hub write protection & `roster_bot`)**: Added `Command::RestoreDeletedThread { receipt_id, .. } => host.receipt_targets_bot_thread(receipt_id)` in `crates/goat2-host-core/src/core/commands/bot_writes.rs` and switched `validate_bot_tab_restore` to `self.roster_bot(bot_id)`.
  3. **P2-3 (startup crash reconciliation)**: Added `reconcile_delete_receipts_locked_with` so `Host::open` preserves crashed mid-restore bot-tab receipts until `Host::start` runs `self.reconcile_restored_bot_tab_receipts()` immediately after `load_bots`, re-attaching `bot.chat_tabs` before finalizing & purging the snapshot.
  4. **P2-4, P3-5, P3-6**: Prune `chat_tabs_locks` entries on unlock when `Arc::strong_count == 1`; tightened cap refusal wording to `"delete an old chat first"`; switched post-`create_thread` rollback in `chat_tabs.rs` to `host.delete_thread_hard` so failed creation emits no spurious soft-delete receipt.
- **Post-R2 verification**:
  - `cargo test -p goat2-contracts`: all unit, integration (incl. `bot_lifecycle` 7 passed & `generated` drift check), and doc tests passed.
  - `cargo test -p goat2-host-core --lib thread_actions`: 42 passed, 0 failed.
  - `cargo test -p goat2-host-bot --lib bot::chat_tabs`: 11 passed, 0 failed; `bot::auto_hub::archive`: 28 passed, 0 failed; `bot::waits`: 41 passed, 0 failed.
  - `cargo clippy -p goat2-contracts -p goat2-host-ports -p goat2-host-core -p goat2-host-bot --all-targets -- -D warnings`: clean.
  - `cargo fmt --all --check`, `pnpm check:ratchets`, `git diff --check`: clean.


