# 2026-12-15 Board W0: host-core ratchet headroom

Lane `goat2_board_w0_ratchet_headroom`, base `origin/goat2` at `e9f623f034`. Class C1 (test-only code move plus
the checker path that follows it), no runtime change.

## Problem

`host-core-src-lines` stood at 91,483 / 91,495, too close for Tree-Native Board Wave 2. `CatalogGroup` and
`MCP_CATALOG_GROUPS` in `crates/goat2-host-core/src/core/instructions_catalog.rs` are `#[cfg(test)]`, yet all 344
lines of that file counted as production: `rustTestItemSpans` (`scripts/lib/ratchet-source.ts`) drops only
`#[cfg(test)]` `mod` and `fn` spans, and these are a `struct` and a `const`.

## Change

- The two items moved byte for byte (minus their per-item `#[cfg(test)]`, with `pub(in super::super)` so
  `instructions_tests.rs` still reaches them) to `core/instructions_catalog_groups_tests.rs`, declared in
  `instructions_catalog.rs` as `#[cfg(test)] #[path = ...] pub(super) mod groups;`. `*_tests.rs` files are
  outside the count (`isProductionRust`), and the declaration is a recognised `cfg(test)` mod span.
- `instructions_tests.rs` imports `catalog_index::groups::MCP_CATALOG_GROUPS`.
- `scripts/lib/mcp-catalog-codegen.ts` `INSTRUCTIONS_RS` (the P5-16 check that every catalog path sits in exactly one
  group) now names the new file, and the comment in `scripts/check-ratchets.ts` follows it. Without this the
  `scripts/lib` tests fail with `cannot find "const MCP_CATALOG_GROUPS ..."`. These two script files were outside the
  lane's file list; the change only repoints the existing check.
- The `#[cfg(test)]` line still opens line 3 of `instructions_catalog.rs`, so `productionPart`
  (`scripts/lib/ratchets-prompt-budget.ts`) reads the same text as before and the resident prompt is unchanged.
  `mcp_catalog` / `mcp_catalog_with_options` are untouched.

## Verification

| Check | Before | After |
|---|---|---|
| `pnpm check:ratchets` `host-core-src-lines` | 91,483 / 91,495 | 91,162 / 91,495 |
| `pnpm check:ratchets` `prompt-budget` | 15,124 / 15,129 | 15,124 / 15,129 |
| Inner fields / locks / internal deps | 50 / 19 / 34 | 50 / 19 / 34 |

- `node scripts/mcp-catalog-codegen.ts --check`: in sync. `pnpm check:ratchets`: exit 0. `scripts/ratchets.json` unchanged.
- A diff of the old lines 3-323 (per-item `#[cfg(test)]` dropped, `pub(super)` widened) against the new file body: identical.
