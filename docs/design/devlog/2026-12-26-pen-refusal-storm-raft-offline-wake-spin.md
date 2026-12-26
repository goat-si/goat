# 2026-12-26 — Pen Hello Refusal Storm, Raft Offline Redials, Rust Pen `OfflineMemory`, and Wake Catch-Up Spin

- **Base SHA:** `926720eed402656c7d2b2159bf1ed4d26de2f2a9` (`goat2`)
- **Work class:** C3 (`$cxc-loop`: Plan -> Audit -> Build -> Check -> Done)
- **Audit items addressed:**
  1. **Audit #9 P0-1 (`pen_links` hello refusal storm):**
     - `crates/goat2-host-mesh/src/pen_links.rs`, `crates/goat2-host-mesh/src/pen_links/bindings.rs`, `crates/goat2-host-mesh/src/pen_links/tasks.rs`, `crates/goat2-host-mesh/src/pen_links_tests.rs`.
     - Added exponential backoff up to 1 h (`REFUSED_RETRY_MAX`, `refused_retry_delay`) for permanent/conflict binding refusals (`device id is already bound`, `Refusal::Invalid`), waking immediately via `bindings.watch_changes()` only on relevant binding changes (ignoring unrelated bindings).
     - Emits `WARN` and calls `notify_change()` on **state transitions only** (identical retries log at `DEBUG` and do not re-notify).
     - Holds `Weak<PenLinks>` across long pinned sleeps; snapshots `bindings_rx.borrow_and_update()` and binding holders atomically inside `reconcile_lock` before `decide_with_change`.
  2. **Audit #6 P1-3 (`PeerDirectory` / `PenRaftDialer` offline peer fast-fail):**
     - `crates/goat2-host-mesh/src/control_plane/transport.rs`, `crates/goat2-host-mesh/src/control_plane/handle/stream.rs`, `crates/goat2-host-mesh/src/control_plane/tests.rs`, `crates/goat2-host-mesh/src/control_plane/transport_tests.rs`.
     - Added `OFFLINE_PROBE_INTERVAL` (15 s), `DialTarget::{NoRoute, OfflineFastFail, Ready}`, and `PeerDirectory::resolve_dial_target`. Allows one cold-start / bounded recovery probe per 15 s (preventing Learner, cold-start, `add_learner`, and direct-only LAN blackholes) while fast-failing intermediate dials without touching Pen.
     - `PenRaftDialer::dial` returns a non-`LocalRefusal` `io::ErrorKind::NotConnected` on `DialTarget::OfflineFastFail` so `Gate::dial` records `state.failed` and paces retries, while keeping `LocalRefusal` for `DialTarget::NoRoute`.
     - Clears the per-peer offline probe gate immediately on `came_online` in `sync_snapshot_members` and on verified inbound Raft streams (`mark_member_online` in `handle/stream.rs`).
  3. **Audit #4 P0-1 Addendum (silent Raft Voter backoff + Rust Pen `OfflineMemory` Go #7079 port):**
     - `crates/goat2-control/src/wire/gate.rs`, `crates/goat2-control/src/wire/gate_tests.rs`, `crates/goat2-control/tests/offline_peers.rs`: exponential backoff for silent voters past `leaderless_ms` capped at `VOTER_WAIT = 15 s`, resetting immediately on `retry_now` / `set_peers` / new term / unpaced urgent RPCs.
     - `crates/goat2-pen-net/src/pathrace/{mod.rs, offline_memory.rs, runtime.rs}` and `crates/goat2-pen-node/src/{runtime/hub.rs, runtime/core.rs, services/opener.rs, services/dial.rs, wiring/dial.rs, sessions/lane.rs, sessions/accept.rs}` + `crates/goat2-pen-node/tests/p2e_dial.rs`: faithful port of Go Pen #7079 `OfflineMemory` (`Mode::Any` service dials only — never `Mode::Primary` or `Mode::Direct`; 2 consecutive `4404`s -> 5 s..30 s backoff, 1 s cap for `goat2-raft`; direct candidates always dialed; absent relays skip head-start/primary/fallback waits; `Seen.sightings` guard for `mark_seen_offline_if_unchanged`; reset on `Event::ViewChanged | Event::LinkChanged`, basis change, inbound session, or admitted outbound dial).
  4. **Audit #6 P1-4 (wake catch-up spin & `completion_seq` quarantine):**
     - `crates/goat2-host-core/src/mcp/remote_dispatch/completion.rs`, `crates/goat2-host-core/src/mcp/completion_gate.rs`.
     - Classifies local wake outcomes into `Settled | PermanentRefusal | TransientRefusal`.
     - Quarantines `PermanentRefusal`: advances `last_seq` and `completion_seq`, clears `gate.held`, calls `settle_awaited`, and backs off before continuing remaining batch lines.
     - Preserves `last_seq`, `seen_runs`, and `completion_seq` on `TransientRefusal` with exponential backoff (`LOCAL_WAKE_REFUSAL_BACKOFFS` + `held_retry_at`), and disarms `held_retry_at` whenever `due_held_completion` returns `None`.

