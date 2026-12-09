# Host idle and cold boot: command-gated stall ticker, no model hash before serving (Part 4, SB-03 + SB-06)

## Goal
SB-06: the event-loop stall ticker wakes only while the host is busy and stays at 0 Hz otherwise.
SB-03: nothing slow and synchronous runs in `goat2-host` startup before the listener answers.

## Baseline & Audit Evidence
Baseline `origin/goat2` 3676f7f336 (2026-12-09). P4-B (#4719, devlog
`2026-12-09-host-serve-first-0hz-idle.md`) had already landed the core of both items: the ticker
parks while the host has no admitted run, startup and engine-group identities are read from the
kernel instead of `/bin/ps`, and restart recovery runs after the listener is up. This slice covers
what was left.

- SB-06 gap (read at the baseline): `StallRecorder::spawn_ticker_while`
  (`crates/goat2-host-kit/src/stall.rs`) ran only while runs > 0, so a UI, phone, peer or MCP
  command that blocked the runtime on a host with no run was never recorded. Before P4-B the
  ticker ran always and caught it.
- SB-03 measurement: a debug `goat2-host` with phase timing prints (removed again), booted with a
  scrubbed environment and a scratch data dir and HOME. A fresh data dir reached the listener in
  about 57 ms. Every restart after the first boot, which auto-downloads the Bekko model, took
  4.0 s, almost all of it in `MemoryService::open`. Cause: `BekkoOnnxEmbedder::new` and
  `with_backend` call `refresh_status`, which SHA-256-hashes the 130 MB `model.onnx`; the model
  manager builds an embedder in its constructor and again in `set_inference_backend`, so each
  restart hashed 260 MB before serving. `set_enabled(true)` did the same under the embedder lock
  when semantic search was turned back on.
- No `ps` is left on the host's own start path. `host_process::process_gone` still runs
  `ps -o stat=` for a live pid, but only on stop and service paths (`request_stop`,
  `ensure_host_absent`, the systemd manager), never inside `start_inner`.

## Decisions
- `StallRecorder::busy()` returns a guard that counts one command in flight. The ticker runs while
  runs > 0 or commands > 0 and parks on the two watch channels otherwise. The guard is taken at
  the top of `commands::handle_for_connection`, the one entry for WS, phone, peer and MCP
  commands, so a command waiting on restart recovery also keeps the ticker on. Open WebSocket
  connections do not count, because the desktop app is always connected and would keep the
  ticker at 20 Hz.
- `BekkoOnnxEmbedder::unverified(config, backend)` (`crates/goat2-memory/src/semantic.rs`) sets
  its state from which artifacts exist, does not read the model and resolves nothing. Only
  `prewarm`, which calls `refresh_status` and verifies the hash, can load a model. An unverified
  embedder never reports `ReadyWarm`, even with a backend that says it is loaded. The model
  manager uses it at all three construction sites. Before a prewarm, the status users see comes
  from the manager's metadata check (`check_manifest_installed_sync`), so that status does not
  change. A corrupt model is now reported when it is about to load instead of while the host opens.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_part4_sb03_sb06_host_idle_boot | Part 4 SB-03/SB-06 lane | this slice | see PR |

## Verification Proofs
Red first (each failed on this branch before its fix, then passed):
- `cargo test -p goat2-host-kit --lib -- stall`: `a_command_in_flight_wakes_the_ticker_without_runs`
  (paused clock: 0 wake-ups idle, at least 19/s while a command is in flight, 0 after the last
  one ends) failed with "a command wakes the ticker every 50 ms: 0", and
  `a_command_that_blocks_the_runtime_is_recorded_without_runs` (real clock, 300 ms block) recorded
  nothing. Both pass with the gate. `an_idle_host_never_wakes_the_ticker` and
  `ticker_records_a_blocked_runtime` still pass.
- `cargo test -p goat2-host-memory --lib -- opening_never_hashes_the_model_and_prewarm_still_refuses_a_mismatch`:
  failed at "not hashed at open" (state `Error` from the construction hash); passes after the fix,
  and `prewarm` still refuses the mismatched model without loading it.
- Restart timing on the measured data dir (debug build, model installed): `Host::open_with_factories`
  took 4.0 s before the fix and 52 ms after (3 runs: 52.3, 52.8, 52.0 ms).

Gates (Linux): `cargo test --locked -p goat2-memory -p goat2-host-memory -p goat2-host-kit` 502 passed;
`cargo test --locked -p goat2-host --test core_behaviour --test serve_first --test admission` 336 passed;
`cargo test --locked -p goat2-host-core --lib -- core::commands` 54 passed;
`cargo test --locked -p goat2-host-mcp --lib` 187 passed; `cargo test -p goat2-host-kit --lib -- stall`
13 passed after the C-Gate fixes; `cargo clippy --locked -p goat2-memory -p goat2-host-memory
-p goat2-host-kit -p goat2-host-core --all-targets -- -D warnings` and, after the fixes, the same over
`-p goat2-host-ports -p goat2-host-mcp -p goat2-host-kit -p goat2-host-core -p goat2-host`: clean; `cargo fmt --all --check`; `pnpm check:ratchets` pass; `python3 scripts/v1-lift.py --check`
0 problems; `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.

NOT RUN: macOS (no Mac on this lane); a release-build or ademark `host-boot` timing; the full
`goat2-host-core` and `goat2-host` suites; the `semantic-onnx` feature tests with a real ONNX Runtime.

## Open Gaps
- The other idle wakers from P4-B's devlog remain (card flusher 500 ms, bot attention writer 500 ms,
  bot alerts 2 s, bot waits 5 s).
- `host_process::process_gone` could read the zombie state from the kernel (`/proc/<pid>/stat`,
  `proc_pidinfo`) instead of `ps`; it is off the start path, so this slice leaves it.

