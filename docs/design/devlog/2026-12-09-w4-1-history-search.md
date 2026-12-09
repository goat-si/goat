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

## Audit (A-Gate, codex xai/grok-4.7 xhigh) and what changed
- P1 forks count in a subtree (v1 `childrenOf` = `launchedBy` + `parentThreadId`, which holds forks and task
  children): `subtree_thread_ids` walks `parent`, `launchedBy` and `forkedFrom`; a side chat is not a child.
- P1 a skipped fan-out is disclosed: `SearchResults.local_only`, wire `ThreadSearchResults.localOnly`, MCP
  `localOnly: true` with a hint.
- P1 neighbour reads: `CREATE INDEX IF NOT EXISTS messages_thread_time ON messages (thread_id, rowid)` in the schema
  batch. No `SCHEMA_VERSION` bump: that would drop every machine's index and rebuild it; the index is built in place
  once on open.
- P1 "keep the 10k window for a large subtree": declined. The window is what loses an old thread's hits; without it
  the cost is the global hit count of the term (same for 1 or 500 threads), bounded by the 5 s
  `ProgressHandlerGuard`.
- P1 "one wire hit per thread": declined. Several hits per thread only happen when a caller asks (`hitsPerThread`,
  or the new `thread` / `subtree` scopes); an old client never sends them, so it never sees two hits of one thread.
  MCP `threads` lists each thread once.
- P2 exact time bounds: rowid bounds narrow, `within_times` checks each row's own `created_at` (unreadable: out).

## Decisions
- `thread.search` logic moved to `crates/goat2-host-mcp/src/mcp/thread_search.rs` (`plan_search`,
  `search_page`, `title_fallback`, `compact_single_line`); host-core keeps the capability check, `host`
  resolution, the search call and card rendering. `host-core-src-lines` went down.
- `host` + `project` / `all` uses today's `/mesh/search`; `host` + `thread` / `subtree`, `since`, `until`,
  `role`, `hitsPerThread > 1` or `context > 0` answers `invalid_params` (the peer wire has no fields for them and an
  older peer would answer a wider search).
- Without `scope` every old default stays (caller's project, a bot's all projects, `allProjects`, `projectId`).
- `role: "tool"` is refused: tool output is never indexed.
- The web entry is a palette action, "Search chat history…", opening a dialog with `This thread` / `Subtree` /
  `Project` / `All` tabs (`apps/web/src/v1/seam/goat2/historySearch/`); `queries.ts` and `ThreadFind.tsx`
  (bailout list) are untouched. The palette split pin in `scripts/v1-lift.d/palette.txt` is updated.
- `search_threads` is listed in `packages/contracts-rs/src/remoteThreadOps.ts` as unsupported for a thread on
  another machine (it now names a thread).
- `packages/goat2-client/src/workspaceCommands.ts` `searchThreadsBody` passes the seven new fields (small overlap
  with the `@goat2/client` lane, no change under `apps/web/src/host/client/`).

## Verification
- `cargo test -p goat2-host-search`: 80 tests (9 new in `scope_tests.rs` + `scope.rs`: thread, subtree with
  parent/launch/fork and an excluded sibling and side chat, project/all, Korean two-character word, since/until,
  role, context, no fan-out for scoped searches).
- `cargo test -p goat2-host --test thread_search_scopes`: MCP `thread.search` thread/subtree/project/all, date and
  role filters, eight refusals, `thread_not_found`, several hits with neighbours, and the `search_threads` frame's
  subtree scope on a real host.
- `remote_mcp_c3a.rs`: `host` + `subtree`, `host` + `since`, `host` + `scope: "project"` without projectId refused.
- Red first: the new tests use fields that did not exist on the base, so they do not compile there; the behaviour
  they pin (one hit per thread, no scope) was the base behaviour.
- Web: `historySearch.test.ts`, `fakeSearch.test.ts` (scope + several hits), `workspaceCommands.test.ts`; web
  `tsc --noEmit` clean; palette suites pass.
- Headless Chromium against the demo host (`?fake=1`): palette before (no entry) and after, the dialog in dark and
  light on every tab, no page errors.

## Review (C-Gate, codex xai/grok-4.7 xhigh): no P0/P1
Fixed forward: neighbours read only messages that ran (`indexed = 1`); `ThreadSearchResults.total` doc says threads
or hits; `search_threads` with `hosts` and a this-machine-only option answers `invalid_params`; a blank
`since`/`until` fails the schema too (`\S`); the dialog remounts for another thread.
Left as known gaps (P2/P3): the `search_threads` frame does not report a subtree cut at 500 threads (MCP does,
`subtreeTruncated`); the dialog's debounce timer is not cleared on unmount (a late answer is dropped by the sequence
check); remote `thread` / `subtree` search needs a new `/mesh/search` field and capability.

NOT RUN: macOS/Windows builds and tests; full workspace `cargo test`; Playwright e2e; full CI (`scripts/ci-full.sh`);
50-run load proof (no fake child with a deadline here: the host test polls the fake engine with a bounded wait).