## Audits

- **Phase A Plan Audit** (independent `antigravity` / `gemini-4-neon`, `thought_level: high`): `GO-WITH-FIXES` — incorporated P0-1 (`InboundStream` race + liveness), P0-2 (`TransientRefusal` `last_seq`/`seen_runs` preservation), and P1-1..P1-6 (`Mode::Any`-only gating, `OfflineDial` inside `Race::open`, `Seen.sightings` + `core.bus()` resets, pinned sleep + `Weak<PenLinks>`, `held_retry_at`, `Streak.paced_failures`).
- **Phase C Code Review R1** (independent `antigravity` / `gemini-4-neon`, `thought_level: high`): `CHANGES-REQUESTED` (1 P0: Learner/cold-start blackhole + `LocalRefusal` defeating `Gate` pacing in `transport.rs`; 1 P1: `held_retry_at` `Duration::ZERO` spin when `due_held_completion` returns `None` in `completion.rs`; 2 P2s: `reconcile_lock` TOCTOU in `tasks.rs`, Go #7079 parity details in `runtime.rs`/`lane.rs`). All 4 findings fixed with regression tests.
- **Phase C Code Review R2** (same reviewer via `continueFrom`, `thought_level: high`): **`APPROVE`** (0 P0, 0 P1).

## Verification

- **Red-first proofs (before fixes):**
  - `pen_links`: `refused_hello_notifies_only_on_transition_backs_off_and_wakes_on_relevant_binding_change` failed (`expected <= 10 opens in 2 h, got 120`).
  - `control_plane`: offline fast-fail test failed before fix (`Some(ServiceTarget { .. })` instead of fast-fail).
  - `gate`: `a_silent_voter_backs_off_exponentially_past_leaderless_ms_and_resets_on_retry_now` failed (`expected <= 20 dials in 116 s, got 115`).
  - `completion_gate`: `permanent_wake_refusal_does_not_spin_or_freeze_completion_seq` failed before fix.
- **Final green checks (post-R2-fix tree):**
  - `cargo fmt --all -- --check`: PASS
  - `node scripts/check-discipline.ts` rules on full diff: `0` findings
  - `CARGO_PROFILE_DEV_CODEGEN_UNITS=4 cargo clippy -j 1 -p goat2-pen-net -p goat2-pen-node -p goat2-control -p goat2-host-mesh -p goat2-host-core --tests -- -D warnings`: PASS (0 warnings)
  - `cargo test -j 1 -p goat2-pen-net --lib`: 40 passed, 0 failed
  - `cargo test -j 1 -p goat2-pen-node --test p2e_dial`: 14 passed, 0 failed
  - `cargo test -j 1 -p goat2-control`: all passed, 0 failed (lib 184 + integration tests incl. `offline_peers`)
  - `cargo test -j 1 -p goat2-host-mesh --lib pen_links` & `--lib control_plane`: all passed, 0 failed (`control_plane` 41/41; full `goat2-host-mesh --lib` 492/492 pre-R2)
  - `cargo test -j 1 -p goat2-host-core --lib completion_gate`: 12 passed, 0 failed (`remote_dispatch` 51/51 pre-R2)
  - `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l`: `0`
- **NOT RUN:**
  - `NOT RUN:` `cargo test --workspace` (scoped to the 5 touched crates on a 15 GiB zero-swap Linux VM; full workspace CI runs via GitHub Actions).
  - `NOT RUN:` `goat2-pen-node::account::admission::tests::cross_joiner` (failed on pre-existing Go `logintest` helper build under `GOTOOLCHAIN=local` on this VM; all other 319/320 `goat2-pen-node --lib` unit tests passed).
  - `NOT RUN:` macOS / Windows / mobile native builds (no macOS/Windows/mobile files touched).
