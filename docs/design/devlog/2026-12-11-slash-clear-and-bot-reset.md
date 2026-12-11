# 2026-12-11 — `/clear` (Session Context Reset), Bot Session Reset & Bot Memory Reset

- **Branch**: `goat/86fa1547`
- **Base**: `origin/goat2` (`0d96d8efc07ba43d4f06c7372514f4e657ce08c2`)
- **Work Class**: C3/C4 (crosses Rust contracts, thread store, pure memory store, host core/ports/ws/peer, `@goat2/client`, `@goat/client-runtime`, Web/Desktop UI, Mobile UI, and all 9 locales)
- **Scope Guard**: Additive edits outside concurrent extraction areas (`crates/goat2-host-core/src/bot/` touched only by a 1-line clear boundary in `brief.rs::tail()`; `crates/goat2-host-core/src/mcp/` untouched).

## 4-Layer Wiring Summary

1. **Contracts & Event-Sourced Thread Store (`crates/goat2-contracts`, `packages/contracts-rs`, `crates/goat2-thread-store`)**
   - Added `SESSION_CLEARED_LINE_VERSION = 4`, `SessionClearReason` (`user_clear`, `bot_session_reset`), `SessionCleared`, `SessionClearedResult`, `BotMemoryResetResult`, `LogEvent::SessionCleared`, `ClientFrame::ClearSession`, `ClientFrame::ResetBotMemory`, `CommandValue::{session_cleared, bot_memory_reset}`, generated TypeScript contracts, and `remoteThreadOps.ts` `clear_session`.
   - `crates/goat2-thread-store`: enforces `v == 4` for `session.cleared`, clears `engine_ref`, `context_usage`, `goal`, and `pending_handoff`, and sets `has_delivered_conversation = Some(false)` on fold while keeping all prior transcript lines durable and visible.

2. **Host Session Clear & Zero-Leak Context Boundaries (`crates/goat2-host-ports`, `crates/goat2-host-core`, `crates/goat2-host-peer`, `crates/goat2-host-ws`)**
   - `crates/goat2-host-core/src/core/actor/clear_session.rs` & `commands/reset_bot_memory.rs`: stops any active/starting turn or live engine session, forgets cached bot session briefs for bot threads, and appends a durable `session.cleared` divider event.
   - Zero pre-`/clear` leak across every fallback/replay path:
     - `crates/goat2-host-ports/src/core/handoff.rs` (extracted from `goat2-host-core` and re-exported): slices strictly after the latest `LogEvent::SessionCleared(_)`.
     - `crates/goat2-host-ports/src/core/fork/history.rs`: stops ancestor traversal at each ancestor's latest `LogEvent::SessionCleared(_)` so grandparent pre-`/clear` messages never leak into child forks.
     - `crates/goat2-host-core/src/core/actor.rs` (`fork_context_input`): returns `Ok(None)` if the target thread already contains a `LogEvent::SessionCleared(_)` event.
     - `crates/goat2-host-core/src/bot/brief.rs` (`tail()`): stops at `LogEvent::SessionCleared(_)`.
   - Auth & Pen 2 parity: `crates/goat2-host-ws/src/ws/phone_policy.rs` (`ClearSession` requires `orchestration:operate` locally and `LocalUiOnly` remotely; `ResetBotMemory` requires `memory:write` locally and `LocalUiOnly` remotely) + `crates/goat2-host-peer` / `remote_settings.rs` forwarding.

