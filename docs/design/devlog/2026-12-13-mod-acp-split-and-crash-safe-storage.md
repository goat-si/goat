# `MOD-ACP-SPLIT` and A1 Crash-Safe Storage (PRD Part 1)

## Goal
1. **`MOD-ACP-SPLIT`**: Cleanly isolate ACP protocol and runtime concerns in `crates/goat2-engine-acp` (L0) with thin re-exports only where needed, remove `goat2-engine-acp` from `crates/goat2-host-core`'s production `[dependencies]` (`host-core-internal-deps` 35 -> 34, `goat2-host-core/src/` net production LOC <= 0), remove dead `goat2-engine-acp` dev-dependency from `goat2-host-mcp-dispatch`, and enforce zero circular dependencies and 0 `check-layers` violations.
2. **A1 Crash-Safe Storage**: Audit and harden `writeFileAtomic` and durable Rust store writes with explicit `fsync` (`fcntl(F_FULLFSYNC)` + `libc::fsync` fallback on macOS, `FlushFileBuffers` + `MoveFileExW(MOVEFILE_WRITE_THROUGH)` on Windows, `fsync` + parent directory sync on Unix), crash-torn temp cleanup, and copy-on-write safety backups (APFS `fclonefileat` on macOS, durable byte-copy fallback on Linux/Windows) for pre-mutation / SQLite safety backups.
3. **RED->GREEN Verification**: Prove durability ordering, crash-torn temp cleanup, pre-mutation SQLite safety backups, and workspace layer invariants with fresh automated tests.

## Baseline
- Base commit: `f5ffafa725` (`origin/goat2`, 2026-12-13).
- Baseline ratchets: `host-core-internal-deps: 35 / 35`, `host-core-src-lines: 110329 / 110330`, `crates-without-layer: 0 / 0`, `crate-layer-violations: 0 / 0`, `windows-readonly-sync: 0 / 0`, `rust-production-unwrap-expect: 1943 / 1943`.

## Dual A-Gate Plan Audit (Independent Reviewers A & B, `antigravity / gemini-4-neon`)
- **Reviewer A (`MOD-ACP-SPLIT`)**: Caught 3 plan P1s before implementation:
  1. Keep all existing `.rs` files in `crates/goat2-engine-acp/src/` in place (preserving `PRE_EXEC_ALLOWLIST`, `mcp-catalog-codegen.ts`, and `include_str!` fixture paths) and expose `pub mod protocol` / `pub mod runtime` as thin crate-root re-export facades; scope cycle checks to the workspace crate graph.
  2. Refresh and commit `Cargo.lock` so `--locked` CI passes.
  3. Parse workspace `Cargo.toml` manifests directly in Rust in `crates/goat2-engine-acp/tests/layer_invariants.rs` (zero `python3` shell-out, cross-OS safe).
- **Reviewer B (`A1 Crash-Safe Storage`)**: Caught 5 plan P1s before implementation:
  1. Enforce `O_NOFOLLOW` + open-fd file verification on backup source, flush source pages on macOS before `fclonefileat`, re-open staged clone with `O_NOFOLLOW` to enforce `0o600` mode and `F_FULLFSYNC` before atomic rename, and broaden macOS fallback errnos (`ENOTSUP | EOPNOTSUPP | EXDEV | EINVAL | ENOSYS | ENOTTY | EPERM | EACCES`).
  2. Capture `cards.sqlite.pre-rebuild.bak` in BOTH `Index::open` (`SchemaMismatch` with best-effort `wal_checkpoint(TRUNCATE)`, `Corrupt`) AND `Index::recreate` (`load_all` row-level corruption path).
  3. Keep `artifacts.sqlite` pre-migration backup in `store_read.rs` (preserving in-memory `sqlite::migrate` tests), verify `PRAGMA wal_checkpoint(TRUNCATE)` returns `busy == 0 && (log < 0 || checkpointed >= log)`, preserve an existing intact `artifacts.sqlite.pre-v4.bak` on retry after mid-migration crash, refuse symlinks fail-closed, and run stale temp sweeping strictly after `lock_store` and `SchemaTooNew` refusal.
  4. Preserve caller invariants: symlink confinement check in `goat2-host-media-gen/src/library.rs`, post-rename dir-sync separation (`write_file_atomic_then_sync_dir`) in `goat2-host-assets/src/appearance/store.rs`, and error format in `goat2-host-service/src/update/activation.rs`.
  5. In desktop `apps/desktop/src/updates/writeFileAtomic.ts`: use `fh.writeFile(...)` (no short writes), close `fh` in `finally` before `rm(tempPath)` in `catch` (Windows handle leak prevention), share `renameWithTransientRetry` without circular imports, skip directory fsync on `win32`, and check PID liveness + `lstat().isFile()` in `sweepStaleTempFiles`.

