# PART HOT W4 lane A8: `Inner.forge` sub-struct

## Goal
Lane A8 of [PART_HOT_W4.md](../../lanes/PART_HOT_W4.md) §2 and §8, the last slice of Stage A: move the 18 Forge fields of
`pub struct Inner` (`crates/goat2-host-core/src/core/mod.rs`) into one `ForgeState` owned by `core/host_forge.rs`,
with its eight locks private to that module. No behaviour change, no lock-order change, fence cluster (§1.3) stays flat.

## Baseline
- Base `origin/goat2` `54d2a982b9` (A7 #4669 landed). `PART_HOT_W4_measure.py inner`: 78 fields, 37 Mutex/RwLock, 0 `pub`.

## Decisions
- Fields moved (the script's Forge tag): `repository_keys storage_cleanup worktree_snapshots workspace_strategies
  workspace_extras preparations worktree_adoption_started checkpoints forge pr_watch_lock pr_sync_policy pr_watch_cache
  pr_watch_reads pr_watch_flushing projects project_clones project_scripts adoption_done` (`adoption_done` stays
  `#[cfg(test)]`), declared in their old relative order. Locks: `workspace_strategies`, `workspace_extras`,
  `preparations`, `pr_watch_lock`, `pr_sync_policy`, `pr_watch_cache`, `pr_watch_reads`, `pr_watch_flushing`.
- The old `Inner.forge` (`Arc<ForgeHost>`) is the private field `host`, reached as `inner.forge.host()`; the handle keeps
  the name `forge`.
- The seven std locks get `lock_<name>()` accessors returning the `LockResult<MutexGuard>` that `.lock()` returned, so
  every caller keeps its `.expect(..)` / `.unwrap()` / `.unwrap_or_else(into_inner)` and its guard scope.
  `pr_watch_lock` becomes `lock_pr_watch().await` (the tokio guard) and `try_lock_pr_watch()` (`try_lock()`, used by
  `core/actor/accept.rs` and tests). Every `let _lock = ...` / `_watch_guard` binding is unchanged, so the documented
  orders hold: `core/host_publish.rs` still takes `pr_watch_lock` -> `publish_order(id)` -> `approval_values` ->
  `forge.thread_prs_save_lock` -> `store` -> `pr_watch_cache`, and `core/pr_watch.rs` still takes the caller's run fence
  before `pr_watch_lock`.
- Plain fields are reference accessors; `worktree_adoption_started()` is `pub(super)` (only `core/host_open.rs`), the
  rest `pub(crate)`. `impl Drop for Inner` calls `self.forge.project_clones().shutdown()` as before.
- `ForgeState::new(&opts.data_dir, checkpoints, forge, pr_watch_cache, projects, project_clones, project_scripts)` sits at
  the place of `storage_cleanup`, the first Forge field in the `Inner` literal, so the one initialiser that does work
  (`SnapshotStore::new`) runs where it ran; the rest are `Default`/`Mutex::new` or locals `Host::open` built before
  the literal.
- Drop order: `forge` sits where `checkpoints` was. `ForgeHost` (its helper backend retires the helper on drop) and
  `CheckpointService` drop where they did. `Projects` (its `OwnerLock` releases `projects.json`) and the project
  trackers now drop just before `files`, `signin_links` and `providers` instead of after; `repository_keys`,
  `storage_cleanup`, `worktree_snapshots`, the workspace maps and `preparations` (detached `JoinHandle`s) drop later.
  None of these depends on the fields it moved past.
- `docs/lanes/PART_HOT_W4_measure.py`: unchanged; `forge` is already in the Forge tag. `scripts/ratchets.json` untouched
  (the W4 ratchets are lowered in one sweep after A8).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w4_a8_inner_forge` | PART_HOT W4 lane A8 | ForgeState sub-struct | see PR |

## Verification Proofs
Observed on the code commit (see PR head):
- `PART_HOT_W4_measure.py inner`: 61 fields (78 - 18 + 1), 29 Mutex/RwLock (37 - 8), 0 `pub`. Stage A target reached.
- `PART_HOT_W4_measure.py locks`: 75 fns taking an Inner lock, 20 pairs, 15 cross-domain. Against base, the only
  differences are the two Forge-internal pairs `pr_watch_lock + pr_watch_reads` (`core/pr_watch/reads.rs`) and
  `preparations + workspace_extras` (`core/actor/preparation.rs`), whose locks are no longer `Inner` fields; those
  functions take them in the same order. The 15 cross-domain pairs are identical (sorted diff empty).
- `cargo fmt --check` exit 0; `cargo clippy -p goat2-host-core -p goat2-host --all-targets --locked -- -D warnings` exit 0.
- `cargo test -p goat2-host-core --lib --locked`: 1445 passed, 0 failed, 3 ignored. `cargo test -p goat2-host --lib --locked`:
  109 passed, 0 failed.
- NOT RUN: `cargo test --workspace`, macOS/Windows builds (platform-neutral moves).
