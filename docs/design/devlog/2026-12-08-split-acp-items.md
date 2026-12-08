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
Observed on code head \`5040b6181a\` (macOS arm64; this Mac's Command Line Tools linker rejects the MacOSX27 SDK
stubs, so cargo ran with \`SDKROOT\` set to the installed MacOSX26 SDK for each command; no config changed):
- \`cargo test -p goat2-engine-acp -- --skip timeout_kills_grandchild_process_group\` -> exit 0, 28 test binaries,
  852 passed, 0 failed; all 44 \`items::tests\` (44 before the split, 44 after) pass.
- \`cargo clippy -p goat2-engine-acp --all-targets --locked -- -D warnings\` -> exit 0; \`cargo fmt --check\` -> exit 0.
- \`cargo rustdoc -p goat2-engine-acp --lib -- --document-private-items\` -> no warning in \`src/items/\` (three
  links the move broke were qualified).
- \`pnpm run check:ratchets\` -> exit 0, \`rust-file-lines-over-1000\` 245 / 245.
- \`node scripts/check-discipline.ts origin/goat2 HEAD\` -> 0 findings (the moved \`too_many_arguments\` allow carries
  a \`discipline-allow\` marker).
- Line-multiset comparison of the original file against the new tree (whitespace and \`pub(super) \` normalized):
  residual is only \`use\`/\`mod\` lines, two \`impl TurnProjector {\` wrappers and rustfmt rewraps.
- Independent review (Codex gpt-6.1-terra, xhigh): PASS, no P0/P1; its one P2 (broken doc links) is fixed.

NOT RUN: Windows and Linux builds (only macOS compiled; the file has no platform \`cfg\`, so every OS compiles the
same code); \`cargo test --workspace\`.

## Open Gaps
- P2 (pre-existing, unrelated): \`agents::grok_sign_in::tests::timeout_kills_grandchild_process_group\` hangs on this
  Mac at 0% CPU on the untouched baseline \`e81095cfb4\` as well as on this branch (killed after 90 s both times).
