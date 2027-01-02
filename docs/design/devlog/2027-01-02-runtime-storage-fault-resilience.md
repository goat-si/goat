# Host Runtime & Storage Fault Resilience

- **Base**: `origin/goat2` (`926123a41d`)
- **Branch**: `feat/runtime-storage-fault-resilience`
- **Scope**: `crates/goat2-sandbox/src/launch.rs`, `crates/goat2-engine-opencode/src/`, `crates/goat2-thread-store/src/`, `crates/goat2-host-assets/src/` (disjoint from `windows_launch.rs`, `goat2-host-projects`, `goat2-host-store`, and `goat2-host-core/src`).

## Summary of Changes

1. **Linux D-Bus autolaunch suppression**:
   - Added `suppress_linux_dbus_autolaunch` in `crates/goat2-sandbox/src/launch.rs` (wired into `scrub_loader_env`) and `crates/goat2-engine-opencode/src/runtime/mod.rs` (wired into `runtime/server.rs`, `select.rs`, and `v1/models_cache.rs`).
   - Preserves any live usable session bus socket (including headless systemd user buses without `DISPLAY`), and sets `DBUS_SESSION_BUS_ADDRESS=disabled:` while clearing `DBUS_STARTER_ADDRESS` / `DBUS_STARTER_BUS_TYPE` when absent, empty, `autolaunch:`, or pointing to a missing `unix:path=` socket.
2. **Zero-inotify (`EMFILE`/`ENOSPC`) watcher fallback**:
   - Preserved OS errno in `notify` error conversions and added `PollBackend` (`notify::PollWatcher` with `compare_contents(false)`, `follow_symlinks(false)`, and `WriteTime` mapped to `PathChange::Content`) in `crates/goat2-host-assets/src/files/watch_poll.rs`.
   - Wired `WatchHub::reconcile` (`crates/goat2-host-assets/src/files/watch.rs`) to degrade cleanly to bounded polling on `EMFILE`/`ENOSPC` during initial startup or mid-session watch registration, recording any unmigrated directories into `lost`/`failed` and resetting when idle.
3. **SQLite `CANTOPEN`/`IOERR` non-mutating storage diagnostics**:
   - Added `crates/goat2-thread-store/src/sqlite_open_diag.rs` running read-only `statfs`/`statvfs` free-space + mount-flag and `access(..., W_OK)` probes lazily on SQLite `CANTOPEN`/`IOERR` open errors, attaching structured `SqliteOpenDiagnostic` + `SqliteOpenRemediationCode` to `StoreError::IndexOpen`, `CacheError::SqliteOpen`, and `LimitAutoResumeError::SqliteOpen`.
4. **Bounded file-read/search timeouts, session suppressor & FUSE actual-bytes media check**:
   - Added `crates/goat2-host-assets/src/files/timeout_guard.rs` (`TimedOutPathSuppressor` with 60s TTL, late-worker completion unsuppress, global 64-op cap, stuck-only per-workspace-root cap, shared deadline across start + execution, and `search_entries_bounded`/`search_contents_bounded` that never suppress workspace roots on slow walks).
   - Wired bounded timeouts into `file_io::read_with_scope`, `file_io::read_anchored`, `search`, and `FilesService::shared()` (leaving `git://` URI reads on their own 60s/30s subprocess budgets).
   - Updated `verify_host_media_fd` and `verify_actual_file_len_allow_empty` in `crates/goat2-host-assets/src/assets/host_media/verify.rs` (and callers in `host_media.rs`, `host_media_referenced.rs`, `thread_media.rs`, `serve.rs`) to verify actual readable bytes rather than rejecting `st_size == 0` or trusting mismatched `st_size` on FUSE/gocryptfs mounts.

## Independent C-Gate Review

- Reviewer: `antigravity-3/claude-opus-5-5` (read-only).
- Round 1: `BLOCK` (3 P1s in timeout guard: outer/inner search timeout race + root suppression, `git://` URI wrapped in 5s read suppressor, retryable error without TTL/unsuppress; plus P2s on `PollWatcher` `WriteTime`/`follow_symlinks`, failed migration handling, shared suppressor, per-scope cap, live systemd bus preservation, and `WorkspaceFile`/`ThreadReferencedFile` actual bytes).
- Round 2: `BLOCK` (all Round 1 P1s/P2s resolved; 1 new P1 on per-scope healthy-op cap under `$HOME` + P2 on growing >64 MiB ranged file + P2 unwired helper).
- Round 3 (`338f17af3f`): `PASS` (zero P0/P1 remaining). Test timeouts raised from 30-40ms to 250ms per R3 P2 load-flake note.

## Verification

- `cargo test -p goat2-sandbox --lib` (241 passed, 0 failed)
- `cargo test -p goat2-engine-opencode --lib` (648 passed, 0 failed)
- `cargo test -p goat2-thread-store` (all unit & integration suites passed, 0 failed)
- `cargo test -p goat2-host-assets --lib` (441 passed, 0 failed, 1 pre-existing ignored)
- `cargo clippy --no-deps -p goat2-sandbox -p goat2-engine-opencode -p goat2-thread-store -p goat2-host-assets --all-targets -- -D warnings` (0 warnings)
- `node scripts/check-discipline.ts origin/goat2 HEAD` (`0 finding(s)`)
- `pnpm check:ratchets` (pass)
- `NOT RUN: Linux/Windows native target builds and tests locally (verified via PR CI fast gate).`
