# Channel Outbox Fence Deduplication & P1/P2 Fixes (Lane D2)

## Goal
1. Fix P1 own-bot Telegram 16-row claim bug (`crates/goat2-host-channels/src/telegram/manager_inbound.rs:680-700`) so `TelegramChannelManager::flush_outbox` claims one row at a time right before sending (matching Slack `manager_outbox.rs:114-129`), leaving unsent replies `pending` (retryable) rather than `ambiguous` if the worker stops or loses its lease mid-batch.
2. Fix P2 7-day finished outbox retention in Discord (`discord/outbox_store.rs`) and Telegram (`telegram/config_store_outbox.rs`) matching Slack (`slack/outbox.rs`), keeping the 7-day window (since pruning removes idempotency keys) and deleting in small bounded batches across all three platforms.
3. Fix P2 finished-row immutability in Slack (`slack/outbox.rs`) and Telegram (`telegram/config_store_outbox.rs`) matching Discord (`discord/outbox_store.rs:569-583`) so terminal rows (`delivered`, `ambiguous`, `dead_letter`, `failed`) can never be mutated.
4. Extract duplicated outbox fence checks, status-string conversions, stale `in_flight` settling, retry/terminal updates, active-row checks, reply-state folding, and batched 7-day pruning into shared `crates/goat2-host-channels/src/outbox_fence.rs`, and remove test-only `DiscordChannelManager::flush_outbox` from `discord/manager_inbound.rs:593-672` (moving test delivery to `discord/manager_tests.rs`).

## Baseline & Audit Evidence
- Baseline commit: `51d05d16507594844e6505b38eb311d204bf5b93` (`origin/goat2`, 2026-12-29).
- Observed in code audit at `51d05d16`:
  - `crates/goat2-host-channels/src/telegram/manager_inbound.rs:695`: claimed up to `limit` (16 in `unified_runtime_telegram.rs:262`) rows `in_flight` up front before sending row #1. Stopping mid-batch left unsent rows `in_flight` so `mark_stale_in_flight_ambiguous` converted all unsent replies to terminal `ambiguous`.
  - `crates/goat2-host-channels/src/discord/outbox_store.rs:19`: defined `DISCORD_OUTBOX_TERMINAL_RETENTION_MS` (7 days) with no pruning call path.
  - `crates/goat2-host-channels/src/telegram/config_store_outbox.rs`: never pruned finished outbox rows (`TELEGRAM_OUTBOX_TERMINAL_RETENTION_MS` in `telegram/config_store.rs:30` unused).
  - `crates/goat2-host-channels/src/slack/outbox.rs:696-703`: `prune_terminal_locked` used an unbounded `DELETE` instead of small batches.
  - `crates/goat2-host-channels/src/slack/outbox.rs:355-531` and `crates/goat2-host-channels/src/telegram/config_store_outbox.rs:208-383`: `mark_*` (and Telegram `defer_outbox`) did not reject mutations on already-terminal rows (`delivered`, `ambiguous`, `dead_letter`, `failed`).
  - `crates/goat2-host-channels/src/discord/manager_inbound.rs:593-672`: `DiscordChannelManager::flush_outbox` had 0 production callers (production uses `unified_discord_outbox.rs` 1-row `next_due_outbox` + `claim_outbox`); only `discord/manager_tests.rs:214,222` called it.
  - `slack/outbox.rs`, `discord/outbox_store.rs`, and `telegram/config_store_outbox.rs` duplicated fence checks, status string tables, `claim_due`, retry backoff SQL, stale `in_flight` settling, `reply_state` folding, and `has_active_outbox`.

