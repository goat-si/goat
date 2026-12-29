# 2026-12-29 — `goat2-host-core` Monolith Splits Batch 1

## Scope & Base

- **Branch:** `feat/host-core-monolith-splits-batch-1`
- **Base commit:** `4bc33b8cce27ead7bef0936cb943c97cc210584e`
- **Targets (4 production Rust monoliths > 1,000 lines in `crates/goat2-host-core/src`):**
  1. `crates/goat2-host-core/src/bot/commands.rs` (2,346L total / 1,082L prod)
  2. `crates/goat2-host-core/src/core/host_runs.rs` (1,493L total / 1,493L prod)
  3. `crates/goat2-host-core/src/thread_actions/mod.rs` (1,190L total / 1,186L prod)
  4. `crates/goat2-host-core/src/mcp/completion_gate.rs` (1,171L total / 271L prod)
- **Out-of-scope guarantee:** Zero edits outside these 4 target modules and this devlog (no edits to `core/mod.rs`, `Cargo.toml`, `scripts/*`, `bot/commands/roster.rs`, or `bot/commands/tests/auto_roster.rs`).

## Decomposition & Genuine Deduplication

### 1. `crates/goat2-host-core/src/bot/commands.rs` (2,346L -> 46L)

Decomposed into focused submodules while preserving `pub(crate) mod roster;` (`bot/commands/roster.rs`, 377L untouched), `bot/commands/tests/auto_roster.rs` (747L untouched), all `pub`/`pub(crate)` re-exports, and `BOT_LIFECYCLE_LOCKS` lock acquisition/cleanup order:

- `crates/goat2-host-core/src/bot/commands.rs` (46L): thin module facade + shared `bot_not_found`, `internal_err`, and `bot_reply` helpers.
- `crates/goat2-host-core/src/bot/commands/update.rs` (434L): `BotChange`, `apply_memory_capabilities`, `apply_bot_model_selection`, `set_bot_exclude_shared_memory`, `update_bot_with_memory_isolation`, runtime mode helpers.
  - Deduplication: collapsed the identical `cross_provider` vs same-provider `model_elsewhere` validation branches into one check on `&wanted` (since `wanted == current` when `!cross_provider`).
- `crates/goat2-host-core/src/bot/commands/lifecycle.rs` (506L): `BOT_LIFECYCLE_LOCKS`, `lock_bot_lifecycle`, `cleanup_bot_lifecycle_lock`, `ArchivedRoutines`, `archive_bot`, `restore_bot`, `delete_bot`.
  - Deduplication: extracted `stop_and_drain_bot_thread` shared by session-thread and chat-tab archive draining; extracted `ArchivedRoutines::extend_paused_tasks` shared by pre-pause and post-pause task ID collection.
- `crates/goat2-host-core/src/bot/commands/notes_ops.rs` (78L): `list_bot_notes`, `write_bot_notes`, `mark_read`.
  - Deduplication: extracted `list_notes_reply` shared by `list_bot_notes` and `write_bot_notes`.
- `crates/goat2-host-core/src/bot/commands/tests/mod.rs` (432L) and `crates/goat2-host-core/src/bot/commands/tests/lifecycle.rs` (832L): extracted inline `#[cfg(test)] mod tests` with 0 deleted tests.

### 2. `crates/goat2-host-core/src/core/host_runs.rs` (1,493L -> 462L)

Decomposed without editing `crates/goat2-host-core/src/core/mod.rs`:

- `crates/goat2-host-core/src/core/host_runs.rs` (462L): runtime updates/overlays, start-hold pending/publish, run-stop timers, read-refresh tracking, sign-in links, `stop_held_turn`, `goal_control`, plus shared `thread_not_found` and `mark_pending_stopped` helpers.
- `crates/goat2-host-core/src/core/host_runs/stop_guard.rs` (625L): `stop_thread`, `stop_run`, `cancel_task`, `cancel_task_with`, `stop_for_capability_change`, `admit_stop`, out-of-band start interrupts, `retire_engine_session`, `ask_through`, `StopRequestGuard`, `ReplySlot`.
  - Deduplication: extracted `ask_guarded_stop` shared by `cancel_task_with` and `stop_for_capability_change`, and unified pending-start stop marking via `mark_pending_stopped` across `carry_start_stop` and `admit_stop`.
- `crates/goat2-host-core/src/core/host_runs/start_gate.rs` (113L): `start_gate_probe`, `open_start_gate`, `bind_start_gate`, `refuse_start_gate`, `await_start_gate`.
- `crates/goat2-host-core/src/core/host_runs/child_waits.rs` (252L): child waiters, wait-mode tracking, promoted waits, and `reserve_child` (`deliver_to_waiters_for` kept visible to `crate::core` via `pub(in crate::core)`).
  - Deduplication: extracted `lock_waiters`, `lock_wait_mode`, `lock_promoted_waits`, and `any_waiter` helpers (eliminating repeated lock-expect chains and reducing `rust-production-unwrap-expect` by 16).

