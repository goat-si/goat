# Host & Pen Performance Fixes: Git Spawn Storm, Worktree `disk_usage` Bursts, and Pen 404 Relay Retry + `Core::view()` Contention

## Goal

Eliminate three live-profiled CPU and log-churn bottlenecks on `goat2` without weakening VCS accuracy, worktree removal safety, Pen security/fail-closed invariants, or relay failover:

1. **P0-3 Git Spawn Storm (`__posix_spawn` 7.0–12.6% host CPU):** Coalesce VCS watcher bursts (`LOCAL_DEBOUNCE` 80ms -> 300ms), batch `check-ignore --stdin` and `ls-files` for noisy directories, skip unnecessary `git submodule status --recursive` calls when no nested `.gitmodules` exists, and batch `for-each-ref --contains` checks per repository.
2. **P1-1 Worktree `disk_usage` CPU Bursts (32.9% CPU):** Reuse cached `Complete` disk-usage measurements within a 60-minute TTL when directory freshness stamps (`root` metadata + immediate entry count, `target`/`node_modules` metadata) and scoped `build-output-reclaim.json` have not changed, and pace heavy walks (`>2048` entries) with periodic yield/sleep slices.
3. **P2-1 Pen Dead 404/410 Relay Infinite Retry + `Core::view()` Mutex Contention (14.2%):** Distinguish permanent HTTP 404/410 upgrade refusals from transient errors with exponential backoff (`30s` -> `30m`) while preserving instant retry on `redial()`, config change, or manual `reconnect`, and move `Core::view()`, `Core::records()`, and normal-case `Core::fail_closed()` onto a dedicated leaf `RwLock`/atomic fast path off the `Hub` mutex.

## Baseline & Audit Evidence

- **Baseline commit:** `52ab93e2ca1a681db721e3935e989062940937d4` (`origin/goat2`, 2026-12-29).
- **Reported live profiling evidence (2026-12-29, `goat2-v0.1.2-nightly.20261229.1`, reported in lane dispatch):**
  - P0-3: 28+ git/gh spawns in 5s (`10x for-each-ref --contains`, `4x ls-files -s -z`, `2x submodule status --recursive`, `3x gh`), 115/299 samples in `vcs_broadcaster`.
  - P1-1: 475 `getattrlistbulk` + 279 `open` samples; `measure_for_report` bypassed cached `Complete` entries and walked up to 1M entries/15s across 20+ worktrees.
  - P2-1: 14,191 dead-404 relay retries generating 2.7 MB daemon logs, DNS/TLS churn, and blocking-pool thread flapping (`5 <-> 13`); 38/267 mutexwait samples in `Core::view()`.
- **Code audit findings (observed in baseline `52ab93e2ca`):**
  - `crates/goat2-host-forge/src/forge/vcs_broadcaster_loops.rs:43`: `LOCAL_DEBOUNCE` was `80ms`.
  - `crates/goat2-host-forge/src/forge/vcs_noisy_policy.rs:231,252,571`: spawned `check-ignore` + `ls-files` sequentially per candidate noisy directory on subscribe and on every `.git/index`/`.gitignore` change.
  - `crates/goat2-host-worktree/src/worktree/removal.rs:155`: ran `git submodule status --recursive` even when no nested `.gitmodules` existed.
  - `crates/goat2-host-worktree/src/worktree/inventory_core.rs:823` & `cleanup_core.rs:645-682`: ran per-worktree `git for-each-ref --contains <head>` for every unpushed worktree head not matching a branch tip.
  - `crates/goat2-host-worktree/src/worktree/disk_usage.rs:394,456,527`: 10m TTL, `measure_and_remember` skipped cached `Complete` entries unless waiting on an in-flight walk, and unpaced tight walk loops in `portable_walk` / `disk_usage_macos.rs`.
  - `crates/goat2-pen-net/src/uplink.rs:416` & `limits.rs:42`: HTTP 404/410 retried on the transient `500ms..30s` schedule indefinitely.
  - `crates/goat2-pen-node/src/runtime/core.rs:235,345` & `hub.rs`: `Core::view()`, `Core::records()`, and `Core::fail_closed()` (polled on every uplink task poll) contended on `Hub`'s `Mutex<HubState>` against `publish_snapshot`, `admit`, `release`, and `mark_seen`.

## Decisions

