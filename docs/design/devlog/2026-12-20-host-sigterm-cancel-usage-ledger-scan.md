# Host SIGTERM Cancellation for In-Flight Usage-Ledger Scans (#6572)

## Goal
Ensure `goat2-host` begins shutdown immediately on `SIGTERM` and exits cleanly well inside the desktop supervisor's 10 s grace period even when a cold or incremental `UsageLedger` scan is actively running in Tokio's blocking thread pool, while keeping persisted SQLite ledger state consistent and clean-closed.

## Baseline & Audit Evidence
- Baseline branch/SHA: `origin/goat2` at `829cc85f6f3b391fb3d05bb7e280c85ac1f9bc6d` (2026-12-20).
- Reported (#6572, 2026-12-19): Desktop quit ended with supervisor `SIGKILL` fallback (`host-stop elapsedMs=10056`) with `UsageLedger::scan_with_mode` active in the blocking pool during cold start on a scratch data home.
- Inferred from reading code at `829cc85f6f3`:
  - `crates/goat2-host-core/src/core/production.rs:14` enables `usage_cold_warmup` (2 s) on real hosts; on a cold data home with no persisted SQLite snapshot, `UsageLedgerService::warm_up_cold` launches `run_single_flight_scan` via `tokio::task::spawn_blocking`.
  - `crates/goat2-host-engines/src/providers/usage_ledger/service.rs:338-356` (`UsageLedgerService::shutdown`) only aborted the async `bg_task`/`bg_pricing_task` handles; it neither signalled cancellation to the blocking `UsageLedger::scan_with_mode` worker nor awaited its unwind.
  - `crates/goat2-host/src/main.rs:260-317` dropped `tokio::runtime::Runtime` implicitly at the end of `main()`, which waits indefinitely for all `spawn_blocking` threads to finish, stalling exit until Electron's 10 s `SIGKILL`.
- Observed fail-first (red) before fix on `829cc85f6f3`:
  - `cargo test --locked -p goat2-host-engines --lib shutdown_cancels_in_progress_usage_ledger_scan_and_preserves_sqlite_state` failed (`visited_after: left 1 != right 0`) because `UsageLedgerService::shutdown()` did not interrupt the in-progress blocking scan.

## 4-Layer Vertical Wiring
| Layer | Paths | Wiring |
|---|---|---|
| Core (Scanner & SQLite) | `crates/goat2-host-engines/src/providers/usage_ledger/{scanner/{discover,mod,read}.rs, antigravity_proto.rs, provider_scanners.rs, ledger_db.rs, ledger_db_query.rs, ledger_db_rollup.rs, ledger_db_import.rs, mod.rs}` | Cooperative `&AtomicBool` cancellation checked across provider discovery walks, stat/reconciliation loops, per-file/per-line JSONL reads, SQLite provider DB row loops, finalize, rollup rebuilds (`SQLITE_INTERRUPT`), and checkpoint export; rolls back active SQLite transactions cleanly (`store_needs_reload = true`, `poisoned = false`) so `Drop for LedgerDb` records `clean_close = 1`. |
| Core (Service & Lifecycle) | `crates/goat2-host-engines/src/providers/usage_ledger/service.rs`, `crates/goat2-host-core/src/core/host_lifecycle.rs`, `crates/goat2-host/src/main.rs` | `UsageLedgerService` tracks ledger blocking workers via `SeqCst` `BlockingGuard` + `Notify`, awaits unwind in `shutdown_and_wait()` (2 s budget, zero polling), and drops the resident `UsageLedger` cleanly; `Host::shutdown` calls `usage_ledger.shutdown_and_wait().await`; `main.rs` bounds final Tokio runtime teardown with `runtime.shutdown_timeout(Duration::from_secs(2))`. |
| Contract / MCP / UI | Unchanged | Wire `UsageLedgerSnapshot` and `/lifecycle` routes unchanged; cancelled scans never publish partial snapshots or mark `has_scanned = true`. |
| Defaults & Verification | `crates/goat2-host-engines/src/providers/usage_ledger/{service_tests.rs, ledger_db_tests.rs}`, `crates/goat2-host/tests/signal_stop_usage_ledger.rs` | Enabled by default on all hosts with deterministic channel/`scan_hook` regression tests (zero sleeps, zero wall-clock assertions). |

## Decisions
- **Zero-dep `AtomicBool` cooperative cancellation** instead of adding `tokio-util`: keeps `Cargo.toml`/`Cargo.lock` untouched and minimizes overhead inside hot directory/line/SQLite loops.
- **`store_needs_reload` separated from `poisoned` in `LedgerDb`**: a clean `ROLLBACK` on cancellation leaves the SQLite file consistent (`is_autocommit() == true`), allowing `Drop for LedgerDb` to record `META_CLEAN_CLOSE = 1` (avoiding a slow `PRAGMA quick_check` on the next host startup) while reloading in-memory cursor metadata if the same `UsageLedger` scans again later.
- **No cancel after `export_checkpoint` succeeds**: once `export_checkpoint` atomically replaces `usage-ledger-cursor.json`, proceeding directly through `meta_set` + `COMMIT` avoids orphaning the checkpoint fingerprint from `META_CHECKPOINT`.
- **Bounded runtime teardown in `goat2-host/src/main.rs`**: `runtime.shutdown_timeout(Duration::from_secs(2))` runs only after `running.shutdown().await` has flushed and unlocked all host state, providing defense-in-depth against any detached blocking worker (such as a slow remote pricing `curl`).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/host-sigterm-cancel-usage-ledger-scan-6572` | Issue #6572 lane | `goat2-host-engines`, `goat2-host-core`, `goat2-host` | Fix commit `2e1e8403785c7a15eaff2546c3a791de3f65e070` (2026-12-20) |

## Verification Proofs
All commands below were run fresh on commit `2e1e8403785c7a15eaff2546c3a791de3f65e070` (exit code 0, zero failures):
- `cargo fmt --check` -> PASS.
- `cargo clippy --locked -p goat2-host-engines -p goat2-host-core -p goat2-host --all-targets -- -D warnings` -> PASS (0 warnings).
- `cargo test --locked -p goat2-host-engines` -> PASS (230 unit tests + 8 integration tests: `claude_host_crash` 3, `claude_host_crash_reaper` 3, `native_default` 1, `usage_ledger_sqlite_memory` 1).
- `cargo test --locked -p goat2-host-core --lib shutdown_tests` -> PASS (7 passed, 0 failed).
- `cargo test --locked -p goat2-host --test signal_stop_usage_ledger --test signal_stop` -> PASS (2 passed, 0 failed).
- Independent C-Gate review (Neon read-only subagent, 2 rounds including follow-up delta audit): `APPROVE` (0 P0, 0 P1, 0 P2 after addressing all initial P2 hardening items).
- `pnpm check:ratchets` and `node scripts/check-discipline.ts origin/goat2 HEAD`: run on final branch tip after devlog commit (recorded in handoff report).
- `NOT RUN:` Full workspace `cargo test`, full `goat2-host-core` / `goat2-host` test suites outside shutdown/SIGTERM suites, macOS/Windows desktop packaged quit E2E.

## Open Gaps
- None for #6572 P0 scope. Packaged macOS/Windows Electron quit verification can be run during release validation on target desktop hosts.
