# Host `durable_fs` Windows DACL Hardening & Private SQLite Unification

## Goal

1. Close the root Windows DACL security bug in `crates/goat2-host-kit/src/durable_fs.rs` where `#[cfg(not(unix))] let _ = mode;` silently dropped `0o600` owner-only permissions across all 19 existing callers of `write_file_atomic_with_mode`, ensuring protected owner-only DACLs (`Verdict::Exact`) are applied via `crate::owner_acl::Pinned::create` **before** any secret bytes are written (zero pre-rename world-readable window), while preserving `O_CREAT | O_EXCL | O_NOFOLLOW` + `fchmod` on Unix and `MoveFileExW` lock-retry (`rename_durable`) on Windows.
2. Eliminate 10 manual `0o600` private-writer clones by migrating them onto `goat2_host_kit::durable_fs` (`write_file_atomic_private`, `write_file_atomic_private_if_absent`, `write_file_atomic_then_sync_dir`, `write_file_atomic_observed`) and deleting their local private helpers (0 remaining production consumers).
3. Unify private SQLite open and companion sidecar hardening (`open_private_sqlite_nofollow`, `harden_sqlite_sidecars`, `sqlite_sidecar_path`) in `crates/goat2-host-kit/src/sqlite_journal.rs` with Unix `0o700`/`0o600` + Windows `owner_acl`, parent-only canonicalization (`/var -> /private/var`), `SQLITE_OPEN_NOFOLLOW`, symlink/junction/FIFO/device refusal, and `-wal`/`-shm`/`-journal` re-hardening without dropping Unix POSIX `fcntl` database locks, migrating `external_mailbox`, `external_jobs`, and `gateway` stores and deleting all 3 local copies.

## Baseline & Audit Evidence

- **Baseline:** `origin/goat2` @ `fe74019ce3b39a95588a15278011a2475d2458b3` (2026-12-29).
- **Root bug (observed via native Windows red→green test):** `crates/goat2-host-kit/src/durable_fs.rs:231` ignored `mode` on non-Unix (`#[cfg(not(unix))] let _ = mode;`). Native Windows regression test `durable_fs::tests::windows_write_file_atomic_with_mode_0600_applies_protected_owner_dacl_before_write` panicked before fix (`left: Other, right: Exact` at `AtomicWriteStage::WriteBytes`) and passed after fix (`Verdict::Exact` on the 0-byte temp file pre-write and after atomic rename over an `Everyone:R` target).
- **Lock-retry regression caught natively on Windows (observed):** `goat2-host-service`'s `service::runtime_install::tests::write_record_waits_out_a_reader_without_delete_sharing` holds a read handle without `FILE_SHARE_DELETE` for 300 ms, which exceeded `rename_durable`'s prior 150 ms (`6 × 25 ms`) retry window. Upgrading `rename_durable` to a 1.5 s exponential backoff (`[25, 25, 50, 50, 100, 150, 200, 250, 300, 350]` ms) turned the test red → green (`0.41s`).
- **Opus 5.6 C4 Security Review R1 (reported on `be2de0d14c`):**
  - **P0-1:** Opening and closing `.sqlite`/`-wal`/`-shm` with an ordinary `O_RDONLY` fd on Unix in `restrict_sqlite_file` would release SQLite's POSIX `fcntl` advisory locks on `close()`. Fixed in `154e183f6f` using Linux `O_PATH | O_NOFOLLOW | O_CLOEXEC` + `fstat` + `/proc/self/fd/<fd>` `chmod` (verified on WSL Linux by reviewer: locks stayed `1, 1`, `-wal` preserved, later commit visible) and macOS `fchmodat(AT_FDCWD, ..., AT_SYMLINK_NOFOLLOW)`, plus regression test `unix_harden_sqlite_sidecars_preserves_wal_posix_locks`.
  - **P1-1:** `is_private_mode` in `durable_fs.rs` was ungated and unused on Unix. Gated with `#[cfg(windows)]` in `154e183f6f`.
  - **P2/P3 resolved in `154e183f6f`:** `write_file_atomic_private_if_absent` logs and returns `Ok(true)` if parent dir sync fails after hard-link publish; `slack_native/ops.rs` re-checks the active lease right at `AtomicWriteStage::Rename` via `write_file_atomic_observed`; Windows `precreate_and_harden_db` holds `Pinned` across `Connection::open_with_flags`; Windows `restrict_sqlite_file` retries transient locks and delete-pending `ERROR_ACCESS_DENIED` up to 185 ms; documented fail-closed ACL behavior on non-ACL Windows volumes.
