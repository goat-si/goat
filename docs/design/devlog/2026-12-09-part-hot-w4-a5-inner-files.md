# PART HOT W4 lane A5: `Inner.files` sub-struct

## Goal
Lane A5 of [PART_HOT_W4.md](../../lanes/PART_HOT_W4.md) §2 and §8: move the 9 Files fields of `pub struct Inner`
(`crates/goat2-host-core/src/core/mod.rs`) into one `FilesState` owned by `core/host_files.rs`, with its one lock private
to that module. No behaviour change, no lock-order change, fence cluster (§1.3) stays flat.

## Baseline
- Base `origin/goat2` `b733e1df14` (A4 #4663 landed). `PART_HOT_W4_measure.py inner`: 108 fields, 45 Mutex/RwLock, 0 `pub`.

## Decisions
- Fields moved: `artifacts artifact_render artifact_updates artifact_write_order terminals terminal_token_secret assets
  uploads html_renders` (the script's Files tag), declared in their old relative order. Its one lock is
  `artifact_write_order`; it appeared in no `locks` pair before this slice.
- `FilesState` and `Inner.files` are `pub(crate)`: artifacts, terminals, assets and uploads are read from `artifacts`,
  `mcp`, `worktree`, `thread_actions` and `ws`, so those accessors are `pub(crate)`; `html_renders` (private before)
  is `pub(super)`. Accessors return references, so call sites read `inner.files.<field>()` with the same `.clone()`,
  `.as_ref()` or method call after it.
- Lock: `committed` in `crates/goat2-host-core/src/mcp/artifacts.rs` now calls
  `FilesState::with_artifact_write_order(f)`, which takes the lock with the same poison handling, runs the old write and
  publication inside it, and drops it when `f` returns, as the inline guard did.
- `FilesState::new(artifacts, terminals, terminal_token_secret, assets, uploads)` builds `artifact_render`,
  `artifact_updates`, `artifact_write_order` and `html_renders` with the old expressions. The five arguments are the
  locals `Host::open` already built, unchanged.
- Drop order: `files` sits where `assets` was (the last Files slot), so `assets` and `uploads`, which hold the only
  extra strong `store` reference among these fields, drop when they did. `artifacts`, `artifact_render` and
  `terminals` now drop a few fields later; none of the 9 has a `Drop` that reaches another `Inner` field (the terminal
  service holds the thread store weakly).
- `docs/lanes/PART_HOT_W4_measure.py`: the `files` handle is added to the Files tag. `scripts/ratchets.json` untouched.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w4_a5_inner_files` | PART_HOT W4 lane A5 | FilesState sub-struct | see PR |

## Verification Proofs
Observed on the code commit `61024023bd`:
- `PART_HOT_W4_measure.py inner`: 100 fields (108 - 9 + 1), 44 Mutex/RwLock (45 - 1), 0 `pub`.
- `PART_HOT_W4_measure.py locks`: 123 fns taking an Inner lock, 23 pairs, 15 cross-domain; the sorted output is
  identical to base (only the listing order of equal-count pairs moved).
- `cargo fmt --check` exit 0; `cargo clippy -p goat2-host-core -p goat2-host --all-targets --locked -- -D warnings` exit 0.
- `cargo test -p goat2-host-core --lib --locked`: 1445 passed, 0 failed, 3 ignored. `cargo test -p goat2-host --lib --locked`:
  109 passed, 0 failed.
- `pnpm check:ratchets` exit 0 (`host-core-inner-fields` 100 / 143, `host-core-inner-locks` 44 / 54, LOWERABLE, not lowered);
  `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- NOT RUN: `cargo test --workspace`, macOS/Windows builds (platform-neutral moves).
- Review: Grok 4.7 (read-only, one round) APPROVE, no P0/P1; its P3 (`terminal_token_secret()` only used in `core`) is
  fixed: the accessor is `pub(super)`. Clippy and `cargo test -p goat2-host-core --lib` were run again after it.
