# Devlog — P1 Code Mode `goat.withBudget` & Host Storage Disk Breakdown / TOCTOU-Safe Bounded Cleanup

- **Date:** 2026-12-20
- **Branch:** `feat/ade-code-mode-with-budget-and-toctou-storage-cleanup`
- **Base:** `origin/goat2` (`a468adbc3`)
- **Work Class:** C4 (sandbox runtime budget contract + TOCTOU-safe filesystem cleanup)

## Summary

Implemented two disjoint P1 upgrades following P → A → B → C → D discipline:

1. **Code Mode (`goat_run` / `code.run`) `goat.withBudget(...)` & typed `BudgetExceeded` guard** (`crates/goat2-screen-cell`, `crates/goat2-host-skills`):
   - Added frozen `goat.withBudget({ maxCalls?, maxWallMs?, maxBytes? }, fn)` and `goat.BudgetExceeded` (`extends GoatError`, enumerable `{ code: "budget_exceeded", resource: "calls" | "wall_ms" | "bytes", limit, used, retryable: false, effectStarted, nothingSent }`) in `crates/goat2-screen-cell/src/goat_prelude.js`.
   - Enforced strict lowering-only ceilings against both parent scopes and outer host cell limits (`callsPerCell`, `cellWallMs`, `returnBytes`); attempting to raise any ceiling is refused before executing `fn` (`code: "invalid_argument"`, `reason: "budget_exceeds_parent"`, `nothingSent: true`).
   - Added monotonic `Instant` cell timing (`Bridge.cell_start`) and native `__goatBudgetState()` in `crates/goat2-screen-cell/src/protocol/{mod,engine,evaluate}.rs`, plus wire `deadlineMs` clamping (`<= b.deadline_ms`).
   - Passed a lexically bound frozen scoped handle to `fn(scoped)` for isolated concurrent `Promise.all` branches while keeping single-branch sequential ambient `goat.*` ergonomics and failing closed (`ambiguous_concurrent_budget_scope`) on concurrent ambient overlap.
   - Charged `goat.parallel` calls atomically pre-dispatch and drained dispatched calls via `Promise.allSettled` so catching `BudgetExceeded` never leaves `unawaitedCallIds` or poisons the cell.
   - Documented `goat.withBudget` and `goat.BudgetExceeded` concisely in `CODE_MODE_SKILL_MD` (`crates/goat2-host-skills/src/skills/builtin/guides.rs`) with zero resident `prompt-budget` ratchet growth.

2. **Host Storage Disk Breakdown & TOCTOU-Safe Bounded Cleanup** (`crates/goat2-host-diagnostics`, `crates/goat2-host-cli`, `crates/goat2-host` facade untouched at `+0L`):
   - Added reusable `StorageBreakdownService` in `crates/goat2-host-diagnostics/src/storage_breakdown/` (`mod.rs`, `unix.rs`, `unix_cleanup.rs`, `fallback.rs`, `tests.rs`), re-exported from `crates/goat2-host-diagnostics/src/lib.rs`.
   - `disk_usage_breakdown(...)` reports logical bytes across four explicit categories (`thread_dbs_wal`, `attachments_blobs`, `managed_worktrees`, `scratch_caches`) plus per-thread DB/WAL vs blob attribution without double counting or following symlinks/reparse points/mount crossings.
   - `bounded_cleanup(...)` confines cleanup exclusively to proper descendants beneath managed scratch/cache sub-roots (`<data_dir>/{tmp,temp,cache,caches,scratch}` and validated `<cache_root>/{scratch,derived,cache,tmp}`), uses Linux `SYS_openat2` (`RESOLVE_NO_SYMLINKS | RESOLVE_NO_XDEV`, fail-closed on `ENOSYS`/`EPERM`/`EXDEV` with no `openat` downgrade) and macOS `openat(O_NOFOLLOW)` + `fstatfs` `MountIdentity`, and fails closed on non-Unix platforms.
   - Quarantines targets via `renameat`, performs full post-quarantine dirfd verification (nested symlinks, case-insensitive protected thread/DB/WAL/lock names, active thread IDs, recursive non-blocking `flock(LOCK_EX | LOCK_NB)`, cumulative `max_entries`/`max_files`/`max_bytes`/`max_depth`), restores non-destructively via `linkat` / `renameat2(RENAME_NOREPLACE)` / `renameatx_np(RENAME_EXCL)` / `.storage-kept-<uuid>` fallback on pre-unlink refusal, and unlinks bottom-up via `unlinkat`.
   - Wired read-only `goat2 storage breakdown [--cache-dir <path>]` across `args.rs`, `args/storage.rs`, `domains/storage_cmd.rs`, and `output.rs` (rejecting `--days`, `--dry-run`, `--yes`).

## Independent Reviews

- **Phase A (A-Gate) — `antigravity/gemini-4-neon` (`thought_level: high`):** Caught 3 P0 and 6 P1 pre-build hazards (QuickJS `PromiseHookType::{Before,After}` omission on `await` continuations, `goat.parallel` `unawaitedCallIds` drain + double-charge prevention, Linux `openat2` no-downgrade confinement, non-destructive `linkat`/`renameat2(RENAME_NOREPLACE)` rollback, recursive post-quarantine `flock`, and 4-file CLI parity). All incorporated before implementation.
- **Phase C (C-Gate) — `antigravity/gemini-4-neon` (`thought_level: high`):**
  - Round 1 caught 1 P1 microtask-ordering escape around `__goatSameTurnSiblingOf` plus 3 P2/P3 polish items (closed `scoped.notify`, symlink `cache_root` `Partial` status, post-quarantine `is_dir` check).
  - Round 2 (`APPROVED`) verified all 4 fixes and regression tests on `fe91b8970`.

## Verification Evidence

- `cargo fmt --check` — PASS (exit 0)
- `cargo test --locked -p goat2-screen-cell --test goat_run` — 24 passed, 0 failed
- `cargo test --locked -p goat2-host-diagnostics storage_breakdown` — 8 passed, 0 failed
- `cargo test --locked -p goat2-host-skills builtin` — 31 passed, 0 failed
- `cargo test --locked -p goat2-host-cli storage` — 6 passed, 0 failed
- `cargo clippy --locked -p goat2-screen-cell -p goat2-host-diagnostics -p goat2-host-skills -p goat2-host-cli --all-targets -- -D warnings` — 0 warnings, 0 errors
- `node scripts/check-discipline.ts origin/goat2 HEAD` — 0 findings
- `pnpm check:ratchets` — PASS (exit 0; zero ratchet increases: `rust-file-lines-over-1000` 133/134, `rust-production-unwrap-expect` 1902/1943, `file-lines-over-1000` 0/0, `goat2-host-src-lines` 14326/14339, `prompt-budget` 15119/15129)
- `git diff --stat crates/goat2-host/` — empty (`+0L`)
- `NOT RUN:` Full workspace test sweep (per focused-local-tests directive); Windows/macOS native runtime execution (Linux x86_64 host; non-Unix and macOS code paths verified via static review and cfg-gated structure).
