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
  overrides it (a wrapper factory only delegates to ACP). Codex's capability literal claims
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
| `goat2_bundle2-mcp-fork-acp-mergeproof` | Bundle 2 lane | items 1-4 | code verified at `38bdcd5e85` (2026-12-11), base `669d0d4ec0`; the final head adds this devlog and neutral test fixture names |

## Verification Proofs

RED before each fix (observed, this lane, 2026-12-11):

- Codex fork, crates/goat2-engine-codex/tests/fork.rs: 4 of 6 failed with `Err(Unsupported("fork"))` (the two
  "is Unsupported" cases passed, as they must).
- ACP fork, crates/goat2-engine-acp/tests/fork.rs: 4 of 5 failed (`Unsupported("fork")`, no initialize sent).
- ACP HTTP forwarding (slice C2): the reworked ordering test failed `left: 2, right: 3`.
- Catalog: the recursive `$ref` listing expansion overflowed its stack (slice A2); the recursive
  shape test failed because `$ref` arguments had no shape; goat_call `thread.send mode: "queue"` returned
  no `allowedValues`.
- mergeProof: 13 of 18 scanner tests failed against a stub returning clean; the host read test got
  the backend's forged report; the long-path test produced a 40,025,007-byte report.

Gate on `38bdcd5e85` (one sequential run, `CARGO_BUILD_JOBS=2`):

- `cargo fmt --all -- --check` -> ok.
- `cargo clippy -p goat2-host-mcp-catalog -p goat2-contracts -p goat2-host-ports -p goat2-host-mcp -p goat2-engine-codex -p goat2-engine-acp -p goat2-host-forge --all-targets -- -D warnings` -> ok.
- `cargo test --no-fail-fast` on the same seven crates -> ok, 212 test binaries, 0 failed.
- `cargo check -p goat2-host --all-targets` -> ok.
- `pnpm check:ratchets` -> ok (prompt-budget 15094 / 15206, unchanged by this bundle).
- `pnpm check:parity` -> 0 findings (wire-frames waived in the commit message: the new field is opt-in).
- `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py` -> ok, 0 violations.
- `node --experimental-strip-types scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- `ls target/debug/deps/*.dSYM | wc -l` -> 0.
- Final head (devlog plus neutral names in three test fixtures): `cargo fmt --all -- --check`, `cargo clippy -p goat2-engine-codex -p goat2-host-forge --all-targets -- -D warnings`, `cargo test -p goat2-engine-codex --test fork` (6 passed) and `cargo test -p goat2-host-forge --lib merge_proof` (20 passed) -> ok; discipline, parity and ratchets rerun below.
- Independent review (2 rounds): round 1 one P1 (unbounded merge-proof paths), fixed in `80cd398adf`;
  round 2 confirmed the fix, 0 P0/P1.

NOT RUN: `cargo test --workspace` and `cargo test -p goat2-host` (compile-checked only),
`cargo test -p goat2-host-engines` and the other ACP wrapper crate (unchanged; they wrap the ACP factory),
`pnpm -r typecheck` (generated contract TS gained only optional fields and new types), macOS and
Windows runs, a live Codex or ACP agent fork against a real runtime (fakes only).

## Open Gaps

1. Registry ACP agents (crates/goat2-host-engines/src/engine/acp/registry_engine.rs) keep fixed
   capabilities and build a fresh ACP factory per launch, so they stay on the portable fork even when
   the agent advertises session fork. Next step: carry the advertised flag on the registry source and
   delegate `fork` to the launched factory.
2. No surface asks for `mergeProof` yet. Next step: the PR panel requests it with the diff and shows
   the verdict, then the merge path can gate on `block` with `complete: true`.
3. A live fork against a real Codex app-server and an ACP agent that advertises session fork has not
   been run; the protocol is checked against the pinned 0.167.0 schema and fakes.
