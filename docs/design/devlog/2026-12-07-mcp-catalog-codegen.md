# 2026-12-07 · MCP catalog single source: codegen and drift gate (P5-16 slice 1)

Lane R2-L2, branch `goat2_r2_l2_mcp_codegen_s1`, base `origin/goat2` `021cb60d70f`. (`P5-16` is the lane brief's id; it has no entry in `docs/backlog/` yet.)

## Problem

Adding one MCP tool meant editing the catalog JSON and then hand-copying its spellings into three sorted allowlists:
`GOAT_MCP_TOOL_NAMES` (`crates/goat2-engine-acp/src/agents/antigravity_goat_tools.rs`, name, `goat_<path>`, aliases),
`GOAT_READ_ONLY_TARGETS` (`crates/goat2-engine-claude/src/items.rs`) and the identical `GOAT_CALL_READ_TARGETS`
(`crates/goat2-engine-sdk/src/pi/pi-goat-mcp-extension.ts`), each read entry under four spellings, plus `catalog.rs` `SOURCES`
for a new file and `instructions.rs` `MCP_CATALOG_GROUPS`. Parity was enforced only by Rust unit tests, which fast PR CI does
not run (it runs `cargo check`).

## Change

- `scripts/lib/mcp-catalog-codegen.ts` (pure, Node only) + CLI `scripts/mcp-catalog-codegen.ts` (`--check` default, `--write`).
- The three allowlists are generated between `// @generated begin/end <id>` markers from the catalog plus the frozen GOAT 1 names in
  `crates/goat2-host-mcp-catalog/codegen/v1-legacy-spellings.json` (274 tool names, 158 read targets: the old lists minus every
  catalog spelling). The first generation is byte-identical to the hand lists; only markers and doc comments changed.
- Checked, not generated: `SOURCES` (registry.json first, every `catalog/*.json` once, name equals `include_str!`; order feeds the
  fingerprint) and `MCP_CATALOG_GROUPS` (editorial; every catalog path exactly once).
- Input validation: nonempty `path`/`name`/`effect`, effect in read|write|destructive, string aliases, ASCII spelling grammar,
  no spelling (Antigravity `goat_<alias>` form included) shared by two entries, frozen names not already in the catalog, no frozen
  read name equal to a write/destructive spelling, and a hard deny list (`goat_call`, `surface.call`, `goat_screen_run`,
  `screen.run`, `goat_run`, `code.run`) never in the read lists. `--write` rewrites only generated regions and refuses while any
  input problem exists.
- Gates: Repo Hygiene step (every push and PR, drafts included) and `pnpm check:ratchets`.
- Out of scope (Terra P/A): the web presentation tables (editorial labels/icons) and the security dispatch/scope tables in
  `goat2-host-mcp` (fail-closed by design). The Rust parity tests stay as the cargo safety net. No artifacts catalog file touched (ART-B).

Adding a tool now: catalog JSON, a `MCP_CATALOG_GROUPS` line (and a `SOURCES` line for a new file), then
`node scripts/mcp-catalog-codegen.ts --write`. Forgetting any of them fails fast CI with a named reason.

## Verification

- `node --test scripts/lib/mcp-catalog-codegen.test.ts`: 15/15 (fixture red cases: hand-deleted/added name, new tool without
  regeneration or group, removed tool, read turned write, SOURCES drift, frozen-name collisions, invalid entries, alias collisions,
  missing/doubled markers, deny list, names outside the markers, CRLF, commented-out SOURCES/groups; plus the real repo in sync).
- Real repo red→green: deleting `"mailbox.read"` from items.rs made `--check` exit 1 naming it; `--write` restored the file byte for byte.
- `pnpm check:ratchets` exit 0; strict `tsc --noEmit` on the new scripts clean.
- Cargo results and the PR head are recorded in the PR description.
