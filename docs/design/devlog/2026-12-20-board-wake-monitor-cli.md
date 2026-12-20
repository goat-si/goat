# 2026-12-20 — Board Owner Wake Doorbell, 0-Token Stall Monitor & CLI Board Surface

- **Branch:** `goat2_board_wake_monitor_cli`
- **Base SHA:** `1eaad81225` (`origin/goat2`)
- **Work Class:** C3/C4 (shared contracts, host wake/watchdog policy, WS RPC, CLI surface)
- **Coordination Board:** `brd_thr_f034191f9e034020b7f7ac92ae891e4c` (alias `board-wake-cli`)
- **PR #6821 Rebase Seam (`goat2_board_child_steer_f034` @ `40fa95c8169`):**
  PR #6821 edits `crates/goat2-board/src/state.rs` (`EventIndex.direct_owner_update`), `crates/goat2-board/src/store/ops.rs` (`delivery_priority`), `crates/goat2-board/src/wake.rs` (`BoardWake::delivery_text`), `crates/goat2-host-core/src/core/actor/board_wake.rs` (`creation_source`), and `crates/goat2-host-core/src/mcp/remote_dispatch/board_rpc.rs`.
  To minimize conflict surface, new stall detection and watchdog tracker code lives in dedicated modules (`crates/goat2-board/src/monitor.rs`, `crates/goat2-host-ports/src/board/monitor.rs`) and `crates/goat2-host-cli/src/cli/{args,domains}/board*.rs`. Rebase touchpoints with PR #6821 are strictly limited to `wake.rs` (`BoardEffectiveWakePolicy` / `BoardWake`) and `board_wake.rs` (starting the monitor task).

## Confirmed Root Cause

1. In `crates/goat2-board/src/wake.rs:60-89`, `BoardEffectiveWakePolicy::for_new_board` defaults to `BoardOnly`, where `wakes_owner()` returned `true` **only** for `BoardEventKind::Emergency`, and `crates/goat2-board/src/store/handle.rs:525-535` demoted any owner delivery where `!queues_addressed_owner(event)` (i.e. not `fast_path`) to `BoardDeliveryState::Posted`.
2. As a result, `Blocked`, `urgent: true`, explicitly owner-addressed `Ask`/`Done`, and unaddressed worker completions (`to: []`) never woke an idle owner unless it was parked in `board.wait`.
3. When workers finished or went idle without replying to an addressed ask/instruction, nothing detected global quiescence/stall or woke the single member able to unstick the board, causing multi-hour silent stalls.

## 4-Layer Vertical Wiring Plan

### Layer 1: Pure Logic (`crates/goat2-board`)
1. **Owner Wake Doorbell & Settled-Work Wake (`wake.rs`, `store/handle.rs`, `store/ops.rs`)**:
   - Keep `BoardOnly` silent for routine `progress`/`answer`/`instruction`/`decision_ref` noise (non-urgent) and keep `fast_path` unchanged so non-urgent wakes use `InputMode::Followup` (never interrupting a working owner).
   - Update `BoardEffectiveWakePolicy::wakes_owner` for `BoardOnly` to wake the owner on:
     - `Emergency`, `Blocked`, `event.urgent`, or explicit direct owner-addressed (`event.to.contains(owner)`) `Ask` / `Done`.
   - In `BoardHandle::apply_event`, fix `quiet_owner` so any event waking the owner (or settling all active non-owner members to `done` on a non-owner `Done` post) queues a delivery (`BoardDeliveryState::Queued`) instead of demoting to `Posted`.
   - Keep `wake_joins` deduplication and ID-only notice boundaries intact (`[board wake] Board <board_id> ...`).
   - Add `BoardWake::stall_alert` and `BoardWake::operator_wake` constructors matching the `wake_joins` prefix and ID/seq-only boundary.
