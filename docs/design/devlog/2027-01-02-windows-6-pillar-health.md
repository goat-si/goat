# Windows 6-pillar health audit and fixes (2027-01-02)

Base `origin/goat2` SHA: `3e96da2159`.

## Live 6-pillar audit summary (Windows build host)

| Pillar | Status | Key observations |
|---|---|---|
| 1. CPU spin & wakeups | WARN | Live host ~5.2% 1-core CPU, `goat2-pen-rust` ~3.6% 1-core CPU (102 threads, 665 handles); `stalls.ndjson` recorded 1,902 `event_loop` stalls (p95 1,826 ms) and 1,177 `actor` stalls; `win_process::resume_suspended` walked all system threads via `CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)` (~30 ms CPU stall per CUA stdio start). |
| 2. Memory / working set & handle / Job Object leaks | FAIL | H-23 low-memory watchdog triggered 2,119 times (`windows_commit_warning`/`windows_commit_critical`) logging `released free heap`, while `heap::release_free_heap` was a Windows no-op and `heap::current_process_footprint_bytes` returned `None` (blinding self-recycle thresholds). `host.jsonl` logged 32 CUA Job Object resume failures (`the driver was not started suspended`). `tui::windows::exec` spawned interactive CLI children without a kill-on-close Job Object. |
| 3. SQLite & storage contention | WARN | `live-actions.sqlite` (`crates/goat2-host-mcp-dispatch/src/live_actions/receipts.rs`) opened a new connection per call in default rollback-journal mode without WAL, `auto_vacuum=INCREMENTAL`, or `journal_size_limit`, exposing concurrent callers on Windows to rollback-journal lock contention. |
| 4. Memory & dreaming health | WARN | `.index/fts.sqlite`, `.index/bot_notes.sqlite`, and `.sync/sync.sqlite` WAL sizes are 0 B and `.md` files use LF; `.dream/cursor.json` has not advanced since 2026-12-13 (observed read-only; `crates/goat2-host-memory/` is owned by another lane). |
| 5. Auto-updater & worktree locks | WARN | 63 version directories (47.27 GB) accumulated prior to Batch #27's `old_versions.rs` landing; an orphaned `.i-*` installer staging folder from `scripts/install-goat2-server.ps1` was still skipped by `activation::collect_garbage`. `cleanup_preview::write_preview` used fixed `.json.tmp` + raw `std::fs::rename` without Windows transient-lock retry. |
| 6. Electron renderer / GPU | WARN | Desktop app was not running during the headless audit; `gpuCrashFallback`, `lowMemoryWatchdog`, and `backgroundThrottling` are wired; `apps/desktop/src/mainQuit.ts` crashpad sweeps are macOS-only (noted for desktop follow-up; no UI files changed in this PR). |

## Fixes landed

1. **Windows heap compaction & process footprint (`crates/goat2-host-kit/src/heap.rs`)**: implemented `release_free_heap()` via `HeapCompact(GetProcessHeap(), 0)` (default process heap only, avoiding unpinned private heaps from `GetProcessHeaps`) and `current_process_footprint_bytes()` via `K32GetProcessMemoryInfo` (`PROCESS_MEMORY_COUNTERS_EX.private_usage`, fallback `working_set_size`). Enabled `current_process_footprint_bytes_reports_nonzero_memory` on Windows (red -> green).
2. **Windows CUA Job Object resume fast-path (`crates/goat2-host-cua/src/cua/driver/win_process.rs`)**: added `PROCESS_SUSPEND_RESUME` to `WinChildLifecycle::attach_pid`, used single-syscall `NtResumeProcess` as the primary path (matching `crates/goat2-engine-api/src/windows_job.rs`), and hardened the Toolhelp fallback to tolerate vanished secondary threads and non-suspended injected threads without draining external suspend counts. Added Windows regression test `attach_pid_and_resume_suspended_starts_suspended_child_and_rejects_wrong_pid`.
3. **Windows TUI relay kill-on-close Job Object (`crates/goat2-engine-api/src/windows_job.rs`, `crates/goat2-host-terminal/src/terminal/tui.rs`)**: exported `windows_job::own_std_before_resume` and wired `tui::windows::spawn_cli_in_job` (using `CREATE_SUSPENDED` without `CREATE_NO_WINDOW` to preserve the inherited ConPTY) so terminating the relay wrapper immediately ends the CLI child tree. Added Windows regression test `windows_spawn_cli_in_job_kills_child_when_job_handle_drops`.
4. **Windows SQLite WAL + shared-filesystem & contention safety (`crates/goat2-host-mcp-dispatch/src/live_actions/receipts.rs`)**: configured `busy_timeout(5s)`, `goat2_host_kit::sqlite_journal::Journal::prepare(&db, "live-actions")`, empty-DB-only `PRAGMA auto_vacuum=INCREMENTAL`, `journal.apply(&db, "FULL")`, and `PRAGMA journal_size_limit=16777216` in `open_journal_db`. Added `open_journal_db_uses_wal_and_waits_out_brief_write_lock` and `a_shared_folder_gets_a_rollback_journal`.
5. **Updater `.i-<8hex>` staging GC & lock-retried cleanup preview write (`crates/goat2-host-service/src/update/activation.rs`, `crates/goat2-host-worktree/src/worktree/cleanup_preview.rs`)**: included Windows-only, unprotected, stale `.i-<8hex>` installer staging directories (`scripts/install-goat2-server.ps1`) in `activation::collect_garbage` with positive staging-artifact checks, fail-closed preservation of root `goat2-host.exe` layouts and `previous` launcher snapshots (`versions_named_in`), and Windows `old_versions::remove_unused` in-use verification (`activation_tests.rs`); switched `cleanup_preview::write_preview` to `goat2_host_kit::durable_fs::write_file_atomic`.

## Verification

- RED-first confirmed before fixes:
  - `cargo test -p goat2-host-kit --lib heap::tests::current_process_footprint_bytes_reports_nonzero_memory` failed with `got None`.
  - `cargo test -p goat2-host-service --lib old_versions::tests::a_folder_in_use_stays_whole_and_an_interrupted_cleanup_goes_on` failed because `.i-stale` was not collected.
- GREEN on Windows after fixes:
  - `cargo test -p goat2-host-kit --lib heap::tests` (2 passed)
  - `cargo test -p goat2-host-service --lib old_versions::tests` (2 passed)
  - `cargo test -p goat2-host-service --lib update::activation::tests` (6 passed)
  - `cargo test -p goat2-host-terminal --lib terminal::tui::tests` (6 passed)
  - `cargo test -p goat2-host-cua --lib cua::driver::win_process::tests` (1 passed)
  - `cargo test -p goat2-host-cua --lib cua::driver::tests::windows_driver` (1 passed)
  - `cargo test -p goat2-host-worktree --lib cleanup_core` (19 passed)
  - `cargo test -p goat2-host-mcp-dispatch --lib live_actions::receipts::journal_db_tests` (1 passed)
  - `cargo clippy -p goat2-engine-api -p goat2-host-kit -p goat2-host-service -p goat2-host-terminal -p goat2-host-cua -p goat2-host-worktree -p goat2-host-mcp-dispatch --all-targets -- -D warnings` (0 warnings)
  - `cargo fmt --check` on all 7 crates (clean)
  - `pnpm check:ratchets` (exit 0)
  - `node scripts/check-discipline.ts origin/goat2 HEAD` (run after commit)
- `NOT RUN:` full workspace `cargo test --workspace` (delegated to Stage 1/Stage 2 CI), macOS/Linux native builds (verified by CI), desktop UI tests (no UI files changed).