- **Opus 5.6 C4 Security Review R2 (reported on `154e183f6f`):** **APPROVE** (`0` P0, `0` P1 remaining; replacement check passes).

## Decisions

1. **Reuse `crate::owner_acl::Pinned::create` before opening write handle on Windows (`durable_fs.rs`):** When `mode & 0o077 == 0`, create the sibling temp file with `Pinned::create(tmp, Kind::File)` (`SE_DACL_PROTECTED`, single `FILE_ALL_ACCESS` ACE for current user SID, verified `Verdict::Exact`), open the std write handle with `FILE_SHARE_READ | FILE_SHARE_WRITE` (no `FILE_SHARE_DELETE`) + `FILE_FLAG_OPEN_REPARSE_POINT`, verify `pinned.same_file(&file)?`, and only then drop `pinned` (keeping the write handle non-delete-shared until close right before `MoveFileExW`). Zero pre-write world-readable window.
2. **Preserve `private_staging_dir` trust checks in `host_process.rs`:** `write_host_json` retains `private_staging_dir(path)` (parent ownership/mode checks, macOS foreign-write ACL refusal, `chmod -N` staging dir) while replacing its manual `OpenOptions`/mode/`write_all`/`sync_all`/`fs::rename` body with `durable_fs::write_file_atomic_private` + `rename_durable` + `sync_parent_dir`.
3. **Minimal 1-line unused-import cleanups in 3 parent modules:** Migrating `sqlite.rs`, `approval_store.rs`, and `tool_approval_store_io.rs` made `OpenFlags` (`gateway/store.rs:18`), `Write` (`worktree/setup_script.rs:12`), and `Write` (`mcp/tool_approval_policy.rs:22`) unused under `-D warnings` (all imported only for `use super::*;` child modules). Removed those 3 unused imports with zero behavioral change.
4. **Keep out-of-scope SQLite stores untouched:** Separate private SQLite helpers in `goat2-host-screen` (`journal.rs`, `site_notes.rs`) and `artifacts/sqlite.rs` are outside this lane's disjoint write scope and can adopt `sqlite_journal::open_private_sqlite_nofollow` in a follow-up PR.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/host-durable-fs-windows-dacl-and-sqlite-dedup` | Windows host hardening lane | `durable_fs` Windows DACL + 10 writer migrations + `sqlite_journal` private open/sidecar unification + 3 SQLite store migrations + devlog | `154e183f6f8a9ec9cf913c84e11838cb0002458c` (code), devlog commit follows (2026-12-29) |

## Verification Proofs

All commands below were observed natively on Windows unless noted under `NOT RUN:`:

- **Red→Green Windows DACL regression proof (observed):**
  - Pre-fix (`fe74019ce3b3` + test): `cargo test --locked -p goat2-host-kit durable_fs::tests::windows_write_file_atomic_with_mode_0600_applies_protected_owner_dacl_before_write` -> FAILED (`left: Other, right: Exact` at `WriteBytes`).
  - Post-fix (`154e183f6f`): `cargo test --locked -j 4 -p goat2-host-kit durable_fs::tests` -> PASS (`8 passed; 0 failed`), `sqlite_journal::tests` -> PASS (`10 passed; 0 failed`).
- **Clippy (`-D warnings`, observed):**
  - `cargo clippy --locked --all-targets -p goat2-host-kit -p goat2-host-mcp -p goat2-host-cua -p goat2-host-service -p goat2-host-worktree -p goat2-host-projects -p goat2-host-channels -p goat2-host-terminal -p goat2-host-ports -p goat2-host-gateway -- -D warnings` -> PASS (`0 warnings`, exit `0` on `be2de0d14c`), re-verified on modified crates (`goat2-host-kit`, `goat2-host-channels`) at `154e183f6f` -> PASS (`0 warnings`, exit `0`).
