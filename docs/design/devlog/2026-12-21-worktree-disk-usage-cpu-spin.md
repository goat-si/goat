# Worktree disk-usage walk CPU spin (P0-1, lane L1)

## Goal

The host stops spending its CPU on repeated walks of pnpm worktrees. A worktree or build-output
folder that is too large for an inventory's budget is walked at most once per ten minutes, the walk
is cheaper on macOS and runs at background QoS there, and every walk can be traced to its caller in
host.jsonl.

## Baseline & Audit Evidence

- Base: `origin/goat2` `2da68aee7d` (2026-12-21).
- Reported (origin thread, 2026-12-21): live profile of a Nightly host on macOS, one blocking thread
  held 80% of samples over 3 s (1,108 `fstatat`, 439 `getattrlist`, 272 `open`) walking
  `node_modules/.pnpm`.
- Inferred from code at `2da68aee7d`:
  - `crates/goat2-host-worktree/src/worktree/disk_usage.rs:58-108`: one lstat per entry, and on
    macOS one `getattrlist(ATTR_CMNEXT_PRIVATESIZE)` per file (`:166-201`).
  - `disk_usage.rs:239-265`: a cached out-of-time result was reused only when the new caller's
    remaining budget was no larger than the cached one; with equal budgets the outcome depended on
    microseconds, and the cleanup report (15 s) always restarted the walk.
  - `disk_usage.rs:286-301`: `measure_and_remember` never returned a cached complete size unless it
    had waited for another walk (callers use `cached()` first for that).
  - `crates/goat2-host-worktree/src/worktree/build_artifacts.rs:229-239`: `measure_folders` called
    the uncached `measure` on `node_modules` and `target` on every inventory (`scan_many`, 1 s).
  - `crates/goat2-host-core/src/worktree/inventory.rs:114-125`: each `list_worktrees` spends up to
    1.5 s on sizes plus 1 s on build output, on threads the host runs at user-initiated QoS
    (`crates/goat2-host/src/main.rs:14-19`).

## Decisions

- A walk that gave no answer (out of time, too many entries, unreadable folder) is remembered for
  `CACHE_FOR` (10 min) and returned to every caller whatever its bounds, including the cleanup
  report. Not-a-folder is not cached (one lstat). Unreadable was added beyond the brief: it costs a
  walk up to the bad folder each time, the same way.
- A caller of `measure_and_remember` still gets a fresh walk when the cached answer is complete
  (unchanged); the inventory paths ask `cached()` first.
- `forget(root)` also forgets folders measured inside `root` (`node_modules`, `target`).
- macOS walker in `disk_usage_macos.rs`: `getattrlistbulk` per folder with returned-attributes
  bitmap, name, device, object type, file id, folder alloc size, file link count, file alloc size
  and `ATTR_CMNEXT_PRIVATESIZE`. Entries are parsed by the returned bitmap (no
  `FSOPT_PACK_INVAL_ATTRS`), so a missing attribute shifts nothing. `ATTR_CMN_ERROR` is not asked
  (origin, 2026-12-21): an entry without its type or device ends the walk as unreadable. Folders are
  opened `O_DIRECTORY | O_NOFOLLOW` and an fstat drops a folder that is a mount point. `ENOTSUP` or
  `EINVAL` falls back to the portable walk from the start.
- macOS QoS: `qos::Background` reads the thread's class, sets background, and restores the old
  class on drop (unspecified becomes default, since unspecified cannot be set).
- One `tracing::info!` per walk and per remembered no-answer result: `root`, `caller`
  (`inventory.size`, `inventory.buildArtifacts`, `cleanup.report`, `buildArtifacts.clean`),
  `entries`, `elapsed_ms`, `result` (`complete`, `out_of_time`, `too_many_entries`, `unreadable`,
  `not_a_folder`, `cache_hit` with `cached` naming the remembered result) and `bytes`. A cached
  complete size served by `cached()` logs nothing.
- `inventory.rs` and `cleanup_run/mod.rs` needed no change: the caller tags are set where they call
  in, inside `goat2-host-worktree`.
- Known trade-off: a root whose walk started late in an inventory's budget and ran out of time
  shows no size for up to ten minutes, and the cleanup report then has no bytes for it.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `perf/worktree-disk-usage-getattrlistbulk-and-cache` | L1 | disk_usage, build_artifacts | `9fb71c1657` failing-first tests; fix commit follows (2026-12-21) |

## Verification Proofs

- Failing first, on `9fb71c1657` (tests only):
  `cargo test --locked -p goat2-host-worktree --lib -- disk_usage build_artifacts` -> 13 passed,
  6 failed (`two_inventories_walk_a_root_over_budget_once` 2 walks vs 1,
  `a_build_folder_over_budget_is_not_rewalked_by_the_next_scan` 2 vs 1,
  `repeated_scans_measure_build_output_once` 2 vs 1, `an_out_of_time_result_is_reused_for_any_budget_until_forgotten`,
  `a_too_many_entries_result_is_reused_for_any_limit_until_forgotten`,
  `forgetting_a_worktree_forgets_its_measured_folders`).
- With the fix (Linux x86_64): the same command -> 19 passed, 0 failed.
- `cargo fmt --all -- --check` -> exit 0.
- `cargo clippy --locked -p goat2-host-worktree -p goat2-host-worktree-runtime -p goat2-host-core --all-targets -- -D warnings` -> exit 0.
- `cargo test --locked -p goat2-host-worktree -p goat2-host-worktree-runtime` -> goat2-host-worktree
  333 passed; goat2-host-worktree-runtime 72 passed, 1 failed, 1 ignored. The failure
  (`removal_tests::a_resend_restores_a_removed_worktree_from_its_branch_and_runs_there`, "engine start
  failed: spawn codex: the working folder cannot be used on this machine") fails the same way on
  untouched `origin/goat2` `b7f18f97f8` on this machine, so it predates this branch.
- macOS type check: `cargo clippy --target aarch64-apple-darwin --all-targets -- -D warnings` on a
  scratch crate that includes `disk_usage.rs` (and so `disk_usage_macos.rs` and the tests) against
  the official `rust-std-1.95.0-aarch64-apple-darwin` -> exit 0; a planted type error in
  `disk_usage_macos.rs` was reported, so the module is compiled.
- Rust ratchet analyzers (`analyzeRustSource` from `scripts/lib/ratchet-source.ts`) on every changed
  Rust file -> no findings; `goat2-host-core` is unchanged.
- NOT RUN: macOS tests (`the_bulk_walk_agrees_with_the_portable_walk`,
  `an_apfs_clone_counts_only_the_bytes_it_owns`,
  `a_walk_runs_at_background_qos_and_gives_the_thread_its_class_back` and the rest on APFS); the
  origin verifies them with the macOS CI job on the PR.
- NOT RUN: full `node scripts/check-ratchets.ts` (needs the web app's packages; `pnpm install` is
  gated by `scripts/disk-preflight.sh`, which exits 1 on this machine because kache and the OpenSSL
  headers are missing).
- NOT RUN: Windows build, live host profile after the fix.

## Open Gaps

1. Run the macOS tests (CI job on the PR) and a live profile of the host on a machine with large
   pnpm worktrees to confirm the CPU drop.
2. `build_artifacts::count_dsyms` still walks `target` up to four levels on every inventory
   (bounded at 200,000 entries); cache it if profiles still show it.
