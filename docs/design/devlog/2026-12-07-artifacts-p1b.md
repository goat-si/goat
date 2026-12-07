# Artifacts P1-B: MCP tools, prompt, provenance framing, capability

## Goal
Agents can create, update, read (paged, framed as untrusted), list, delete and promote durable
artifacts through `artifact.*` MCP tools, with a thin resident prompt section, a lazy builtin skill,
read-only parity across engines and an additive `artifacts/1` socket capability; all behind
`GOAT2_ARTIFACTS_STORE` until P1-D wires a surface. Design: [artifacts-p1b.md](../artifacts-p1b.md).

## Baseline & Audit Evidence
- Baseline `0c6ebf3d8a` (origin/goat2, 2026-12-07): P1-A store landed (#4203 `288d99d98a`, #4212
  `0c6ebf3d8a`); lane AT PR 1 #4199 `3e56b85162` landed the attachment path boundary.
- Observed (code read): the P1-A store has no `list`, no `delete` and no origin column
  (`crates/goat2-host-store/src/artifacts/mod.rs` at `0c6ebf3d8a`), so slice 1 adds them.
- Observed: `registry_contract.rs` `engine_allowlists_match_live_mcp_catalog_parity` fails on any read
  entry missing from Claude/Pi lists or any entry missing from Antigravity, so parity ships with the
  catalog (slice 2), not later.
- Reported (lane AT, 2026-12-07): `thread_root_candidates` -> `hold_roots` -> `agent_files::admit(raw,
  &roots, Some(cap))` in `spawn_blocking`, bytes read from the admitted handle, is the boundary
  `artifact.promote` reuses; AT's PR 2 does not change these functions.
- GOAT 1 has no durable artifact store or `artifact.*` tools (P1-A design section 1), so the tools are new.

## Decisions
- Slices: 1 store (list/delete/origin, schema 2), 2 tools + parity, 3 prompt + skill, 4 socket (lane, 2026-12-07).
- Delete is permanent and frees unshared blobs; held versions block it (lane; holds arrive in P2).
- Origin persists in a schema-2 column; a local create keeps the P1-A request hash (lane).
- Writes are `idempotency: domain`: the store's request ledger (create/update/delete) is the only key store, committed with the write; the router keeps no receipt (review r1 P1: router receipts could strand a key across a crash and replay past the switch).
- `artifact.read` continues a cut line with `startByte` / `range.nextStartByte` and always advances one character (review r1 P1: a one-line artifact over 32 KB was unreadable).
- Read framing uses a fresh per-read nonce in begin/end markers (lane).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_artifacts_p1b_mcp` | ART-B | slice 1 store list/delete/origin (#4225) | landed `e74832e958` (2026-12-07, lane F train) |
| `goat2_artifacts_p1b_tools` | ART-B | slice 2 tools, framing, parity (#4233) | landed `531f9a548a` (2026-12-08) |
| `goat2_artifacts_p1b_promote` | ART-B | slice 2b promote with a promote request ledger (#4238) | landed `ad2d8eb40c` (2026-12-08) |
| `goat2_artifacts_p1b_prompt` | ART-B | slice 3 <artifacts> section + lazy builtin skill (#4254) | landed `930ee62b82` (2026-12-08) |
| `goat2_artifacts_p1b_ws` | ART-B | slice 4 artifacts/1 + subscribe_artifacts + artifact_updated (#4270) | landed `e6b631af67` (2026-12-08) |

## Verification Proofs
- slice 1: `cargo test -p goat2-host-store --lib artifacts` -> 46 passed (5 new) on the slice-1 tree.
- slice 1: `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` -> 6 passed.

- slice 2: `cargo test -p goat2-host --test artifacts_mcp` -> 4 passed (switch off, round trip, promote boundary, hostile framing + Plan + Claude read-only); `cargo test -p goat2-host-mcp --lib -- registry_contract describe artifacts plan_mode` -> 37 passed; host-core `mcp::artifacts` unit -> 2 passed; clippy -D warnings on all touched crates clean.

- Post-merge on goat2 `e6b631af67` (2026-12-08), six steps on each OS: `cargo test -p goat2-host-store --lib artifacts`;
  `-p goat2-contracts --test artifacts_capability --test generated --test roundtrip`; `-p goat2-host-core --lib -- core::instructions mcp::artifacts`;
  `-p goat2-host-skills --lib`; `-p goat2-host-ws --lib artifacts_feed`; `-p goat2-host --test artifacts_mcp --test artifacts_store_switch --test artifacts_ws`.
  - macOS (Mac mini): 48, 52, 25, 54, 2, 15 passed; 0 failed.
  - Windows: 45, 52, 25, 50, 2, 15 passed; 0 failed (the two host-skills tests red on base `a1986fd87a` now pass).

NOT RUN: 50-run load proof (no new fake-child deadline test; slice 1 delete uses the existing writer
transaction and GC); full CI lane (batch-only, dispatched by the landing desk).

## Reviews
- Round 1 (terra xhigh, task thr_582fc4b07722c74de9d854ede838c548) on `72855ed618`: REQUEST_CHANGES, P1 router-key stranding, P1 long-line paging, P2 switch bypass by router replay. All three fixed in the round-1 fix commit (domain idempotency + keyed delete, startByte paging, on->off test).

- Round 2 (same reviewer, continueFrom): APPROVE `5e80e0643c` (#4225); REQUEST_CHANGES `a94f7f2e66` (#4233) with one new P1: `artifact.promote` admitted and read the file before its key lookup and hashed derived content, so a lost answer plus a changed or removed file could not replay. Per the two-round rule promote was split out of #4233 (which keeps only approved content) into slice 2b with a promote request ledger, reviewed fresh.

- Slice 2b review (fresh, terra xhigh, task thr_051452684edba1cabb8309c3ba1f91c9): APPROVE `3675f893a2`; P2 (a duplicate whose read is refused after the first committed answered the refusal) and P3 (`.env.*` wording) fixed forward in slice 3's first commit.
- Found by the full goat2-host-core suite after review: `mcp_catalog_instructions_have_full_parity_with_implemented_registry` needs the artifact paths in `MCP_CATALOG_GROUPS` (#4233 `4115b2b1f8`, #4238 `035d1bf008`). Pre-existing on base `a1986fd87a`: goat2-host lib `ws::tests::unified_skills_and_zero_prompt_desktop_apps_over_ws` (extra builtin `phone-use`).

- Slice 3 light check (terra high, task thr_fb335fce2e74885d549f7830ca21a6e8): APPROVE `410cfa760a`; P2 (skill promised replay without the 24 h limit; promote re-lookup masked a conflict) and P3 (version retention wording) fixed forward in slice 4's first commit.
- Owner rules 2026-12-07: land by squash merge with --match-head-commit, no rebases or force-pushes (merge goat2 into stacked branches once), review locally before a PR exists, open each PR once.

- Slice 4 local review (terra xhigh, task thr_bbba35d7d6115ec066e0a5463bf2a525): APPROVE `63f247ef14`; P2 publish order/cancellation, unbounded subscription queue, silent lag skip: all fixed before the PR (ordered write+publish in one blocking task, capped sender, `artifacts_resync` error), with host-ws feed tests.

## Open Gaps
1. None for P1-B. The tools stay behind `GOAT2_ARTIFACTS_STORE` until P1-D wires a surface; ART-C (#4313) builds on goat2.
