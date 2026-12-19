# Rust Pen Relay Phase 3 Integration (`P3-INT`): `Relay::new` Wiring, Gate `G3` Go-vs-Rust Differential Parity, and `P3-E` Load/Soak Harness

- **Date**: 2026-12-19
- **Lane**: `P3-INT` (`feat/p3-int-relay-g3-load`)
- **Work Class**: `C4` (public wire/HTTP/WebSocket/admin contracts, Ed25519 entitlement & JWT authentication, live revocation enforcement, metering/quota enforcement, CLI `relay serve` production cutover, cross-implementation Go/Rust daemon interop, and high-concurrency stress/backpressure guarantees)
- **Status**: Complete — 0 P0 / 0 P1 verified across 2 independent `gpt-6.3-astra` (high reasoning, default tier) review rounds + fresh full verification on final HEAD

## 1. Prerequisite Baseline & Merge Lineage

This integration branch starts from `origin/goat2` (`P3-B` #6365 already merged) and cleanly merges all four CI-green Phase 3 component branches with **0 merge conflicts**:

| Component | Branch / PR | Exact Parent SHA | Scope |
|---|---|---|---|
| Base (`P3-B` merged) | `origin/goat2` (#6365 + #6407) | `f6d8e5432332f315241bb9f04a1b2e4bf66c7e86` | `tunnel/` (`/v2/tunnel` multiplexing) & workspace baseline |
| `P3-A` Relay Core | `origin/feat/p3-a-relay-core` (PR #6399) | `e99f36021b6448597e85484faa323af51d569688` | `transport/`, `budget/`, `room/`, custom WS framing |
| `P3-C` Policy & Accounting | `origin/feat/p3-c-relay-policy` (PR #6385) | `9434b39f5184ae05efb31f35719bbc1a3e641497` | `policy/`, `accounting/`, sibling rooms, lock-free snapshots |
| `P3-C` Fix-Forward | `origin/feat/p3-c-fix-forward` (PR #6395) | `85ed58c5ae816c043ecc09603225ed0196a05909` | Byte `Content-Type`, snapshot merge fix-forward |
| `P3-D` Serve & Extensions | `origin/feat/p3-d-relay-serve` (PR #6398) | `679d52c8f6885c9b50ea97007a12c2306cc43d86` | `serve/`, `extensions/` (account rooms, push, ACME), `relay serve` CLI behind `RelayFactory`/`Admission`/`MeterState` seam |

> **Rebase note**: Once PRs #6399, #6385, #6395, and #6398 land on `origin/goat2`, replay `f8b027a20..HEAD` cleanly onto updated `origin/goat2`. `pen/**` has **0** changes (Go remains the untouched oracle) and `Cargo.lock` has **0** changes above `P3-D`.

## 2. 4-Layer Vertical Wiring Table (No Unwired Dead Code)

| Layer | Concrete Files & Symbols | Wired To / Consumed By | Verified By |
|---|---|---|---|
| **1. Core (`budget`, `room`, `transport`)** | `crates/goat2-pen-relay/src/budget/outq.rs` (`ITEM_TUNNEL`, `ITEM_MARK`, `offer_tunnel_frame_with`, `set_own`, `track`, `end_session`, `delivered`, `writing_tally`); `src/room/{state,forward,policy_ops,tunnel_host,sock}.rs` (`Room`, `RoomTunnelCtx`, `RoomEnv`, `RoomHost`, `SocketJwt`, `dead_streams` reaping, `pending_over_cap` outside `rm.mu`); `src/transport/{server,dispatch,listen}.rs` (`Relay::new`, `Core`, `Wiring`, `CapAdmission`, `HandlerGuard`, `Close`) | `Core` implements `RoomHost`, `SocketKicks`, `EntitlementGate`, and `AccountRoomHost`; `Relay` implements `RelayService` | 345 `goat2-pen-relay` unit tests + `p3a_*`, `p3b_*`, `p3c_*`, `p3d_*` |
| **2. Contracts & Seams (`lib.rs`, `wiring.rs`, `extensions/mod.rs`)** | `crates/goat2-pen-relay/src/transport/wiring.rs` (`CoreRelayFactory: RelayFactory`, `CoreMeterState: MeterState`, `LogSinkWriter`, `CoreSocketSlot`, `CoreQueueBudget`, `CoreRoomMeter`, `CoreRoomQuota`); `src/extensions/mod.rs` (`Grant::as_entitlement`, `impl Grant for Entitlement`); `src/lib.rs` re-exports (`Relay`, `Wiring`, `CapListener`, `CapAdmission`, `CoreRelayFactory`, `CoreMeterState`) | `serve::server::serve_on` and `goat2-pen-cli` construct real relays exclusively through `CoreRelayFactory` and `CoreMeterState` | `g3_go_parity_full`, `g3_push_parity`, `p3d_relay_serve_diff` |
| **3. Adapters & CLI (`goat2-pen-cli`)** | `crates/goat2-pen-cli/src/verbs/relay/serve.rs` (`relay_core()` returns `&CoreRelayFactory` directly; `run_serve` runs `serve_on` with real `CoreRelayFactory`, `CapAdmission`, `CoreMeterState`, admin listener, SIGTERM drain) | `goat2-pen-rust relay serve` and `goat2-dev-pen-rust relay serve` binaries | `g3_relay_interop` (live child process serving Go & Rust daemons + SIGTERM v2 meter-state interop), `verbs::relay::serve::tests` |
| **4. Cleanup & Removal of Stubs** | Removed temporary `Relay::new` `unwired()` refusals (`transport/server.rs`), unused placeholder `uplink()`/`client()` stubs (`transport/admission.rs`), and CLI `Option<&'static dyn RelayFactory>` exit-2 "not supported" branch (`verbs/relay/serve.rs`); split `room/state.rs` (`room/forward.rs`), `transport/server.rs` (`transport/dispatch.rs`), and `g3_go_parity_full.rs` (`g3_support/mod.rs`, `g3_push_parity.rs`) so every `.rs` file stays <= 973 lines | Zero stubs, zero `todo!()`/`unimplemented!()`, zero production `.unwrap()`/`.expect()`, zero dead-code warnings | `cargo clippy --all-targets -- -D warnings`, `node scripts/check-discipline.ts` (0 findings) |

### Lock-Order & Memory-Bound Invariants Enforced

1. **Strict lock hierarchy**: `rm.mu` → `s.mu` → `meter.lock()` / `quota.lock()`. Never acquire `rm.mu` while holding `s.mu`.
2. **Sibling over-cap kicks outside `rm.mu`**: `RoomState::pending_over_cap` queues any account that hits its metering cap under `rm.mu`; `Room::handle`, timer callbacks, and `Room::close_sock` drain `pending_over_cap` strictly after dropping `rm.mu` and invoke `Core::over_cap_siblings_for`.
3. **OutQueue tally release outside `OutQueue`'s mutex**: `OutQueue::delivered` / `end_session` detach `SessionTally` handles and invoke `finish` strictly outside `OutQueue`'s lock so traffic logging never blocks outbound writes.
4. **Release before traffic tally**: `Core::run_socket` releases socket caps/shares via `Core::release` before calling `Room::finish_client_tally`, preventing slow JSONL sinks from holding socket caps (matching `relayserver.go:773-780`).
5. **Bounded tunnel stream map**: `RoomTunnelCtx` tracks `dead_streams` and `RoomState::reap_dead_streams()` removes closed logical stream entries before releasing `rm.mu`, preventing unbounded memory growth across long-lived tunnels.

## 3. Fail-First (Red → Green) Proofs

1. **CLI `relay serve` cutover**: Before wiring `CoreRelayFactory`, `verbs::relay::serve::tests` asserted exit code 2 ("relay core not wired yet"). Updating `p3int_valid_command_line_starts_real_relay_and_shuts_down_cleanly` to start a real listener and drain cleanly failed until `CoreRelayFactory` was wired into `relay_core()`, then passed cleanly.
2. **Gate G3 parity & interop**:
   - `g3_go_parity_full` runs identical scenario scripts against BOTH Go `goat2-pen relay serve` (built fresh from untouched `pen/`) and Rust `serve_on + CoreRelayFactory`, asserting exact transcript equality (`rust_t == go_t`):
     - `/v2/ws-ticket` (negative 403 without `browserWorkspace`, positive mint, single-use ticket consumption, reuse `4403`, `/v2/tunnel/<nodeId>` subprotocol `pen-v2` echo, multiplexed logical streams).
     - Entitlement enforcement, zero-presence-oracle cross-tenant `4404`, in-band `auth-refresh` capability + `auth:<seq>:<tok>` renewal + `auth-no` rate limit, `/v1/account-room/<acct>` challenge auth, snapshot replay, wrong-account `403`, and live revocation `4403` across uplinks/clients/tunnels/account rooms.
     - Metering over-cap `4430`, sibling room eviction, `?channel=control` exempt control channel, and `/v1/push/*` disabled `404` + `Cache-Control: no-store`.
     - Admin listener `/entitlement/observe`, `/revocations/push`, `/revocations/stream` NDJSON + cursor resume, and `/owner-slot*` claim/transfer/get.
   - `g3_push_parity` exercises live `PUT /v1/push/devices/<id>` (200), `POST /v1/push/notify` (202 + mock provider delivery), and `DELETE /v1/push/devices/<id>` (204) through the wired `Relay`.
   - `g3_relay_interop` runs live `goat2-pen-rust relay serve --plain --enable-v2-tunnel` child processes with all 4 real daemon topologies (`Go-Go`, `Go-Rust`, `Rust-Go`, `Rust-Rust`: invite, join, `ls --json` convergence, `service register` + `service.dial` stream echo, `revoke`), plus admin listener `/healthz` + `DisablePublicAdmin` 404 + `/entitlement/observe` + `SIGTERM` drain saving v2 `--meter-state` loaded cleanly by Go `goat2-pen relay serve`.
3. **P3-E load & soak harness** (`crates/goat2-pen-cli/tests/relay_load.rs`):
   - `p3e_1000_concurrent_rooms_and_sessions_drain_cleanly`: 1,000 uplinks simultaneously online (`rooms() == 1000`, `sockets() == 1000`), 200 concurrent client echo round-trips while all 1,000 rooms remain live, followed by complete drain to `0/0/0/0/0`.
   - `p3e_reconnect_storm_replaces_uplinks_without_deadlock_or_leaks`: 64 rooms × 4 waves of concurrent `4409` duplicate-uplink replacements, forced `drop_uplink`, and racing clients; every room finishes live and passes a post-storm echo before draining to `0`.
   - `p3e_slow_reader_backpressure_and_budget_caps_isolate_healthy_sessions`: tight `max_queued = 512 KiB`, `max_queued_per_source = 256 KiB`, `write_timeout = 2s`; stalled slow client evicted with `4408` + `FRAME_CLOSE` to uplink while healthy session completes 64/64 round-trips under the budget cap (`queued() <= MAX_QUEUED`) and drains to `0`.
   - `p3e_soak_waves_leak_zero_fds_and_zero_relay_state`: 5 waves × 100 rooms × (uplink + client) = 1,000 churned sockets alternating clean and abrupt drops; asserts `/proc/self/fd` count returns to `<= baseline + 4`, all relay counters return to `0`, and `serve_on` shuts down with `Ok(())`.
   - Verified **3/3 consecutive passes** (12/12 test runs) before full-suite verification.

## 4. Verification Proofs (Pre-Review Baseline `9b4fa85f2`)

- `CARGO_BUILD_JOBS=4 cargo test --locked -p goat2-pen-relay -p goat2-pen-cli` (with Go 1.26.11 on `PATH`): **564 passed, 0 failed, 0 ignored** across 37 test binaries (including Gate G3 and P3-E).
- `CARGO_BUILD_JOBS=4 cargo clippy --locked -p goat2-pen-relay -p goat2-pen-cli --all-targets -- -D warnings`: **exit 0, 0 warnings**.
- `cargo fmt --all --check`: **exit 0**.
- `python3 scripts/check-layers.py --manifests`: **`check-layers: ok, 74 crates, 0 without a layer, 0 layer violations`**.
- `cargo metadata --format-version 1 --no-deps --locked | python3 scripts/check-layers.py`: **`check-layers: ok, 74 crates, 0 without a layer, 0 layer violations`**.
- `node scripts/check-discipline.ts`: **`discipline: 0 finding(s)`**.
- `git diff --check`: **exit 0 (clean)**.
- File-size & stub audit: max `.rs` file in `goat2-pen-relay` and `goat2-pen-cli` is `973` lines (`room/state.rs`); **0** `.unwrap()`/`.expect()`/`todo!()`/`unimplemented!()` in production code added by `P3-INT`.

## 5. Independent Review Rounds (`codex` / `gpt-6.3-astra`, high reasoning, default tier)

### Round 1 (`7f29be584`, `thr_2ed2322530cdba91231ac2cce1006052`) — **0 P0, 4 P1, 8 P2, 0 P3**
All 4 P1 and all 8 P2 findings were fixed and covered by targeted regression tests in `bd2e61d2e`:
- **P1 #1 (Live revocation during room publication)**: Added `Sock::pending_kick: AtomicU16` stamped under `s.mu` in `kick_matching_sockets`/`kick_matching_entitlements` when `sock.room` is unset and observed atomically by `Core::publish_room` before admission (`live_kick_between_join_and_publish_room_is_never_missed`).
- **P1 #2 (Concurrent / cancelled `close()`)**: Replaced `close_started: AtomicBool` with a shared `close_wait: Mutex<Option<watch::Receiver<bool>>>` backed by a detached single `run_close()` task so every caller waits for full drain + `traffic.stop` and cancelling one caller cannot abandon shutdown (`concurrent_and_cancelled_close_waits_for_traffic_flush`).
- **P1 #3 (Delayed credential expiry timers under runtime contention)**: `Room::after` now captures `tokio::time::Instant::now() + d` synchronously before `tokio::spawn` and awaits `sleep_until(deadline)` (`room_after_captures_deadline_synchronously_when_armed`).
- **P1 #4 (Stale sibling over-cap snapshot across account rebind)**: `Room::over_cap_for_account` verifies `Arc::ptr_eq(cur, expected)` under `rm.mu` before closing metered sessions (`stale_sibling_over_cap_does_not_evict_rebound_account`).
- **P2 #5–#12**: Added fallible `TrafficWriter` propagating `io::Error` into `Traffic` (`linesDropped:1` + summary retry); registered Unix `SIGINT`/`SIGTERM` synchronously before `serve(...)` with immediate-SIGTERM test; expanded Gate G3 with live client + `/v2/tunnel` revocation (`4403`), 2-node shared-account sibling eviction + unaffected 3rd account (`g3_metering_parity.rs`), and non-empty 700 KiB Rust→Go `--meter-state` enforcement (`g3_relay_interop.rs`); upgraded `relay_load.rs` to a split persistent uplink reader asserting strict `4408` `FRAME_CLOSE` payload and strict reconnect-storm assertions; isolated `/proc/self/fd` soak into its own test binary (`relay_soak.rs`); hardened child-process cleanup guards.

### Round 2 (`bd2e61d2e`, continued `thr_2ed2322530cdba91231ac2cce1006052`) — **0 P0, 0 P1, 4 P2, 2 P3**
Approved (**0 P0 / 0 P1**). All 4 remaining P2 and 2 P3 fix-forward items were also resolved before final verification:
- **P2 #1 (Duplicate kick count across publication)**: `publish_room` preserves `pending_kick` and kick scans skip sockets with `pending_kick != 0`, preventing double-counting between publication and `close_joined`.
- **P2 #2 (Shutdown worker recovery on dropped runtime)**: `Core::close` detects a prematurely dropped watch sender (`Err`) and re-runs `run_close()` on the caller's runtime.
- **P2 #3 (Deterministic timer regression)**: Replaced wall-clock spin loop with Tokio paused-clock `advance` + `after_at(past_deadline)` (0 ms runtime, zero scheduler flake).
- **P2 #4 (Eliminate raw PID reuse on SIGTERM timeout)**: `RelayProc::sigterm_and_wait` retains exclusive ownership of `Child` across `try_wait()` + `Child::kill()` + `wait()`.
- **P3 #5–#6**: Exercised full-store `Policy::revoke_jwt` with `CODE_REVOKED` (`4401`) and duplicate-kick checks; established deterministic `c1`-first then `c2`-pending ordering in the concurrent-close regression.

## 6. Explicit `NOT RUN:` Scope

- `NOT RUN:` `node scripts/check-ratchets.ts` (scratch clone has no `node_modules`/`typescript` installed; Rust file-size <= 1,000 lines and production unwrap/stub invariants were verified directly on `HEAD`).
- `NOT RUN:` Native macOS and Windows builds/tests (host is Linux x86_64; cross-platform `cfg(unix)`/`cfg(windows)` code compiled clean on Linux only; full matrix runs in CI after push).
- `NOT RUN:` Live public Let's Encrypt ACME issuance, live Apple APNs, and live Google FCM network endpoints (covered via local TLS-ALPN-01 ACME mock and recorded mock push provider tests).
- `NOT RUN:` GitHub Actions CI workflows (`cc-07` has `push: false`; delivered via verified `git bundle` for coordinator push and PR creation).