## Decisions & Changes
1. **`MOD-ACP-SPLIT`**:
   - Added `pub mod protocol` and `pub mod runtime` thin re-export facades in `crates/goat2-engine-acp/src/lib.rs`.
   - Exposed thin re-exports (`AcpRegistryOperationErrorReason`, `ListSessionsError`, `SessionPageError`) and `locate_mcp_bridge()` in `crates/goat2-host-engines/src/engine/acp/mod.rs`.
   - Switched `crates/goat2-host-core/src/core/commands/providers.rs` and `crates/goat2-host-core/src/core/mcp_lazy.rs` to `crate::engine::acp::*` (-2 net production LOC in `crates/goat2-host-core/src/`).
   - Moved `goat2-engine-acp` from `[dependencies]` to `[dev-dependencies]` in `crates/goat2-host-core/Cargo.toml` and lowered `host-core-internal-deps` ceiling in `scripts/ratchets.json` from `35` to `34`.
   - Removed unused `goat2-engine-acp` dev-dependency from `crates/goat2-host-mcp-dispatch/Cargo.toml`.
   - Added pure-Rust workspace layer & cycle invariant test in `crates/goat2-engine-acp/tests/layer_invariants.rs` (verified RED before changes, GREEN after).
2. **`A1 Crash-Safe Storage`**:
   - Added `crates/goat2-host-kit/src/durable_fs.rs` (L1) + `durable_fs_tests.rs` and hardened `crates/goat2-thread-store/src/fsutil.rs` (L0) with `sync_file_durable`, `sync_parent_dir`, `rename_durable`, `write_file_atomic`, `write_file_atomic_with_mode`, `write_file_atomic_then_sync_dir`, `write_file_atomic_observed`, `sweep_stale_temps`, `sweep_stale_temps_if_pid_dead`, and `clone_file_backup`.
   - Wired `goat2-host-store` (`same_layer_deps = ["goat2-host-kit"]`): `thread_groups.rs` (durable writes, dead-PID stale temp sweep, durable rename+dir-sync on unreadable quarantine and audit rotation) and `artifacts/store_read.rs` (verified WAL truncate checkpoint + `artifacts.sqlite.pre-v4.bak` safety backup + post-lock/post-version-check temp sweep).
   - Wired `goat2-thread-store/src/index.rs` (`cards.sqlite.pre-rebuild.bak` on `SchemaMismatch`, `Corrupt`, and `Index::recreate` row-corruption rebuilds).
   - Wired `goat2-host-mcp-dispatch/src/mcp/extra_dispatch.rs`, `goat2-host-media-gen/src/library.rs`, `goat2-host-worktree/src/worktree/carry/pack_handoff/staging.rs`, `goat2-host-assets/src/appearance/store.rs`, and `goat2-host-service/src/update/activation.rs`.
   - Added `apps/desktop/src/updates/writeFileAtomic.ts` + `writeFileAtomic.test.ts` and wired `FileUpdateStorage.ts`, `updateInstallRecord.ts`, `updateCache.ts`, and `desktopUpdateBackend.ts` startup sweep.

