# Split host-core core/mod.rs and host-mcp mcp/mod.rs (R3-SPLIT-HOST-CORE-MCP-MOD)

## Goal
Split the two largest production Rust modules in the host crates into cohesive sibling modules with zero
behavior change, so each `mod.rs` becomes a lean wiring module and incremental rebuilds touch smaller files.

## Baseline & Audit Evidence
- Baseline `8a2bd3f997` (observed): `crates/goat2-host-core/src/core/mod.rs` 4417 lines,
  `crates/goat2-host-mcp/src/mcp/mod.rs` 4798 lines; ratchet `rust-file-lines-over-1000` ceiling 250.
- Inferred from reading code: the core bulk is one `impl Host` block (about 2600 lines); the MCP bulk is
  `impl Service` whose `call_inner` alone is about 1750 lines of linear `if path == ... { return ...; }`
  checks with `return` inside two large `match path` blocks.

## Decisions
- Lines were sliced verbatim from the original by line range (doc comments and attributes travel with
  their item); `impl Host`/`impl Service` segments are rewrapped in `impl` blocks in the new files.
- Items that were private in `core`/`mcp` and are now in a child module are `pub(super)` (same reach:
  the parent module and its descendants) and re-imported in `mod.rs`; public and crate paths are kept by
  `pub use`/`pub(crate) use`. `ListenSessionTracker` (was `pub(super)` in `mcp`, whose parent is the
  crate root) is `pub(crate)` in its file with a `pub(super) use` re-export.
- `Service::call_inner` stays whole in `mcp/call_pipeline.rs` (about 1760 lines): splitting its body would
  turn early returns into propagated results, a control-flow change outside a pure move.
- Two doc lines that sat on the wrong function were reattached verbatim to the function they describe
  (`child_interaction_mode`, `admit_start`).
- Source-path consumers updated: the memory-settings call-site pin in `crates/goat2-host-core/src/dev_import.rs`
  now names `core/host_open.rs`; `scripts/lib/ratchets-prompt-budget.ts` reads `CORE_SIGNATURE_PATHS` from
  `mcp/listing.rs` and its item regex accepts `pub(...)`. Ratchet `rust-file-lines-over-1000` lowered 250 -> 247.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_split_host_core_mcp_mod` | split-host-core-mcp lane | core + mcp module split | see PR (2026-12-08) |

## Verification Proofs
Observed on the rebased branch (base `4440a1830d`):
- `cargo clippy --locked -p goat2-host-core -p goat2-host-mcp --all-targets -- -D warnings` -> exit 0.
- `cargo test --locked -p goat2-host-core --lib` and `cargo test --locked -p goat2-host-mcp --lib` -> 0 failed.
- `cargo fmt --check` (both crates) -> exit 0; `node scripts/check-ratchets.ts` -> exit 0
  (`rust-file-lines-over-1000` 247/247, `prompt-budget` 18846/18846 unchanged);
  `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings; `python3 scripts/check-layers.py --manifests` -> ok.
- Line-multiset comparison of the original `mod.rs` against `mod.rs` plus the new files (whitespace and
  `pub(super)`/`pub(crate)` normalized): residual is only `mod`/`use` lines, `impl` wrappers and rustfmt rewraps.
- Independent review (Codex gpt-6.1-terra, xhigh): no P0/P1; it compared each original range in order.

NOT RUN: Windows or macOS build of the two crates (only Linux compiled; every item still private in a new
file has no reference outside it, so no `cfg(windows)` caller can hit a privacy error); `cargo test --workspace`.

## Open Gaps
- P3: `crates/goat2-host-mcp/src/mcp/call_pipeline.rs` is still over 1000 lines; splitting `call_inner` needs a
  deliberate refactor of its pre-key checks into helpers with its own tests.
