# Rust repository map: MCP `repo.map` and agent guidance

## Goal

Agents get a fast, native ranked outline of a workspace on demand: `goat_call {path: "repo.map"}`
(also with `host` over Pen 2). It is never injected at thread start and costs the resident prompt
one short hint. Guidance tells agents when to call it and when not to.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` `9091d282f22` (2026-12-12).
- Observed: nothing in the repository mapped symbols. `workspace.search` (`crates/goat2-host-mcp-dispatch/src/core/mcp_ops/workspace_files.rs`)
  was the closest path. Its root resolution, `known_workspace` and `PrivateData` guards are what
  `repo.map` reuses.
- Observed: the remote surface paths (`crates/goat2-host-peer/src/remote_surface.rs`) are
  thread-scoped and versioned by a capability per family. An older peer answers `remote_outdated`.
- Observed: `pnpm check:ratchets` at baseline: `prompt-budget` 15,029/15,129 and
  `host-core-src-lines` 119,810/119,810 (no headroom in host-core).

## Decisions

- New crate `crates/goat2-repo-map` (layer 0, no GOAT dependency), clean-room. Its tree walk uses
  per-language node-kind tables written against each grammar's `node-types.json`; no upstream query
  files or repo-map code were copied.
- JavaScript parses with the TSX grammar. Java, C/C++, C#, Ruby, PHP and similar get a keyword
  outline; Markdown gives its headings.
- Ranking is PageRank over files. On the GOAT repository, name collisions with standard methods
  (`x.map()`, `as_bytes`) dominated the first version, which led to these choices:
  - member accesses weigh a tenth, except Go selectors, which are how Go reaches other files;
  - names are weighted by rarity, and names defined in more than 50 files link nothing;
  - test files rank at a tenth;
  - each iteration runs over names (uses plus definitions per round, not their product). Warm time
    on the whole repository fell from 0.93 s to 0.35 s.
- The cache is in memory (LRU, keyed by path and `(mtime, size)`) plus a bounded private disk copy
  under `<data dir>/cache/repo-map/`.
- Remote calls stay thread-scoped like `workspace.*`: with `host`, `threadId` is required and
  `projectId` is refused. A new capability, `remote_dispatch.repo_map/1`, lets an older peer answer
  `remote_outdated` with nothing sent. A bare `{host, path}` form was not added. It would need a
  new full-peer machine scope, and threads already name an authorised workspace there.
- Resident hint: `` - Unfamiliar/remote repo: `repo.map` (focusFiles/focusIdents) first. `` It shows
  when `repo.map` is listed and costs 69 bytes per profile; `prompt-budget` is now 15,105/15,129.
  Folding the existing one-path rules and the messaging rule into one table keeps
  `host-core-src-lines` at 119,810. The table was needed because the codegen-required
  `MCP_CATALOG_GROUPS` entry counts as a production line.
- The full guide lives in the catalog `guide` (`goat_describe {path: "repo.map"}`) and in
  `docs/internals/repo-map.md`.

### Review round 1 (Codex `xai/grok-4.7` xhigh on `b98a681850`): FAIL, one P1

Each finding was fixed with a regression that failed first (red commit `8a3a8c4da4`):

- P1: `std::fs::read` re-resolved a walked path, so a folder or file swapped for a link after the
  walk could put outside bytes into the cached outline. Reads now open the root from `/` and every
  name below it with `O_NOFOLLOW`, and keep the bytes only when device and inode match the walk.
  Anything else is skipped and never cached (`crates/goat2-repo-map/src/read.rs`, mirroring
  goat2-host-assets `files::anchored`). Red: the race test read `outside_secret_function` and
  `outside_top_function` through the links.
- P2: default arguments and keyword-outline lines carried values. String literals and the value
  after `=` in a parameter now render as `…`, and keyword lines keep only modifiers, keyword and
  name.
- P2: `target`, `dist`, `build`, `coverage` and `out` are skipped without an ignore file. The walk
  stops at 200,000 visited entries, a map at 400,000 definitions, and the packer counts files with
  a set.
- P3: a scoped or truncated walk no longer shrinks the disk cache. Saved entries outside the walk
  are kept.

### Review round 2 (Grok on `bedc563949`): PASS

All four round-1 items are closed. One P2 was fixed forward: a read skipped for a relinked file was
saved to the disk cache as unreadable, which hid the file after a restart. Skipped reads are no
longer saved (`apply_outcomes`). The regression `a_skipped_read_never_reaches_the_disk_cache` failed
before the fix.

The Opus 5.5 review ran through `aside exec` on the coordinator Mac, because the Aside account on
this lane machine is signed out.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/rust-repo-map-mcp-and-guidance` | repo.map lane | crate, host service, MCP path, Pen 2 surface, guidance | see the PR head (2026-12-12) |

Commits: `f9aa1e8973` (red crate tests), `deba97ed03` (crate), `b98a681850` (MCP, Pen 2, hint).

## Verification Proofs

- Red first. On `f9aa1e8973`, `cargo test -p goat2-repo-map` failed all 15 tests (stub API). The
  three host tests (router end to end, Pen 2 full and worker peers, older peer) failed with
  `unknown_path` and a missing capability before the wiring.
- Green on `b98a681850`:
  - `cargo test -p goat2-repo-map`: 16 unit tests and 15 integration tests pass. These include the
    warm 200-file map under 150 ms and the budget cap at 256-8192.
  - `cargo test -p goat2-host-mcp`: 258 pass.
  - `cargo test -p goat2-host-mcp-dispatch --lib repo_map`: 4 pass.
  - `PROMPT_BUDGET_WRITE=1 cargo test -p goat2-host-core --lib prompt_budget`: 3 pass; snapshot
    refreshed.
- Measured (release build of `crates/goat2-repo-map/examples/repo_map.rs`): on the GOAT
  repository, about 17,700 files map cold in 3.6 s and warm in 0.35 s. `pen/` (476 Go files) maps
  warm in 6 ms.
- The PR records the final suite runs and the remaining checks for its head.

## Open Gaps

1. No UI label yet for `goat_repo_map` in `packages/shared/src/goatMcpToolPresentationBase.ts`
   (the generic tool label shows). Next: add a "Map / Mapping / Mapped repository" presentation.
2. A Windows host run of the walk and refusals (symlink and junction handling) has not happened.
   Next: the post-merge cross-OS run.
