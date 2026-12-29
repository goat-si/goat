# 2026-12-29 — Wave 2 Batch 1: TS Pen Watchdogs/Write Deadline & Rust Wake/DialMemory/Push/Pathrace Fixes

- **Base**: `origin/goat2` @ `fc119ed77b1dd2e1319e658d8effe1eac89f81db`
- **Scope**:
  - `packages/pen-protocol/src/client/{relayClient,tunnelClient,penFetch}.ts` (+ tests)
  - `crates/goat2-pen-node/src/{wiring/mod.rs,wiring/dial.rs,wiring/wake.rs,sessions/lane.rs}` (+ tests)
  - `crates/goat2-pen-net/src/pathrace/runtime.rs` (+ tests)
- **Strict exclusions**: `crates/goat2-host-core/src` (+0L); no edits to permanent HTTP 404/410 backoff or Hub RwLock from `#7847`.

## Root Causes & Fixes

### 1. [P0 #1] TS Pen Silence/Pong Watchdog & Write Deadline
- **`packages/pen-protocol/src/client/relayClient.ts` & `tunnelClient.ts`**: Neither client armed an inbound silence watchdog after `#onOpen()`, leaving half-open WebSockets alive forever while sending pings into a blackhole. Added `silenceMs: 60_000` (`2 * pingMs`, matching Rust `PING_INTERVAL * SILENCE_FACTOR`) to `RELAY_LIMITS` and `TUNNEL_LIMITS`, tracked `#lastHeard` (reset only on `"pong"` or valid inbound binary/tunnel frames, clamped against backward clock jumps), closed with `4408` on silence expiry (propagating `4408` to waiters/observers and active tunnel streams), and cancelled `#watchdogTimer` in `#finish()`.
- **`packages/pen-protocol/src/client/penFetch.ts`**: `PenFetcher.#run()` only armed `deadline` *after* `stream.write(prepared.head)` and all body pieces finished, so a stalled write (peer withholding stream credit) permanently wedged `#busy` and the request queue. Added `FETCH_LIMITS.writeMs: 30_000` and armed `deadline` (`http1/write-timeout`, `closeCode: 4408`) before the request head and each 1 MiB body piece so stalled writes close `4408` and release the queue.

### 2. [P1 #7] Rust `wakes()`, `DialMemory`, `push_loop`, and `pathrace/runtime.rs`
- **Wake wiring (`crates/goat2-pen-node/src/wiring/wake.rs`, `wiring/mod.rs`)**: Subscribed to `links.wakes()` in `Connect::install` and spawned `wake::wake_loop` alongside `push_loop`, resetting `sessions.offline_memory()`, forgetting `sessions.winners()` and `sessions.dial_memory()`, and acquiring `direct.op` to call `direct.kick_addrs(core, &run)` when active (matching Go `pen/internal/daemon/wake.go:31-43`).
- **`DialMemory` persistence & dial cancellation (`crates/goat2-pen-node/src/sessions/lane.rs`, `wiring/dial.rs`, `wiring/mod.rs`)**: `Sessions` and `CliOpener` previously constructed a throwaway `DialMemory::new()` inside `Race::new()` on every dial. Added shared `DialMemory` fields on `Sessions` (with `Sessions::dial_memory()`, `network_fingerprint = core.direct().get().state`, cleared on `Event::LinkChanged`/lagged, wake, and `forget_relay_winner`) and `CliOpener`. Added `CancelOnDrop` guards to `Dialer::open_mesh` and `Dialer::open_join`.
- **Bounded `push_loop` waves (`crates/goat2-pen-node/src/wiring/mod.rs`)**: Replaced unbounded `JoinSet::spawn` per trigger with single-flight execution (`pushes.is_empty()`) plus a coalescing `dirty` flag so rapid uplink/addrs bursts run at most 1 active wave + 1 follow-up wave.
- **Pathrace runtime races/stalls (`crates/goat2-pen-net/src/pathrace/runtime.rs`)**:
  - `PathKind::Fallback` without caller relays now waits at most `head` (0 ms after a relay win) instead of stalling indefinitely behind hanging direct candidates.
  - Added missing `dctx.is_cancelled()` guard after direct head-start wait and pre-dial `shared.is_decided()` / `ctx.is_cancelled()` checks with `biased;` dial select.
  - Bounded `start(c.clone())` by `dctx.cancelled()` so silent handshakes terminate at `race.timeout` instead of hanging forever.
  - Guarded `OfflineMemory` / `DialMemory` failure updates with `!caller.is_cancelled()` (covering dropped races as well as explicit `owner` cancellation) and cleared `winner_link.0` after async abort/close.

## Independent Code C-Gate Review
- Round 1 (`gemini-4-neon`, `thought_level: high`, `runtimeMode: full-access`): **PASS** (0 P0, 0 P1).
- Applied all P2/P3 polish suggestions: deterministic multi-thread test synchronization in `wiring_wake_push_dial.rs` and `net_pathrace.rs`, `biased;` shutdown preference in `wake.rs`, and clearing `winner_link.0` after `.await` in `runtime.rs`.

## Verification
- **RED -> GREEN**: All 10 new regression tests across `relayClient.test.ts`, `tunnelClient.test.ts`, `penFetch.test.ts`, `net_pathrace.rs`, and `wiring_wake_push_dial.rs` failed before the fixes and passed after.
- `pnpm --dir packages/pen-protocol test`: 19/19 files, 496/496 passed.
- `pnpm --dir packages/pen-protocol typecheck`: exit 0.
- `cargo test -p goat2-pen-net --lib --test net_pathrace --test net_standby --test dial_memory`: 49 + 16 + 8 + 3 = 76 passed, 0 failed.
- `cargo test -p goat2-pen-node --lib --test wiring_wake_push_dial --test wiring_lifecycle --test p2d_standby_offline`: all passed, 0 failed.
- `cargo clippy -p goat2-pen-net -p goat2-pen-node --all-targets -- -D warnings`: 0 warnings, exit 0.
- `cargo fmt --check`: exit 0.
- `pnpm check:parity`: 0 findings.
- `pnpm check:ratchets`: all PASS.
- `node scripts/check-discipline.ts fc119ed77b1 HEAD`: 0 findings.
- `NOT RUN:` full `cargo test --workspace` and mobile/UI screenshot checks (no UI files changed).
