# Domain 3 P1: Wire `EngineEvent::UsageLimited` -> `usage_limit` card + `snooze_limited_threads` / `auto_resume_limited_threads`

## Goal

1. Add `EngineEvent::UsageLimited` in `crates/goat2-engine-api/src/lib.rs`, produce it from engines (`goat2-engine-codex`, `goat2-engine-claude`, `goat2-engine-sdk` Pi + helper), and wire `goat2-host-core` to open a thread-level `RequestKind::UsageLimit` request (`run_id: None`, `expires_at` = normalized `reset_at`) and withdraw it (`RequestOutcome::Withdrawn`) when the limit clears.
2. Wire `HostSettings.snooze_limited_threads` and `HostSettings.auto_resume_limited_threads` end-to-end across the host actor, `thread_actions` rules/timers, client `cardSnoozed`, and bot `work_ledger` / `watchdog`.

## Baseline

- Base: `origin/goat2` at `a6b732cb14` (includes PR #4613 `48846b5897`).
- Branch: `goat2_domain3_usage_limit_snooze`.
- Class: C3 (crosses `goat2-engine-api`, engine crates, `goat2-host-core`, `packages/goat2-client`, and tests; zero wire schema changes).
- Conflict boundaries honored: zero edits under `crates/goat2-host-checkpoint/**`, `apps/web/src/host/client/*`, `crates/goat2-host-core/src/core/listing.rs`, or `crates/goat2-host-core/src/core/registry/session_pages.rs`.

## Audit Decisions

### A-Gate Plan Audit (3 rounds, `codex/gpt-6.1-terra` xhigh)

1. **Client `cardSnoozed` parity**: Updated `packages/goat2-client/src/cardSnooze.ts` (`openResends` + standalone `usage_limit` keeps snooze unless `openAsks > 0 || openResends > 0`) to match `crates/goat2-host-core/src/thread_actions/rules.rs` `is_snoozed`.
2. **Durable request-to-run association & prefix-crash-safe transitions**:
   - Deterministic run-scoped request ID `usage_limit:<gen>:<run_id>` (session-level: `usage_limit:session:<uuid>`), keeping `run_id: None`.
   - Deterministic retry input ID `retry:<origin_run_id>:<leaf_input_id>` persisted on `QueuedInput.input_id` (survives checkpoints and compaction; strips prior `retry:<prev_run>:` prefixes so repeated resets stay bounded).
   - Auto-resume writes all missing retry `InputAccepted` lines BEFORE appending `RequestResolved(Withdrawn)` so every JSONL crash prefix is recoverable.
   - Reset-time updates write `RequestOpened(new)` BEFORE `RequestResolved(old)` so no crash prefix loses the active `UsageLimit` trigger.
   - `usage_limit_retry_pending()` holds `maybe_start()` whenever any pending input belongs to an open `UsageLimit` request's retry (preventing partial admission or unrelated input arrival from releasing the hold prematurely).
   - `queue_policy::oldest_batch` collects all pending `retry:<origin_run_id>:*` inputs into a single run (even if an unrelated input arrived between partial admissions across a crash).
3. **Settings watch in `thread_actions/timers.rs`**: `wake_loop` subscribes to `inner.settings.watch()` and retains eligible `UsageLimit` entries while `auto_resume_limited_threads` is false (without spinning) so enabling it later immediately resumes due threads.
4. **Bot work ledger `waiting_usage_limit`**: `WorkEntry.waiting_usage_limit` (`#[serde(default)]`) keeps usage-limited bot workers in `WorkState::Running` (`BotWorkState::WaitingReset` with `resumeAt`) across run failure, catch-up, and restart without settling the lane early or firing false stall / silent-death alerts.
5. **Snooze ownership provenance**: Actor tracks `usage_limit_snooze: Option<(String, String)>` (`until`, `snoozed_at`) and clears it on manual `OrganizeOp::Snooze` / `Unsnooze` / `Settle`.
6. **Active-turn recovery only**: Mid-run recovery clears `usage_limited` only on active-turn output signals after other-turn coercion.

### C-Gate Code Review (2 rounds, `codex/xai/grok-4.7`)

- **Round 1 (`BLOCKED`, 1 P1)**: Auto-resume passed `automatic = false` to `accept_with_retry`, causing `on_input_accepted` to clear a longer manual snooze before the narrow `reset_at` snooze clear.
  - **Fix**: Added `automatic: bool` parameter to `accept_with_retry` and `retry_usage_limited_run` (`true` for timer-driven auto-resume, `false` for explicit manual `RetryThread`), added `active_manual_snooze` guard so neither shorter nor longer active manual snoozes are overwritten, and added deterministic regression test `auto_resume_preserves_manual_snooze_while_manual_retry_unsnoozes`.
- **Round 2 (`APPROVED`)**: Confirmed P1 fix, manual snooze preservation, clippy cleanup (`ActiveRun::usage_limit_reset_at` removed, `is_none_or` simplified), and zero conflict-zone edits. Applied Grok's P3 test hardening so `auto_resume_preserves_manual_snooze_while_manual_retry_unsnoozes` applies the manual snooze while `auto_resume_limited_threads` is off before enabling it.

## Verification Proof

- Red-first (`packages/goat2-client`): `pnpm --filter @goat2/client test -- cardSnooze.test.ts` failed before fix (`expected false to be true`); after fix: `31 passed (31)` files / `219 passed (219)` tests, and `pnpm --filter @goat2/web exec vitest run src/host/cardSnooze.test.ts` (`1 passed (1)` / `4 passed (4)`).
- Red-first (`goat2-host-core`): `usage_limit_keeps_snooze_unless_real_asks_or_resends_are_open_and_allows_snooze_and_settle` panicked before fix (`a standalone usage_limit request must not wake its own snooze`); after fix:
  - `cargo test -p goat2-host-core --lib thread_actions::tests`: `37 passed; 0 failed`
  - `cargo test -p goat2-host-core --lib bot::work_ledger_tests`: `76 passed; 0 failed`
  - `cargo test -p goat2-host-core --lib core::queue_policy::tests`: `10 passed; 0 failed`
- Engines:
  - `cargo test -p goat2-engine-claude --lib rate_limit_and_api_retry_emit_usage_limited`: `1 passed; 0 failed`
  - `cargo test -p goat2-engine-sdk --lib usage_limited`: `2 passed; 0 failed`
  - `cargo test -p goat2-engine-codex --test engine usage_limit_failed_turn_emits_usage_limited`: `1 passed; 0 failed`
- Host integration:
  - `cargo test -p goat2-host --test core_behaviour usage_limit`: `7 passed; 0 failed`
  - `cargo test -p goat2-host --test core_behaviour provider_wait`: `10 passed; 0 failed`
- Lint & format:
  - `cargo fmt --all --check`: exit 0
  - `cargo clippy -p goat2-engine-api -p goat2-engine-codex -p goat2-engine-claude -p goat2-engine-sdk -p goat2-host-core --lib -- -D warnings`: exit 0 (0 warnings)
- Ratchets & discipline:
  - `pnpm check:ratchets`: zero new unwired seams from this branch (exit 1 solely on two pre-existing `origin/goat2` `a6b732cb14` orphans in untouched files `apps/web/src/v1/seam/goat2/device/RemoteDeviceView.tsx#remoteDeviceOutdatedMessage` and `deviceLiveViews.ts#resetDeviceLiveViewsForTests`).
  - `node scripts/check-discipline.ts origin/goat2 HEAD`: run on exact committed head (see PR description / report).

## NOT RUN

- `NOT RUN: cargo test --workspace` (ran targeted engine, host-core, and host integration suites covering all modified modules).
- `NOT RUN: macOS / Windows native builds and live UI/Electron smoke test` (Linux workspace only).