## Verification Proofs
- RED -> GREEN `layer_invariants`: failed before `MOD-ACP-SPLIT` (missing `protocol`/`runtime` facades), passed after: `cargo test -p goat2-engine-acp --test layer_invariants` -> 2 passed, 0 failed.
- `cargo test -p goat2-host-kit durable_fs` -> 4 passed, 0 failed.
- `cargo test -p goat2-thread-store --lib fsutil` -> 3 passed, 0 failed.
- `cargo test -p goat2-thread-store --test index` -> 12 passed, 0 failed.
- `cargo test -p goat2-host-store` -> 112 passed, 0 failed (1 benchmark ignored).
- `cargo test -p goat2-host-engines engine::acp` -> passed, 0 failed.
- `cargo test -p goat2-host-assets appearance` -> 16 passed, 0 failed.
- `cargo test -p goat2-host-media-gen` -> passed, 0 failed.
- `cargo test -p goat2-host-worktree pack_handoff` -> 19 passed, 0 failed.
- `cargo test -p goat2-host-service update::activation` -> 18 passed, 0 failed.
- `cargo test -p goat2-host-core --lib only_a_refusal_marked_passing_runs_again` -> 1 passed, 0 failed.
- `cargo test -p goat2-host-mcp-dispatch pr_link` -> 1 passed, 0 failed.
- `node --test apps/desktop/src/updates/writeFileAtomic.test.ts apps/desktop/src/updates/FileUpdateStorage.test.ts apps/desktop/src/updates/updateCache.test.ts apps/desktop/src/updates/desktopUpdateBackend.leftovers.test.ts` -> 26 passed, 0 failed.
- `cargo fmt --all -- --check` -> exit 0.
- `cargo clippy -p goat2-engine-acp -p goat2-thread-store -p goat2-host-kit -p goat2-host-store -p goat2-host-engines -p goat2-host-assets -p goat2-host-media-gen -p goat2-host-worktree -p goat2-host-service -p goat2-host-core -p goat2-host-mcp-dispatch --all-targets -- -D warnings` -> exit 0.
- `pnpm run lint:oxlint -- -c .oxlintrc.json apps/desktop/src/updates/{writeFileAtomic,writeFileAtomic.test,FileUpdateStorage,updateInstallRecord,updateCache,desktopUpdateBackend}.ts` -> 0 warnings, 0 errors.
- `pnpm -r typecheck` -> exit 0.
- `python3 scripts/check-layers.py --manifests` -> `check-layers: ok, 63 crates, 0 without a layer, 0 layer violations`.
- `python3 scripts/check-frontend-layers.py` -> 0 new violations, 0 packages without a layer.
- `pnpm run check:ratchets` -> exit 0 (`host-core-internal-deps: 34/34`, `host-core-src-lines: 110327/110330`, `windows-readonly-sync: 0/0`, `rust-production-unwrap-expect: 1943/1943`, `crates-without-layer: 0/0`, `crate-layer-violations: 0/0`).
- **Dual C-Gate Review Round 1 (`d613641a94`)**:
  - Reviewer A: **PASS** (0 P0, 0 P1, 2 P2, 4 P3).
  - Reviewer B: **FAIL** (0 P0, 3 P1, 3 P2, 3 P3): (1) macOS `try_macos_fclonefileat` `O_NOFOLLOW` on `dst_dir` breaking symlinked dirs like `/tmp`, (2) macOS `try_macos_fclonefileat` `.write(true)` failing on read-only `0o444` sources, (3) `Store::open_reindexing` calling `index.recreate` unconditionally after `Index::open` already rebuilt and clobbering `cards.sqlite.pre-rebuild.bak`, plus P2 fail-closed unparseable-PID sweep, Windows `GetExitCodeProcess` fail-safe liveness, and `card_file.rs` temp filter.
  - All 3 P1s + all P2s + strict decimal PID parsing + retry/symlink regression tests fixed and re-verified green before C-Gate Round 2.
- NOT RUN: Native macOS APFS `fclonefileat` / `F_FULLFSYNC` and native Windows `FlushFileBuffers` / `MoveFileExW` execution (this workspace runs on Linux; Linux paths verified live, macOS/Windows branches verified by audit and compile-checked on their respective CI targets); `check:i18n` (no UI strings changed); full `cargo test --workspace`.
