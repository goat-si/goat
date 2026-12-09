# PART_HOT W3-3: split goat2-contracts mcp_ops.rs

## Goal
Split the largest production file over 1000 lines in `crates/goat2-contracts/src` into cohesive
submodules of at most 1000 lines each, with no wire, schema or public API change.

## Baseline & Audit Evidence
- Baseline `origin/goat2` at `4c0fdc7cf93` (observed 2026-12-10).
- `subscribe.rs` is already split into `subscribe/`; the largest file over 1000 lines is
  `crates/goat2-contracts/src/mcp_ops.rs` at 3391 lines (observed with `wc -l`).
- `lib.rs` declares `pub mod mcp_ops;` and `pub use mcp_ops::*;`, so both `crate::mcp_ops::X` and
  `crate::X` paths are public API (observed).
- The file has no inline tests; no open PR against `goat2` touches it (observed with `gh pr list`).
- `docs/PROVENANCE.md` cites `crates/goat2-contracts/src/mcp_ops.rs` by path (observed).

## Decisions
- Keep `mcp_ops.rs` as the parent module file so PROVENANCE citations stay valid; the parts live in
  `crates/goat2-contracts/src/mcp_ops/`.
- Eight private submodules (`thread_start`, `launch`, `launch_input`, `review`, `scalars`,
  `worktree`, `organize`, `thread_search`), each `use super::*;` and glob re-exported by the parent.
  No item changed visibility; shared private decode helpers stay in the parent.
- Code was moved verbatim by line range (a script asserted every original line landed exactly once);
  each `macro_rules!` moved with its only callers.
- `scripts/ratchets.json` is left untouched (PR #4959 owns the `rust-file-lines-over-1000` ceiling).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w3-3-contracts-mcp-ops-split` | W3-3 lane | mcp_ops.rs split | see PR (2026-12-10) |

## Verification Proofs
On the split tree over `4c0fdc7cf93` (observed 2026-12-10):
- `cargo test -p goat2-contracts` -> all suites ok, 0 failed.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` -> ok, `git status` shows
  no change outside the split: generated TS bindings and JSON schemas are byte-identical.
- `cargo clippy -p goat2-contracts --tests -- -D warnings` -> clean.
- `cargo check --workspace --all-targets --locked` -> ok, 0 warnings.
- `cargo fmt --all --check` -> ok.
- `pnpm check:ratchets` -> pass; `rust-file-lines-over-1000` 218 / 219 (219 / 219 at baseline).
- `python3 scripts/v1-lift.py --check` -> 0 problems.

## Open Gaps
None for this slice.