### 3. `crates/goat2-host-core/src/thread_actions/mod.rs` (1,190L -> 165L)

- `crates/goat2-host-core/src/thread_actions/mod.rs` (165L): module facade, `organize`, `is_thread_running`, `has_active_local_thread_for_root`, `detach_thread`, `promote_worktree_branch`, `sweep_auto_settle`, `sweep_auto_settle_after`, plus `thread_not_found` and `internal_refusal`.
- `crates/goat2-host-core/src/thread_actions/delete.rs` (422L): `DeleteChildGuard`, hard delete, soft-delete with 7-day receipt.
  - Deduplication: extracted `delete_thread_dispatch`, `begin_actor_delete`, `settle_cell_journal_after_delete`, and `cleanup_deleted_thread` shared across `delete_thread_hard_inner` and `delete_thread_with_receipt_inner`.
- `crates/goat2-host-core/src/thread_actions/restore.rs` (522L): receipt reconciliation, listing, purging, pruning, and soft-deleted thread restore (preserving `purge_changes` -> `lock_bot_lifecycle` -> `RECEIPTS_LOCK` lock ordering).

### 4. `crates/goat2-host-core/src/mcp/completion_gate.rs` (1,171L -> 256L)

- `crates/goat2-host-core/src/mcp/completion_gate.rs` (256L): production completion gate logic + `dispatch` and `RemoteDispatchService::lock_state` deduplication helpers.
- `crates/goat2-host-core/src/mcp/completion_gate/tests.rs` (84L): extracted unit tests via `#[cfg(test)] #[path = "completion_gate/tests.rs"] mod tests;`.
- `crates/goat2-host-core/src/mcp/completion_gate/restart_tests.rs` (815L): extracted restart/goal integration tests via `#[cfg(test)] #[path = "completion_gate/restart_tests.rs"] mod restart_tests;`.

## Replacement Check

- 0 duplicate copies remaining of any deduplicated helper (`stop_and_drain_bot_thread`, `ArchivedRoutines::extend_paused_tasks`, `list_notes_reply`, `ask_guarded_stop`, `mark_pending_stopped`, `lock_waiters`/`lock_wait_mode`/`lock_promoted_waits`/`any_waiter`, `begin_actor_delete`, `settle_cell_journal_after_delete`, `cleanup_deleted_thread`, `delete_thread_dispatch`, `dispatch`, `lock_state`).
- Every modified/new file is <= 1,000 lines (range: 46L–832L).

## Verification (fresh on code tip `8966af53d37`)

- `cargo fmt --all -- --check`: PASS
- `CARGO_BUILD_JOBS=2 cargo clippy --locked --all-targets -p goat2-host-core -- -D warnings`: PASS (0 warnings)
- `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-core --lib`: PASS (853 passed, 0 failed, 3 ignored)
- `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-core --test session_reuse`: PASS (10 passed, 0 failed)
- `CARGO_BUILD_JOBS=2 cargo check --locked -p goat2-host-bot -p goat2-host-mcp-dispatch`: PASS (downstream crates compile cleanly)
- `pnpm check:ratchets`: PASS
  - `rust-file-lines-over-1000`: `117 -> 113 / 118` (`-4`)
  - `host-core-src-lines`: `81087 -> 80924 / 81182` (`-163` net production lines)
  - `rust-production-unwrap-expect`: `1222 -> 1206 / 1610` (`-16`)
- `python3 scripts/check-layers.py --manifests`: PASS (80 crates, 0 without a layer, 0 layer violations)
- `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS (0 findings)
- `.dSYM` check (`ls target/debug/deps/*.dSYM 2>/dev/null | wc -l`): `0`
- `NOT RUN: cargo test -p goat2-host` (Linux sandbox lacks `libssl-dev` / `pkg-config` OpenSSL headers for `openssl-sys`).

## Pre-PR Review

- **Independent C4 Review R1** (`anthropic/claude-opus-5-6`, high reasoning effort, on `8966af53d37`): **PASS** — 0 P0, 0 P1, 0 P2 findings. Confirmed strict write scope, semantic equivalence across all deduplicated helpers, preserved lock acquisition ordering (`purge_changes` -> `lock_bot_lifecycle` -> `RECEIPTS_LOCK`, `wake_admission` -> `fence`, `sessions` -> `retiring_engines`, `BOT_LIFECYCLE_LOCKS`), preserved visibility/APIs, Replacement Check (0 duplicates remaining in scope), 0 deleted tests, and GOAT 1 parity. P3 devlog updates (line count, discipline/review status, removing machine identifier) applied here.