1. **Keep `crates/goat2-host-core/src` untouched (`+0L`) and add zero new Cargo dependencies or `Command::new` sites:** All improvements live in the pure-logic crates (`goat2-host-forge`, `goat2-host-worktree`, `goat2-host-worktree-runtime`, `goat2-pen-net`, `goat2-pen-node`) using `std::sync::{RwLock, atomic}` and existing `Git::run`.
2. **Preserve Go Pen conformance constants verbatim:** `MIN_BACKOFF` (`500ms`) and `MAX_BACKOFF` (`30s`) remain unchanged in `crates/goat2-pen-net/src/limits.rs`; new Rust-side constants `PERMANENT_HTTP_MIN_BACKOFF` (`30s`) and `PERMANENT_HTTP_MAX_BACKOFF` (`30m`) handle `DialError::Http { status: 404 | 410 }` only.
3. **Preserve fail-closed and watcher ordering invariants (strengthened in C-Gate R1 -> R2):**
   - `cleanup_core::commits_saved` checks `with_ahead` before short-circuiting on `repo.uncontained` whenever `repo.not_on_remote` is `None`.
   - `disk_usage::cached` checks the cache map before doing fs stat I/O; `measure_for_preview` delegates to `measure_for_report` on `spawn_blocking`; stale cache entries are evicted on `in_flight` claim; `build_reclaim` skips atomic rewrites of `build-output-reclaim.json` when serialized bytes are unchanged.
   - `HubState::notify_view_watchers` runs strictly after `wire_closes().begin()` and `hub.publish_view_snapshot(...)` under `hub.lock()`.

## Active Branches/SHAs

| Branch | Scope | Tip SHA (date) |
|---|---|---|
| `goat/8f58463f` (from `origin/goat2` `52ab93e2ca`) | Implementation commit | `5336bd4177714f120f7a7b727566089375c2e20b` (2026-12-29) |
| `goat/8f58463f` | C-Gate R1 review fixes (verified PASS in R2) | `36f3a7831161d1989f1fd3c9f97d89a8da2b0cae` (2026-12-29) |

## Verification Proofs

Observed on `36f3a7831161d1989f1fd3c9f97d89a8da2b0cae` (all exit code 0):

- `cargo fmt --all --check` -> PASS
- `cargo clippy --locked --tests -p goat2-pen-net -p goat2-pen-node -p goat2-host-worktree -p goat2-host-worktree-runtime -p goat2-host-forge -- -D warnings` -> PASS (0 warnings)
- `cargo test --locked -p goat2-pen-net --test net_conformance --test net_timers --lib` -> PASS (49 lib + 6 conformance + all timer tests including 404/410 30s..30m backoff & redial wake + 503 fast backoff)
- `cargo test --locked -p goat2-pen-node --lib` -> PASS (325 passed, including `runtime::hub::tests::published_view_records_and_fail_closed_fast_path_do_not_block_on_hub_mutex`)
- `cargo test --locked -p goat2-pen-node --test failclosed --test p2c_links --test p2c_recovery` -> PASS
- `cargo test --locked -p goat2-host-worktree --lib disk_usage` -> PASS (14 passed, including `measure_for_report_reuses_complete_cache_until_dir_or_reclaim_changes` and `heavy_walk_paces_periodically_without_losing_accuracy`)
- `cargo test --locked -p goat2-host-worktree --lib cleanup_core::tests` -> PASS (20 passed, including `batched_for_each_ref_checks_avoid_per_worktree_contains_spawns` and `commits_saved_checks_remote_when_not_on_remote_is_missing_even_if_uncontained`)
- `cargo test --locked -p goat2-host-worktree --lib the_main_tree_a_subfolder_a_symlink_or_submodules_are_never_moved` -> PASS (verifies `submodule status --recursive` skipped without nested `.gitmodules`)
- `cargo test --locked -p goat2-host-worktree-runtime --lib build_reclaim` -> PASS (54 passed, 1 ignored)
- `cargo test --locked -p goat2-host-worktree-runtime --lib the_plan_reads_each_repository_once` -> PASS (`<= 4` git calls)
- `cargo test --locked -p goat2-host-forge --lib vcs_broadcaster` -> PASS (17 passed, including `batched_noisy_dir_policy_resolves_many_dirs_in_two_git_spawns_and_debounce_is_bounded`)
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS (`discipline: 0 finding(s)`)
- `pnpm check:parity` -> PASS (`surface parity: 0 finding(s)`, `client parity pairs: 0 finding(s)`)
- Independent Code C-Gate review: Round 1 FAIL (1 P1, 4 P2, 2 P3) -> all resolved in `36f3a78311` -> Round 2 **PASS** (0 P0/P1/P2).
- `git diff origin/goat2..HEAD -- crates/goat2-host-core/src | wc -l` -> `0` (`+0L`).

NOT RUN: macOS-specific `disk_usage_macos.rs` `getattrlistbulk` / QoS runtime tests (Linux build host; verified via code inspection and portable walk parity); `vault_fence_starts` (zero `Command::new` lines added or removed in diff); full workspace `cargo test --workspace` (scoped to affected crates per Stage 1 / lane policy).

## Open Gaps

None blocking merge. Coordinator integrates the verified bundle onto `goat2` via Stage 2 Batch/Train (`ci:train`) and runs macOS tests on macOS CI runners to exercise `disk_usage_macos.rs` `Pacer` integration.