3. **Crash-Atomic Bot Memory Reset & Durable Fence (`crates/goat2-memory`, `crates/goat2-host-memory`, `crates/goat2-host-ports`, `crates/goat2-host-core`)**
   - `crates/goat2-memory/src/bot_reset.rs` + `MemoryStore::open`:
     - Preflights conflict directories and legacy unpathed `.history/` logs before mutating anything: wipes unambiguously target-owned 3-segment slugs (`bots__<botId>__<filename>`), refuses before mutating (`MemoryError::InvalidPath`) on any ambiguous potentially target-owned legacy slug (whether colliding with another bot or orphaned), and scrubs `.history/` and `runs.jsonl` strictly by exact recorded logical path `bots/<botId>/...`.
     - Writes a durable pending-reset journal (`.goat/pending-bot-resets/<slug>.pending`) replayed automatically on `MemoryStore::open`.
     - Records durable sync `Delete` ops + LWW tombstones and removes SQLite FTS + semantic vector entries (propagating vector errors) before unlinking files via `atomic_remove`. Never touches `MEMORY.md`, `USER.md`, `TAXONOMY.md`, other bots, or thread transcripts.
   - `crates/goat2-host-ports/src/core/bot_reset_fence.rs`, `memory_withdraw.rs`, `commands/reset_bot_memory.rs`, `actor/{permit.rs, started.rs, session.rs}`, `host_lifecycle.rs`:
     - Serializes concurrent resets per `(data_dir, bot_id)`.
     - Fails closed if `send_fence_pause()` times out; persists `begin_reset` (`in_progress = true`, bumped `reset_epoch`, all pre-wipe `engine_ref`s) before deleting any memory; captures `(bot_id, current_epoch)` on start under `send_fence_read()` and verifies on admission in `started.rs`; runs bounded synchronous `withdraw_memory` and unconditionally stops live sessions (propagating errors); clears `in_progress` bound to `expected_epoch`.
     - `Host::start` invokes `recover_in_progress_bot_resets` after `load_bots` and before `resume_queued_runs` / `startup.open()` so crashes at any reset phase finish automatically on restart.

4. **Client Core, Web/Desktop UI, Mobile UI & 9-Language i18n (`$dev-design`)**
   - `@goat2/client`: `isStandaloneClearCommand` (`composer-trigger`), `GOAT2_SESSION_METHODS.clearSession`, `GOAT2_MEMORY_METHODS.resetBotMemory`, `deriveThread.ts` `session.cleared`.
   - `@goat/client-runtime`: projects `session.cleared` into deterministic `system_notice` entries (`session_cleared:<reason>:<seq>`) in both regular thread and bot chat timelines.
   - Web/Desktop (`apps/web`): `/clear` slash command + standalone submit in `ThreadColumn.tsx` and `BotChat.tsx`; neutral hairline `SessionClearedDivider.tsx`; `"Clear session"` in thread action menu; `"Reset session"` and `"Reset bot memory"` + explicit `ResetBotMemoryDialog.tsx` (`Will be wiped` vs `Stays intact`, destructive accent strictly on confirmed wipe button) in `BotInspector.tsx`, Bot Settings `MemoryCard`, and Settings > Memory (`MemorySettingsDialogs.tsx` / `MemoryFileView.tsx`); FakeHost parity; all 9 locales updated.
   - Mobile (`apps/mobile`): `/clear` slash command + standalone submit in `ThreadComposer.tsx` & `GoatBotComposer.tsx`; native `SessionClearedDividerRow.tsx`; `"Reset session"` and destructive `"Reset bot memory"` (with confirmation alert) in `GoatBotComposerMenu.tsx`, `SettingsGoatBotRouteScreen.tsx`, and `MemoryV2Screen.tsx` (both Configure and Selected bot file actions); all 9 mobile translation catalogs updated.

## Independent Review Log (Codex `gpt-6.1-terra`, `high`)

- **R1 (`REQUEST_CHANGES`, 4 P1 + 1 P3)**: Unlink-before-tombstone & ignored vector errors (`bot_reset.rs`), live-only withdrawal missing stopped/restarted `engine_ref`s, ancestor `/clear` leak in `fork/history.rs`, ambiguous slug prefix & shared frontmatter-id history scrubbing, and test fixture string hygiene. All fixed.
- **R2 (`REQUEST_CHANGES`, 4 P1)**: Fence persisted after deletion without `send_fence_pause` sync, `routines__` slug collision with `alpha__routines`, synchronous withdrawal error/timeout stop handling, and crash-atomic memory reset journal. All fixed.
- **R3 (`REQUEST_CHANGES`, 3 P1)**: `send_fence_pause()` `None` timeout unchecked & captured `bot_reset_epoch` check on admission, host-level startup recovery for `in_progress` fence, bijective 3-segment conflict slug guard, and `Result` propagation on `ForceWithdrawMemory`. All fixed.
- **R4 (`REQUEST_CHANGES`, 2 P1)**: Applied bijective guard to legacy `.history/` without `path`, added per-bot end-to-end reset lock + epoch-bound `finish_reset(expected_epoch)`. Fixed.
- **R5–R7 (`REQUEST_CHANGES`, 1 P1)**: Refined preflight so any potentially target-owned conflict directory or unpathed legacy `.history/` log (`owned_exact_slugs` OR `bots__<botId>__` prefix, regardless of `other_bot_slugs`) refuses before writing the journal or mutating when ambiguous, eliminating silent target-bot conflict retention.
- **R8 (`PASS`, 0 P0/P1)**: Verified prefix preflight and refusal before journal write.

