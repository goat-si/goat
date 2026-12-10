# MCP self-healing, native session fork, ACP user HTTP/SSE MCP and mergeProof (Bundle 2)

## Goal

One PR against `goat2` that closes four P1 gaps, each with a test that failed before its fix:

1. A rejected `goat_call` (`invalid_params`) carries a bounded, compact input schema and the
   allowed enum values, so an agent fixes the call in one retry without a `goat_describe` round
   trip; recursive `$ref` schemas and non-string enums render cleanly in `goat_describe`.
2. `EngineFactory::fork` is real for Codex (`thread/fork`) and for ACP agents that advertise
   `sessionCapabilities.fork`; `can_fork_thread` is true only where that RPC backs it.
3. ACP sessions receive the user's HTTP/SSE MCP servers that pass admission when the agent
   advertises `mcpCapabilities.http` / `sse`, instead of dropping every HTTP entry.
4. A deterministic pure-Rust `merge_proof` scanner in `goat2-host-forge` reports diff hazards
   (conflict markers, secrets, debug artifacts, binary/generated anomalies) through the PR read path.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `669d0d4ec0` (2026-12-10). Read in code at that commit (inferred):

- `crates/goat2-host-ports/src/mcp/mod.rs` `invalid_args` adds `expectedSignature`, `argument` and
  `expectedShape` only; the shape of an enum names at most eight values and nothing typed.
- `crates/goat2-host-mcp-catalog/src/lib.rs` `inline_schema_defs` documents "non-recursive types
  only"; `shapes.rs` does not follow `$ref`.
- `crates/goat2-engine-api/src/lib/factory.rs` `fork` defaults to `Unsupported`; no real driver
  overrides it (the Cursor wrapper delegates to ACP). Codex's capability literal claims
  `canForkThread` / `canForkFromTurn` without an implementation; the pinned app-server schema
  (`crates/goat2-engine-codex/schema/codex-0.167.0`) has `thread/fork` with `lastTurnId`.
- `crates/goat2-engine-acp/src/capabilities.rs` forces `can_fork_thread = false`;
  `crates/goat2-engine-acp/src/mcp.rs` `external_stdio_servers` drops every non-gateway HTTP entry.
- `goat2-host-forge` has no diff hazard scanner.

## Decisions

Made by the Bundle 2 lane (coordinator thread) unless noted.

- **Execution.** Four parallel implementation slices on one 4-core, 15 GB build host ran four
  rustc processes at once and the kernel OOM-killed one (observed: load 53, dmesg OOM kill). The
  slices handed back without code, so the coordinator implemented the bundle sequentially with
  `CARGO_BUILD_JOBS=2` and kept one slice result: the ACP HTTP/SSE forwarding written in an
  isolated worktree. Review stays with an independent reviewer.
- **InvalidParams self-healing.** `invalid()` (crates/goat2-host-ports/src/mcp/mod.rs) adds
  `details.inputSchema`: the entry's input schema with prose dropped (descriptions, titles,
  examples, patterns), local references inlined, at most 1,500 bytes, giving up nesting level by
  level and then keeping only the top-level keys (`inputSchemaTruncated: true` when anything
  was left out). `invalid_args()` adds `details.allowedValues` when the argument that
  does not fit is an enum, a const or a union of them, as JSON literals (numbers stay numbers).
  Schema text is not caller data, so it is safe to attach; screen.run and code.run still never
  echo caller arguments. Listed tool schemas and the goat_call listing are unchanged, so the
  prompt-budget ratchet does not move.
- **$ref and enums.** crates/goat2-host-mcp-catalog/src/shapes.rs follows local references
  (`#/$defs/X`, `#/definitions/X`). Rendering a shape or a compact schema never enters a
  reference twice (a cycle renders as `Name{..}` or stays a `$ref` marker); checking data may
  re-enter one, bounded at eight nested references, because the data is finite.
  `inline_schema_defs` (listed contract schemas) turns a recursive reference into the
  definition's bare type instead of recursing without end or leaving a dangling `$ref`.
- **Codex fork.** `CodexEngineFactory::fork` starts one short-lived app-server for the target
  instance (same launch, home layout and scrubbed environment as a session), sends
  `thread/fork {threadId, lastTurnId?, cwd, model, excludeTurns: true}` and returns the new thread id.
  Codex copies the persisted history, so the resumed fork keeps the source's prompt prefix.
  `Unsupported` (the host's portable fallback) only before the request is written or for
  method-not-found; an error answer, a lost connection or a missed deadline is never
  `Unsupported`. The v1 capability literal (`canForkThread`, `canForkFromTurn`,
  `forkHonorsTargetCwd`) is now backed; `Operation::ThreadFork` is listed as implemented.
- **ACP fork.** `AcpEngineFactory::fork` runs the normal launch, initialize and sign-in, then
  sends one `session/fork {sessionId, cwd, mcpServers}` instead of opening a session, and ends the
  process. Native fork is offered only when the agent advertises `sessionCapabilities.fork` and
  can reopen the fork (`loadSession` or session resume): `negotiated_capabilities` reads it from
  each session's initialize, and the factory's capabilities (what the host's fork strategy reads)
  turn `can_fork_thread` on only after an initialize of that agent advertised it. ACP has no
  turn-level fork, so `can_fork_from_turn` stays false and a turn fork is `Unsupported`.
- **ACP user HTTP/SSE MCP.** `mcp_servers_for` forwards a user's remote server that passes
  admission (https, or plain http to a loopback host; no credentials in the URL; no CR/LF in
  header names or values; not a reserved GOAT name) as `McpServer::Http` when the agent advertises
  `mcpCapabilities.http`, else as `McpServer::Sse` when it advertises `sse` and the URL path ends in
  `/sse`; otherwise it is left out as before. OAuth gateway entries keep the stdio bridge, and
  Private Inference still refuses every external server.
- **mergeProof.** crates/goat2-host-forge/src/forge/merge_proof.rs is pure and deterministic.
  Added lines (classified by hunk line counts, so an added "+++" line is never a header) are
  checked for conflict markers (block; a lone separator line counts only when the file also adds a
  start or end marker, so heading underlines pass), fixed-shape credentials (private keys, cloud
  access key ids, forge and chat tokens, API secret keys, JWTs: block), credential-named
  assignments of long literals (warn, placeholders skipped), env files (warn; credential values:
  block), debug leftovers in code files (warn; docs, prose and comment lines skipped), and whole
  files for binary content, build output, generated headers, minified lines and very large
  additions (warn). Every excerpt is masked by the token rules and the shared redaction ruleset.
  It is exposed through the existing diff read: `PullRequestDiffArgs.mergeProof: true` (also on
  the `pull_request_diff` client frame) makes `ForgeHost::pull_request_diff` attach
  `PullRequestDiffResult.mergeProof` for that page, scanned by the host itself (a report a
  backend sends is dropped); the report is `complete: false` when the page is truncated, withholds
  files or has a next page.
- **Review round 1 (independent reviewer, P1).** A diff path is attacker-controlled and was
  copied into every finding and every added line without a bound, so a crafted diff under the
  byte bound could force gigabytes of allocation. Paths are now cut to 1,024 characters in the
  middle (the leading directories and the file name with its extension stay readable for the
  rules), a cut makes the report incomplete, and header path matching no longer collects every
  split. Test: a 200,000-character path with 300 findings gave a 40 MB report before the fix and
  stays under 2 MB after it.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_bundle2-mcp-fork-acp-mergeproof` | Bundle 2 lane | items 1-4 | (pending) |

## Verification Proofs

(pending)

## Open Gaps

(pending)