2. **Deterministic 0-Token Stall Monitor (`monitor.rs`, `store/handle.rs`, `store/file.rs`)**:
   - Pure `diagnose_stall(&StallSnapshot) -> BoardStallDiagnosis` covering:
     - (a) `unaddressed_result`: unaddressed `done`/`blocked`/`ask` posted after owner `last_read_seq`
     - (b) `owner_unread_actionable`: owner idle with unread `emergency`/`blocked`/`urgent`/owner-addressed `ask`/`done`/`instruction`
     - (c) `unanswered_addressed`: active idle non-done member addressed in `instruction`/`ask` with `last_post_seq < event.seq`
     - (d) `mutual_wait_deadlock`: all active members idle/waiting with parked waiters or pending plan outcomes
   - Pure `BoardStallTracker` implementing (e):
     - Cap at 3 alerts per unchanged stall signature
     - Auto-dormant after inactivity (`dormant_after_ms`) or after 3 alerts on the same signature
     - Auto-resume on any new board post (`high_water` advance)
     - Emits at most one targeted `#seq`-citing wake to the single member who can unstick the board.
   - `FileBoardStore::stall_snapshot` & `FileBoardStore::resolve_member_ref` helpers.

### Layer 2: Contracts (`crates/goat2-contracts`, `packages/contracts-rs`)
- Add `BoardStallClass`, `BoardStallStatus`, `BoardStatusMember`, `BoardStatusResult`, `BoardWakeInput`, `BoardWakeResult` in `crates/goat2-contracts/src/board_ws.rs`.
- Add `BoardWsAction::Status { board_id }` (read-only) and `BoardWsAction::Wake { input: BoardWakeInput }` (mutation).
- Add matching `BoardWsActionResult::Status` and `BoardWsActionResult::Wake`.
- Add codegen exports, JSON fixtures, and run `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`.

### Layer 3: Host Runtime, WS RPC & CLI (`crates/goat2-host-ports`, `crates/goat2-host-core`, `crates/goat2-host-ws`, `crates/goat2-host-cli`)
- Store `BoardStallTracker` inside `HostBoardRuntime` (`crates/goat2-host-ports/src/board/runtime.rs`) to avoid adding fields to `HostInner` (respects `host-core-inner-fields` and `host-core-src-lines` ratchets).
- Wire host watchdog task in `crates/goat2-host-core/src/core/actor/board_wake.rs` (zero LLM tokens; respects Stop holds, UsageLimit holds, and `wake_joins`; wakes on board posts and periodic interval).
- Add `WsHost::board_status` and `WsHost::board_wake`, implement in `crates/goat2-host-core` and wire in `crates/goat2-host-ws/src/ws/board_actions.rs` + mixed-version v1 refusal in `crates/goat2-host-ws/src/ws/remote_board.rs`.
- Add CLI commands in `crates/goat2-host-cli` (`goat2 board status|watch|wake <board-id> [--machine <node_id>] [--json] [--member <id>] [--urgent] [--after-seq <n>] [--timeout <secs>]`).

### Layer 4: Defaults, MCP Catalog & Dogfooding (`crates/goat2-host-mcp-catalog`)
- Update `crates/goat2-host-mcp-catalog/src/catalog/board.json` guides (`board.post`, `board.read`, `board.members`) to document owner wake doorbells, settled-work quiescence, host stall monitor, and CLI `board status|watch|wake`.
- Verify `node scripts/mcp-catalog-codegen.ts --check` and `pnpm check:ratchets`.

## Pre-Build Audit (Phase A) Notes
- Checked `scripts/ratchets.json`:
  - `host-core-inner-fields` max 50 -> keep stall tracker in `HostBoardRuntime` (`goat2-host-ports`), 0 new fields in `Inner`.
  - `host-core-src-lines` max 91495 -> put pure monitor logic in `goat2-board` and status/snapshot helpers in `goat2-host-ports`.
  - `rust-production-unwrap-expect` max 1943 -> zero `.unwrap()` / `.expect(` in production code.
  - `rust-file-lines-over-1000` max 134 -> keep every edited/created file < 1000 lines.
