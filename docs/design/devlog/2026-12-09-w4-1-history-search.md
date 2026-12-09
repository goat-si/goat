# W4-1: two-layer recall, chat history search by thread / subtree / project / all (lane goat2_w4_1_history_search)

## Goal
Layer 1 is `memory.search` (curated rules and facts, goat2-memory). Layer 2 is the chat history itself: the existing
FTS5 index in `crates/goat2-host-search` (trigram + CJK pair table, 5 s `ProgressHandlerGuard`). This slice gives
that index an explicit scope (`thread`, `subtree`, `project`, `all`), message filters (`since`, `until`,
`role`), several hits per thread with neighbouring messages as context, and wires it through the contracts, the
agent MCP `thread.search`, the catalog, the built-in skills and a scope selector in the web search surface.

## Baseline
Base `ae6a3d309475c2f616c7ccfc9037f3fd2901d45e` (`origin/goat2`, 2026-12-09).

- `thread.search` exists (`crates/goat2-host-core/src/core/mcp_ops/thread_search.rs`): `projectId` / `allProjects`,
  one best hit per thread, threads newest first, `host` routes to one peer over `/mesh/search` (`search_threads/1`).
- The index (`crates/goat2-host-search/src/search/query.rs`) keeps one best message per thread (v1 `compareHits`).
- `messages.rowid` is the message time in microseconds x 1024 (`alloc_rowid`), so a time bound is a rowid bound.
- Lineage on the card: `parent` (local `task.create` / `thread.start` children) and `launchedBy` (`thread.launch`).
- `host-core-src-lines` sits at its cap (170313), so new logic goes to goat2-host-search and goat2-host-mcp.

## Plan
1. goat2-host-search: `SearchRequest` gains `thread_ids`, `message_after` / `message_before` (rowid bounds),
   `roles`, `hits_per_thread` (1 = today's behavior) and `context` (0..=2 neighbours each side). Multi-hit mode
   keeps the best N hits per thread and orders hits newest message first. Message filters drop title hits. A
   request that uses any new filter never fans out to peers (older peers would ignore the fields). New
   `scope.rs`: `subtree_thread_ids(cards, root)` over `parent` + local `launchedBy` (cycle safe, capped) and
   `time_bound` (RFC 3339 or `YYYY-MM-DD`, `until` exclusive, a date-only `until` covers that day).
2. goat2-contracts: `ThreadSearchScope`, `ThreadSearchRole`, `ThreadSearchContextLine` /
   `ThreadSearchHitContext`; `search_threads` frame gains `scope`, `threadId`, `since`, `until`, `roles`,
   `hitsPerThread`, `contextMessages` (all absent-only); `ThreadSearchHit.context`. Regenerate TS.
3. goat2-host-api `ThreadSearchArgs`: `scope`, `threadId`, `since`, `until`, `role`, `hitsPerThread`, `context`.
4. goat2-host-mcp `thread_search.rs`: argument checks, scope resolution and the reply page (moved out of host-core,
   which keeps the capability check, remote resolution and thread cards). `host` + `project` / `all` keep
   working; `host` + `thread` / `subtree` or the new filters answer `invalid_params` (the peer wire has no fields
   for them).
5. goat2-host-ws `search_threads`: maps the new fields, computes the subtree from the store's cards.
6. Catalog (`core_extra.json`) and goat2-host-skills (code-mode skill: memory.search vs thread.search).
7. Web: `@goat2/client` `searchThreadsBody` passes the new fields; demo host honours scope; a History search
   dialog with `This thread` / `Subtree` / `Project` / `All` tabs opened from the command palette.

## Verification floor (C4: public MCP + WS contract)
Red-first tests for each scope, the subtree (nested children in, unrelated sibling out), a CJK query, a date filter,
multi-hit snippets with context, MCP `thread.search` + catalog + skill. Gates: `cargo test -p goat2-host-search
-p goat2-host-mcp -p goat2-host-mcp-catalog -p goat2-host-skills`, clippy `-D warnings`, `cargo fmt --check`, web
typecheck + search tests, `pnpm check:ratchets`, `scripts/v1-lift.py --check`, `check-discipline`.
