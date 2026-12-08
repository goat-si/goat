# Split goat2-engine-acp items.rs into topic modules (R4-SPLIT-ACP-ITEMS)

## Goal
Split `crates/goat2-engine-acp/src/items.rs` (4793 lines, the longest production Rust file in the repo) into
cohesive submodules under `crates/goat2-engine-acp/src/items/` with zero behavior change, and lock the gain
into the `rust-file-lines-over-1000` ratchet.

## Baseline & Audit Evidence
- Baseline `origin/goat2` `e81095cfb4` (observed): `items.rs` 4793 lines, about 2855 production lines plus a
  1940-line `#[cfg(test)] mod tests`; the `impl TurnProjector` block alone about 1030 lines.
- Observed: `node scripts/check-ratchets.ts` on the baseline reports `rust-file-lines-over-1000` 246 / 247 (an
  earlier split had not lowered the ceiling), so lowering by one would leave slack that hides this split.
- Observed: no `#[cfg(...)]` other than `cfg(test)` in the file; no script or check reads the file by path
  (only provenance and design docs name it, and those rows still describe module `items`).

## Decisions
- Lines were moved verbatim by original line range; doc comments and attributes travel with their item.
  Layout: `items/mod.rs` (module docs, `ToolItemType`, `ToolState`, re-exports), `tool_text.rs` (command, path
  and output text), `diff.rs` (line counts, unified hunks), `body.rs` (finished and started tool bodies, images,
  `tool_status`), `segments.rs` (message segments, `MarkdownScan`), `projector/mod.rs` (`Hooks`,
  `TurnProjector` struct, constructors, item helpers, tool writing), `projector/updates.rs` (`apply`, notices,
  proposed plans, `finish`, content text helpers), `projector/background.rs` (background task tracking),
  `tests.rs` (the test module, dedented, its own imports).
- Public and crate paths are unchanged through `pub use` / `pub(crate) use` in `items/mod.rs`
  (`crate::items::{TurnProjector, ToolState, tool_body, ...}` resolve as before).
- Items that were private to `items` and are now reached across sibling modules are `pub(super)` (reach: `items`
  and its descendants, the old file boundary). `after_tool_update` and `injected_user_text` are `pub(super)` in
  `projector/background.rs` (reach: `projector`, narrower than before). No trait or new abstraction.
- Ratchet `rust-file-lines-over-1000` lowered 247 -> 245, the measured count after the split, so the split is
  actually locked in (247 -> 246 would leave one file of slack).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_r4_split_acp_items` | r4 split-acp-items lane | items.rs module split | see PR (2026-12-08) |

## Verification Proofs
See the PR body for the commands run on the exact head. Line-multiset comparison of the original file against
the new tree (whitespace and `pub(super) ` normalized): residual is only `use`/`mod` lines, two
`impl TurnProjector {` wrappers and rustfmt rewraps.

NOT RUN: Windows and Linux builds (only macOS compiled; the file has no platform `cfg`, so every OS compiles the
same code); `cargo test --workspace`.