- Checked mixed-version peer safety: `remote_board.rs` `compat_v1_frame` must refuse `BoardWsAction::Status` and `BoardWsAction::Wake` against pre-v2 peers (they use `deny_unknown_fields`).
- Checked phone policy: `BoardWsAction::is_mutation()` returns `false` for `Status` (`orchestration:read`) and `true` for `Wake` (`orchestration:operate`).
- Checked existing `BoardOnly` tests: `store_wakes.rs`, `validate_tests.rs`, `board_actor_wake.rs` had assertions encoding the old starvation behavior (`BoardOnly` ignoring `Ask`/`Blocked`/all-workers-done); those assertions will be updated alongside red-first regression tests verifying both non-interruption of routine `progress` and owner wake on doorbells/quiescence.

## Verification Log

### Red -> Green Proof
- Red (before Pillar 1 fix): `cargo test --locked -p goat2-board --test store_wakes board_only_owner_wakes_on_` failed with 2/2 failures (`blocked must wake owner: left 0 right 1`, `quiescence after last worker done must wake owner: left 0 right 1`).
- Green (after Pillar 1-3 + C-Gate Round 1 fixes, fresh runs on final tree):
  - `cargo test --locked -p goat2-board --lib`: **22 passed, 0 failed** (covers stall classes a–e, active-working cap preservation across turns, held-worker false-positive suppression, dormancy/resume, wake policy table)
  - `cargo test --locked -p goat2-board --test store_wakes`: **9 passed, 0 failed**
  - `cargo test --locked -p goat2-host-cli --lib`: **127 passed, 0 failed** (covers `board status|watch|wake` parsing, WS contract roundtrips, burst-update single-flight non-blocking status refresh)
  - `cargo test --locked -p goat2-host-ws --lib ws::remote_board::tests`: **2 passed, 0 failed** (covers pre-v2 peer refusal of `Status`/`Wake`)
  - `cargo test --locked -p goat2-host --test board_actor_wake`: **30 passed, 0 failed** (covers 2-child silence + settled-work quiescence wake, host 0-token stall monitor `#seq` alerts with 3-alert cap across active turns & resume on new post, end-to-end `board_status`/`board_wake`)
  - `cargo test --locked -p goat2-host --test board_ws`: **9 passed, 0 failed**
  - `cargo test --locked -p goat2-host --test remote_board`: **11 passed, 0 failed**
  - `cargo test --locked -p goat2-contracts --test board_contract --test generated`: **11 + 7 passed, 0 failed** (plus earlier `roundtrip`: **49 passed, 0 failed** on identical contract types)
  - `cargo clippy --locked -p goat2-contracts -p goat2-board -p goat2-host-ports -p goat2-host-core -p goat2-host-ws -p goat2-host-bot -p goat2-host-cli -p goat2-host --tests -- -D warnings`: **PASS** (0 warnings)
  - `cargo fmt --all --check`: **PASS**
  - `pnpm --filter @goat2/web typecheck` & `pnpm -r typecheck` (all 22 TS workspace packages): **PASS**
  - `pnpm --filter @goat2/web exec vitest run src/host/fakeHost.boards.test.ts`: **2 passed, 0 failed** (covers `FakeBoards` `status` + `wake` handlers)
  - `pnpm check:ratchets`: **PASS** (13,556 files, MCP catalog codegen in sync, unwired seams & perf guards pass)

### Independent C-Gate Review (Neon x Neon)
- **Round 1:** Blocked on 3 P1 findings (P1-1: `evaluate` resetting `alerts_sent` while a woken member runs a turn; P1-2: blocking `fetch_status` inside `watch_loop` dropping concurrent `BoardUpdate`/`Resync` frames; P1-3: Class (d) false positive when an active worker is `held`) + 3 P2 findings (P2-1: remote peer member visibility; P2-2: channel filter on `settled_owner_wake`; P2-3: tombstoned guard in `resolve_wake_target`).
- **Round 2:** All 3 P1, 3 P2, and P3-1 findings fixed with targeted regression tests and re-verified -> **`C-GATE: PASS`**.

### NOT RUN
- `NOT RUN: cargo test --workspace` (scoped to touched crates `goat2-board`, `goat2-contracts`, `goat2-host-cli`, `goat2-host-ws`, `goat2-host`)
- `NOT RUN: multi-machine live Pen 2 CLI smoke` (verified via `goat2-host --test remote_board` + `goat2-host-ws` `compat_v1_frame` + `goat2-host-cli` mock-WS contract tests)
