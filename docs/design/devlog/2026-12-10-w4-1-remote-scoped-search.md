# W4-1 follow-up: remote scoped history search and Web role/date filters (lane goat2_w4-1-fts5-4scope-search)

## Goal
Finish the W4-1 brief (4-scope FTS5 chat history search) on top of what #4848 landed: carry `thread` / `subtree`
scopes and the message filters to another machine through `thread.search` with `host`, and give the Web History
search dialog role and date filter controls.

## Baseline
Base `5dbfa52bfff93f53ec63cb8cb46187763430dac6` (`origin/goat2`, 2026-12-10). Already landed by #4848 (devlog `2026-12-09-w4-1-history-search.md`):

- goat2-host-search: FTS5 trigram + CJK pair index, `thread_ids` scopes, `subtree_thread_ids` (parent, launch, fork),
  `since`/`until`/`roles` message filters, `hits_per_thread` and `context` neighbours.
- Contracts `ThreadSearchScope`, `ThreadSearchRole`, context lines; `search_threads` frame fields; generated TS.
- MCP `thread.search` with `scope`, `threadId`, `since`, `until`, `role`, `hitsPerThread`, `context`; catalog and
  built-in skill guide.
- Web History search dialog with `This thread` / `Subtree` / `Project` / `All` tabs and multi-hit context display.

Missing on the base:

- `thread.search` with `host` refused `scope: thread|subtree`, `since`, `until`, `role`, `hitsPerThread > 1` and
  `context > 0`: `/mesh/search` (`search_threads/1`) had no fields for them.
- The Web dialog had no role or date filter controls (the client already sent `roles`/`since`/`until`).

## Decisions
- New mesh capability `search_threads.scoped/1` (`crates/goat2-host-peer/src/peer.rs`). `PeerSearchRequest` gains
  optional `scope` + `threadId` (a root on the peer), `messageAfter`, `messageBefore`, `roles`, `hitsPerThread`,
  `context`; `PeerSearchHit` gains `context`. A plain search sends exactly the old JSON.
- The asking machine never sends thread ids: it sends the root and the peer walks its own lineage
  (`scope::resolve_scope_root` in the `/mesh/search` handler). An unknown root answers `ok: false`.
- `PenPeerSearchClient` sends a scoped request only to a peer that advertises the capability
  (`peer_can_answer`); otherwise `Unsupported` and `thread.search` answers `remote_outdated`. A peer that only lacks
  the scoped capability is not cached as unsupported, so its plain searches keep working.
- Fail closed: `SearchIndex::search` refuses a request whose scope root was never resolved.
- A subtree cut at 500 threads on the peer reports `truncated: true` (no new `SearchResults` field: 27 construction
  sites).
- `thread.search` with `host` and `thread` / `subtree` needs an explicit `threadId` (the caller's own id names a
  thread of this machine). Without `host` nothing changes.
- `role: "tool"` stays refused: tool output is not indexed (secret exposure), as #4848 decided.
- Web: `historySearch.ts` gains `HistoryFilters` (`role`, `since`, `until` as `YYYY-MM-DD`); the dialog adds a
  `Written by` segmented control (Anyone / You / Agent), From/To date inputs, Clear filters, and an inline message
  instead of a search when the dates are out of order. Demo host (`fakeSearch.ts`) applies the same filters.
- host-core: one message string changed (zero lines added; `host-core-src-lines` is at its cap).
- Mobile unchanged: `HistorySearchSheet` has thread/subtree/all; filters there need simulator evidence (later slice).

## Verification
Red first:

- `cargo test -p goat2-host-search --lib peer_scope_tests` on the base: 12 compile errors (no `scope_root`,
  `ScopeRoot`, `resolve_scope_root`, `needs_scoped_peer`).
- `historySearch.test.ts` with the base `historySearch.ts`: 2 failed (`historyFiltersValid is not a function`).
- `HistorySearchDialog.test.tsx` with the base dialog: 1 failed (`missing [data-history-role="user"]`).

Known: `goat2-host-mesh` `pen_dial_tests::a_short_write_can_be_followed_by_shutdown_at_once` hangs on this Mac
alone too (Unix socket framing, untouched by this slice); skipped by name in the local run.

Green (local, macbookpro2):

- `cargo test -p goat2-host-search`: 83 passed (4 new in `peer_scope_tests.rs`).
- `cargo test -p goat2-host-mcp -p goat2-host-mcp-catalog -p goat2-host-skills -p goat2-host-mesh -p goat2-host-peer`
  (mesh with `--skip a_short_write_can_be_followed_by_shutdown_at_once`): 236 / 10 / 219 / 59 / 57 passed.
- `cargo test -p goat2-host-ws --lib`: 291 passed (new `peer_search_resolves_a_scoped_root_on_its_own_cards`).
- `cargo test -p goat2-host --test remote_dispatch_pen2 --test thread_search_scopes`: 120 / 3 passed.
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: exit 0; `cargo fmt --all -- --check`: exit 0.
- Web: `historySearch.test.ts`, `HistorySearchDialog.test.tsx`, `fakeSearch.test.ts`: 9 passed; `pnpm -r typecheck`:
  exit 0; `pnpm check:i18n`: 0 problems; `pnpm check:ratchets`: exit 0; `scripts/v1-lift.py --check`: 0 problems;
  `check-discipline origin/goat2 HEAD`: 0 findings.

## Review (Codex gpt-6.1-terra xhigh, read-only): APPROVE, no P0/P1
- P2 fixed: the `/mesh/search` handler read every card for each request (plain ones too) before taking a search
  gate slot. Now the root is resolved only when the request has one, with the slot held, off the async executor
  (`resolve_peer_scope` in `crates/goat2-host-ws/src/ws/peer/feeds.rs`).
- GOAT 1 difference noted: v1 `ThreadSearchMcpService.ts` fans `hosts` / `allHosts` out with a cursor per host; here
  `host` names one machine and a scoped search without `host` stays on this machine.

NOT RUN: macOS/Windows/Linux CI and `scripts/ci-full.sh`; full workspace `cargo test`; a live two-machine Pen mesh;
Playwright e2e and a rendered screenshot of the dialog; mobile (unchanged); 50-run load proof (no fake child with a
deadline here).