- **Unit & integration tests across all 10 touched crates (observed on Windows):**
  - `goat2-host-kit`: `466 passed; 0 failed` (full crate).
  - `goat2-host-gateway`: `266 passed; 0 failed` (full crate).
  - `goat2-host-ports`: `795 passed; 0 failed` (full crate).
  - `goat2-host-worktree`: `145 passed; 0 failed` (full crate).
  - `goat2-host-terminal`: `78 passed; 0 failed` (full crate).
  - `goat2-host-cua` (`cua::helper`): `24 passed; 0 failed; 1 ignored` (macOS-only). (Full crate had 5 pre-existing Windows-only failures in untouched `cua::desktop` / `cua::driver`.)
  - `goat2-host-projects` (`projects::`): `119 passed; 0 failed; 2 ignored`. (Full crate had 5 pre-existing Windows-only failures in untouched `codex_import` / `sandbox`.)
  - `goat2-host-channels` (`slack_native::`): `76 passed; 0 failed` (re-verified at `154e183f6f`). (Full crate had 1 pre-existing Windows-only failure in untouched `bridge_client.rs` `PendingChannelOAuthStore::open`.)
  - `goat2-host-mcp` (`external_mailbox` + `tool_approval` + `remote_mcp`): `7 + 10 + 9 = 26 passed; 0 failed`. (Full crate had 2 pre-existing Windows-only failures in untouched `http_dispatch.rs` / `brain_and_mailbox.rs`.)
  - `goat2-host-service` (`runtime_install` incl. `write_record_waits_out_a_reader_without_delete_sharing`): `37 passed; 0 failed` (plus `host_process` / `host_restart` / `uninstall` tests passed in full run; 2 pre-existing Windows-only failures in untouched `live_backend_fence` / `windows_installers_tests`).
- **Formatting, ratchets, discipline, layers, replacement check, artifacts (observed at `154e183f6f`):**
  - `cargo fmt -p <10 touched crates> -- --check` -> PASS (`0`).
  - `py scripts/check-layers.py --manifests` -> PASS (`80 crates, 0 without a layer, 0 layer violations`).
  - `node --experimental-strip-types scripts/check-discipline.ts origin/goat2 HEAD` -> PASS (`0 finding(s)`).
  - `NODE_OPTIONS="--experimental-strip-types" pnpm check:ratchets` -> PASS (`0`, 14,124 files scanned; 5 ratchets lowerable).
  - Forbidden-path diff (`crates/goat2-host-core`, `crates/goat2-engine-api`, `crates/goat2-host-kit/src/lib.rs`, `crates/goat2-contracts`) -> `0 lines`.
  - `.dSYM` bundle count -> `0`.
  - Max modified `.rs` file line count -> `879` lines (all `<= 1,000`).
  - Replacement check (`git grep` on deleted private helpers) -> `0` production consumers remaining.
- **Cross-model C4 security review:** Codex `anthropic/claude-opus-5-6` (`high`) R1 (`REQUEST_CHANGES`: P0-1, P1-1) -> R2 (`APPROVE`: `0` P0, `0` P1 on `154e183f6f`).
- **NOT RUN:** Native Linux and macOS `cargo clippy --workspace --all-targets --locked -- -D warnings` and `cargo test -p goat2-host-kit` (including `unix_harden_sqlite_sidecars_preserves_wal_posix_locks`) — covered by Stage 1 GitHub Fast CI on the PR before `ci:train` batch merge.

## Open Gaps

1. **Stage 1 Fast CI (Linux + macOS + Windows):** Verify Linux and macOS Clippy/test jobs pass on exact PR head before coordinator `ci:train` merge.
2. **P2/P3 follow-ups (non-blocking):**
   - Adopt `write_file_atomic_then_sync_dir` in `tool_approval_store_io.rs`, `host_process.rs`, and `slack_native/ops.rs` if separating post-rename folder-sync failures from pre-rename failures is desired.
   - Extend `unix_harden_sqlite_sidecars_preserves_wal_posix_locks` with a cross-process reader check to cover macOS as well as Linux `/proc/locks`.
   - Migrate remaining out-of-scope private SQLite stores (`screen/journal.rs`, `screen/site_notes.rs`, `artifacts/sqlite.rs`) to `sqlite_journal::open_private_sqlite_nofollow` in a separate PR.