## Verification Receipts

- `scripts/disk-preflight.sh`: PASS (`620 GB free`, `kache 2.4.0`)
- `cargo fmt --check`: PASS
- `cargo clippy -p goat2-contracts -p goat2-thread-store -p goat2-memory -p goat2-host-memory -p goat2-host-ports -p goat2-host-peer -p goat2-host-core -p goat2-host-ws -p goat2-parity --all-targets -- -D warnings`: PASS (0 warnings)
- `cargo check -p goat2-host --all-targets`: PASS
- `RUST_TEST_THREADS=4 cargo test -p goat2-contracts --test generated --test roundtrip --test frozen_v1`: PASS (55/55)
- `RUST_TEST_THREADS=4 cargo test -p goat2-thread-store --lib`: PASS (72/72)
- `RUST_TEST_THREADS=4 cargo test -p goat2-memory bot_reset`: PASS (4/4)
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-ports bot_reset_fence && RUST_TEST_THREADS=4 cargo test -p goat2-host-ports handoff`: PASS
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-core clear_session_tests`: PASS (6/6: provider session rotation + zero pre-clear handoff leak, bot session reset preserving memory/config, 3-level fork ancestor clear boundary, live memory wipe + withdrawal, stopped session invalidation across host restart, host startup crash recovery)
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-ws ws::phone`: PASS (27/27)
- `pnpm --filter @goat/client-runtime exec vp test run src/goat2/sessionClearProjection.test.ts`: PASS (1/1)
- `pnpm --filter @goat2/web exec vitest run src/v1/seam/goat2/timeline/sessionClear.test.ts src/v1/seam/goat2/timeline/timelineWorkEntryRowAdaptation.test.ts`: PASS (5/5)
- `pnpm --filter @goat2/web exec playwright test e2e/session-clear-bot-reset.spec.ts`: PASS (2/2 — Dark & Light rendered and inspected)
- `pnpm --filter @goat/mobile exec vp test run --project unit src/i18n/catalogs.test.ts src/colorClassCoverage.test.ts src/reactCompilerCoverage.test.ts src/features/goat-bot/goatBotComposerTriggers.clear.test.ts && pnpm --filter @goat/mobile exec vp test run --project react --project unit use-composer-command-menu Goat2Memory`: PASS (`catalogs` 8/8, `colorClassCoverage` 7/7, `reactCompilerCoverage` 1787/1787 with **0 bailouts**, `goatBotComposerTriggers.clear` 2/2, `Goat2Memory` 7/7, `use-composer-command-menu` 30/30)
- `pnpm -r typecheck`: PASS
- `pnpm check:ratchets`: PASS (`host-core-src-lines: 151705/152090`, `react-compiler-bailouts: 0/0`, `web-v1-inward-imports: 0/0`, `file-lines-over-1000: 0/0`)
- `pnpm check:parity`: PASS (0 findings)
- `pnpm check:i18n`: PASS (9 languages, 0 missing keys, 0 new hardcoded strings)
- `python3 scripts/v1-lift.py --check`: PASS (`0 problems`)
- Mobile iOS Simulator (`GOAT Dev iPhone`, Release Hermes `GOAT2Dev.app`, `codesign --verify --deep --strict`): PASS — paired over real Pen 2 (`scripts/mobile-paired-e2e.ts --platform ios --device "GOAT Dev iPhone" --open-bot`) against branch-built `goat2-host`, drove via GOAT Phone Use (`screen.phone()`): verified `/clear` autocomplete, executed `/clear` showing `Bot session reset` divider while preserving seeded history, opened `+` menu (`Reset session` + destructive `Reset bot memory`), confirmed `Reset GOAT's memory?` alert and verified live host deleted `bots/goat/MEMORY.md` on disk with `0` React JS errors (`com.facebook.react.log`). Shut down simulators and cleaned build scratch.
- `NOT RUN:` Full `cargo test --workspace` (skipped on owner MacBook Pro per `AGENTS.md`), Android emulator (`goat-dev`) UI pass, and cross-platform full CI (left for coordinator tip dispatch per `AGENTS.md`).
