# 2026-12-09 · MCP `pending_request.list/read/respond` (P5-15 / P5-19)

Lane `goat2_p5_15_pending_request`, base `origin/goat2` `b838f67178`. (`P5-15` / `P5-19` are the lane brief's ids; the gap was
`docs/backlog/P2.md` "Read and answer a thread's open questions over MCP" and `docs/lanes/MCP-T3.md` section 2.2.)

## Audit

- On `b838f67178` the three paths had no catalog entry and no handler. Their spellings sat only in
  `crates/goat2-host-mcp-catalog/codegen/v1-legacy-spellings.json` (frozen GOAT 1 names), so a call answered `unknown_path`.
- The semantics already existed behind `decision.*` (`crates/goat2-host-core/src/bot/decisions.rs`): engine requests project as
  `pending:<threadId>:<requestId>` items; a caller sees only its own thread and the workers it started (here and on machines it
  launched on); the asking thread cannot answer itself (`not_allowed`); approvals, sign-ins, secrets, handoffs and questions above
  the caller's runtime mode are `humanRequired` and refused (`human_required`); remote launches are read and answered on their
  machine, which re-checks the same rules.
- No other Part 5 / chat-first path was found unregistered in the three crates: every other frozen v1 name belongs to a feature lane
  (MCP-T3 section 2.2 backlog rows).

## Change

- `crates/goat2-host-mcp/src/mcp/pending_request.rs`: v1 argument shapes (`threadId` default this thread, `host`, `scope`
  thread|launched; `requestId`; `answers`, `reason`) mapped onto `McpHost::decision_list/read/answer`. No new host-core logic;
  `goat2-host-core` only lists the three paths in its instructions catalog group.
- A second guard of its own: `respond` reads the item first and answers only an open `question` that is not `humanRequired`;
  `decision` (accept/decline) is always refused. Ids with `:` or control characters are refused before the host is asked, and an
  item whose thread/request differ from the ones asked for is never used.
- List and history reads page `decision.list` (100 per page, 10 pages, then `truncated`); host errors pass through, never an empty
  list. A resolved request is read from history; a history that could not be read in full answers
  `pending_request_history_incomplete` (retryable), never "not found" (review P2, fixed before the PR).
- Catalog entries in `registry.json`; thread-only for outside clients; Plan and brain fences follow `effect` (list/read read,
  respond destructive with the same idempotency reason as `decision.answer`). Frozen spellings removed; codegen in sync.

## GOAT 1 deltas (not carried)

- Approve-scoped outside MCP clients (`orchestration:approve`) listing, reading and answering approvals: GOAT 2 has no such client;
  approvals stay with the person.
- `hosts` SSH fan-out, `launcherThreadId` / `launcherEnvironmentId`, `respondedBy`, `relayedFromUser`: refused as unknown fields.
- Results: `status` uses inbox words (open, answered, expired, withdrawn); launched questions carry `host` (node id) and `machine`
  instead of `environmentId`; `respondedBy` is the recorded answerer label (a string), not v1's structured provenance; `respond`
  answers `{threadId, requestId, status}`, not v1's log `sequence`. The 1000-item read cap applies before thread filtering.

## Verification (head `338a1eab6e`)

- Red first: `cargo test -p goat2-host --test pending_request_mcp` failed with `unknown_path` on `b838f67178`; 3/3 pass now (parent
  lists, reads and answers a worker's question; the worker cannot answer itself or see its parent; an approval needs the person for
  `answers` and `decision`, from parent and worker).
- `cargo test -p goat2-host-mcp` 222 passed (adapter unit tests with a fake port, registry tables, every example reaches a handler).
- `cargo test -p goat2-host-mcp-catalog`; `cargo clippy -p goat2-host-mcp -p goat2-host-mcp-catalog -p goat2-host-core --tests -- -D warnings`;
  `cargo clippy -p goat2-host --test pending_request_mcp -- -D warnings`; `cargo fmt --all --check`; `pnpm check:ratchets`;
  `python3 scripts/v1-lift.py --check`; `node scripts/check-discipline.ts origin/goat2 HEAD`: all pass.
- Review: Codex `gpt-6.1-terra` xhigh on a peer (local Codex not signed in here), head `961132867f`: no P0/P1; P2 history fixed,
  other P2s recorded above as deltas.
- NOT RUN: `cargo test --workspace`; full `cargo test -p goat2-host-core` (only its catalog list changed, covered by the codegen gate).