## Decisions
- **Compile-time `OutboxTables` + `OutboxStoreSpec` in `crates/goat2-host-channels/src/outbox_fence.rs`:** Static `&'static str` descriptors (`SLACK_OUTBOX`, `DISCORD_OUTBOX`, `TELEGRAM_OUTBOX`) and a small `OutboxStoreSpec` trait centralize transactional fencing, immutability checks, claiming, delivered/retryable/terminal updates, stale settling, active-row queries, and reply-state folding while keeping platform row schemas, enqueue SQL, delivery logic, error enums, and secret redactors per channel.
- **Batched 7-day retention pruning (`OUTBOX_TERMINAL_PRUNE_BATCH_LIMIT = 512`):** Preserves the 7-day idempotency window and deletes via `WHERE rowid IN (SELECT rowid FROM <table> WHERE status IN (...) AND updated_at_ms <= ?1 LIMIT ?2)`. Following C4 review R1 P2 #1 (which proved SQLite `total_changes()` boundaries could be skipped when interleaved unrelated writes crossed 128), Discord and Telegram now use dedicated per-platform `AtomicU64` outbox write counters (`DISCORD_OUTBOX_WRITES_SINCE_PRUNE`, `TELEGRAM_OUTBOX_WRITES_SINCE_PRUNE`) independent of dedup/conversation/offset writes and batch deletes, without touching `discord/config_store.rs` or `telegram/config_store.rs` (outside Lane D2 write scope).
- **Fresh clock per claim/send on Telegram (`flush_outbox_with_clock`):** Following C4 review R1 P2 #2, added `TelegramChannelManager::flush_outbox_with_clock` querying a fresh clock before each claim and after each HTTP send (matching Slack `manager_outbox.rs`), with `flush_outbox` delegating to it to preserve compatibility with `unified_runtime_telegram.rs` (outside write scope).
- **Finished-row immutability:** `SlackOutboxLedger` adds `OutboxError::OutboxTerminal { outbox_id, status }` matching `DiscordStoreError::OutboxTerminal`. `TelegramConfigStore` maps terminal mutation rejection to `TelegramConfigStoreError::InvalidInput("outbox entry ... is in terminal status ...")` (keeping `telegram/config_store.rs` untouched).
- **Platform C4 invariants preserved:** `ambiguous` is never retried; errors are redacted by platform redactors before persistence; Slack permanent errors write `failed` while Discord/Telegram write `dead_letter`; Telegram `defer_outbox` refunds attempts (`MAX(attempts - 1, 0)`) and rejects finished rows.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/channel-outbox-fence-and-p1-fixes` | Lane D2 | `crates/goat2-host-channels` outbox fence & P1/P2 fixes | `1c2e8d71` (R1 approved) -> R1 P2 fix commit (2026-12-29) |

## Verification Proofs
- `scripts/disk-preflight.sh` (at `51d05d16`): 228 GB free on sandbox VM (`dev-machine-check` noted no `kache` / `libssl-dev`; `goat2-host-channels` builds with rustls).
- Red-first proof (before fix in `telegram/manager_inbound.rs`): `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-channels --lib telegram::tests_http::flush_outbox_claims_one_row_at_a_time_so_mid_batch_stop_keeps_remaining_pending` -> FAILED as expected (`left: 4, right: 1` — all 4 rows marked `ambiguous` instead of 1).
- Cross-model C4 review R1 (Codex `anthropic/claude-opus-5-6` high, on `1c2e8d71`): **`APPROVE`**, 0 P0 / 0 P1, 2 P2 findings — both P2 findings fixed before PR and re-verified below.
- Post-R1-fix verification (observed on final tip):
  - `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-channels` -> PASS (`578 passed; 0 failed`).
  - `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4 cargo clippy --locked --all-targets -p goat2-host-channels -- -D warnings` -> PASS (`0` warnings).
  - `cargo fmt --all -- --check` -> PASS.
  - `python3 scripts/check-layers.py --manifests` -> PASS (`80 crates, 0 without a layer, 0 layer violations`).
  - `pnpm check:ratchets` -> PASS (`0` failures; 5 ratchets improved below ceiling).
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS (`0 finding(s)`).
  - `0 .dSYM` bundles in `target/debug/deps/`; `0` lines touched in `crates/goat2-host-core/src`.
  - Replacement check (`rg`): `0` remaining duplicate local copies of `check_and_advance_fence`, `check_row_fence`, `ensure_mutable_outbox`, status string tables, `prune_terminal_locked`, stale-row text, or test-only `DiscordChannelManager::flush_outbox`.
  - All modified/new prod `.rs` files <= 1,000 lines (`lib.rs`: 37, `outbox_fence.rs`: 852 total, `slack/outbox.rs`: 624, `discord/outbox_store.rs`: 533, `discord/manager_inbound.rs`: 785, `telegram/config_store_outbox.rs`: 457, `telegram/manager_inbound.rs`: 851).
- NOT RUN: full workspace `cargo test --workspace` (scoped to changed crate `goat2-host-channels`); GOAT 1 source parity (GOAT 1 repo not checked out in this worktree).

## Open Gaps
- Follow-up (outside Lane D2 write scope):
  1. Wire `unified_runtime_telegram.rs:262` to call `flush_outbox_with_clock(..., now_ms)` so production BYOB Telegram batches refresh timestamps per row.
  2. Add `(status, updated_at_ms)` indexes (`idx_discord_outbox_terminal_updated`, `idx_telegram_outbox_terminal_updated`) in `discord/config_store.rs` (Lane E2) and `telegram/config_store.rs`, plus per-store atomic counters or 15-minute periodic prune timers if desired.
  3. Wire `discord/manager_tests.rs::outbox_never_auto_retries_ambiguous_after_5xx` directly to `unified_discord_outbox::flush_byob_discord` when unified runtime test fixtures are shared.
