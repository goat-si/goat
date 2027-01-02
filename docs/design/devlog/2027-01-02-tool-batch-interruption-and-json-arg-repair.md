# Tool-Batch Interruption Semantics & Safe MCP Tool-Arg JSON Repair

## Goal
1. Provide deterministic sequential tool-batch interruption semantics in `crates/goat2-host-mcp-dispatch/src/`:
   - Mark any interrupted in-flight call's effect disposition as `unknown` (never `skipped` or `not_started`) so retries/planners do not blindly replay side-effecting calls.
   - Emit terminal `PostToolUse` hook notifications keyed 1-to-1 on paired `tool_call_id` for all trailing unexecuted calls cancelled by a mid-batch stop (and the interrupted in-flight call).
   - Stamp interrupt and steer rejections with a monotonic `execution_generation: u64` fence so stale late-arriving interrupt/steer requests fail cleanly with `generation_mismatch`.
2. Provide safe trailing-garbage JSON repair and stray nested routing wrapper-key stripping in `crates/goat2-acp-mcp-bridge/src/`:
   - Lex balanced `{...}` object boundaries on LLM-emitted MCP tool JSON.
   - Fail closed on duplicate keys at any nesting depth (including Unicode-escaped duplicates) and on ambiguous parameter tags or non-markup/multi-value tails.
   - Repair only provably contentless, single-char closing delimiter, or safe tool-description XML markup tails.
   - Strip undeclared stray nested routing wrapper keys (`namespace`, `toolName`) with value-free structured telemetry.

## Baseline & Audit Evidence
- Baseline commit: `926123a41d` (`origin/goat2`, 2027-01-02).
- Research Gate (`RESEARCH-GATE-01`) read-only lanes completed before planning:
  - Architecture & wiring lane (`951980b3-7c50-434c-bddf-da381a199a9f`): verified no pre-existing `PostToolUse` Rust types or sequential tool-batch state machine; mapped all callers of `goat2_acp_mcp_bridge::tool_preflight` (`relay.rs`, `lazy_stdio/routing.rs`, `goat2-host-mcp/src/oauth/tool_lists.rs`, `goat2-engine-acp/src/mcp_report.rs`) and `goat2_host_mcp_dispatch` (`McpSurface`, `mcp_thread_interrupt`, `mcp_thread_stop`, `mcp_thread_send`).
  - Security & edge-case lane (`89e90122-041b-4c35-b239-ed0d34c6dd75`): identified `relay.rs` check-before-strip ordering bug, raw line forwarding hazard when malformed JSON collapses to `Value::Null`, schema-preservation requirements for declared `namespace`/`toolName` keys (including opaque `composes`/`patternProperties` schemas), and repo ratchets (`rust-production-unwrap-expect`, `rust-file-lines-over-1000`, `goat2-host-core/src +0 net`).

## Decisions
1. Keep all production changes strictly inside owned crates (`crates/goat2-host-mcp-dispatch/src/`, `crates/goat2-acp-mcp-bridge/src/`), maintaining `+0` net lines in `crates/goat2-host-core/src/` and zero new crate dependencies.
2. Implement `crates/goat2-host-mcp-dispatch/src/tool_batch.rs` (+ `tool_batch_tests.rs`) as a deterministic state machine and `(host_generation, ThreadId)` registry wired into `mcp_thread_interrupt`, `mcp_thread_stop`, and `mcp_thread_send` rejections without altering existing response shapes when no batch is active.
3. Implement `crates/goat2-acp-mcp-bridge/src/tool_arg_repair.rs` (+ `tool_arg_repair_tests.rs`) with zero-dependency balanced object lexing and `serde_json`-exact duplicate-key scanning, schema-aware `DeclaredKeyPaths` in `tool_preflight.rs`, and full wiring in `relay.rs` (sanitize + strip before `refusal`), `lazy_stdio/routing.rs`, `main.rs`, and `lib.rs`.
4. Emit only value-free structured JSON telemetry (tool name, key name, JSON pointer, count, tail kind) so raw argument values never leak to stderr or event spools.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip SHA (date) |
|---|---|---|---|
| `feat/tool-batch-interruption-and-json-arg-repair` | current lane | `crates/goat2-host-mcp-dispatch/src/`, `crates/goat2-acp-mcp-bridge/src/` | pending commit (2027-01-02) |

## Verification Proofs
- `pnpm check:ratchets` -> PASS (exit 0, 2027-01-02).
- `cargo fmt --all -- --check` -> PASS (exit 0, 2027-01-02).
- `cargo clippy -p goat2-acp-mcp-bridge --all-targets -- -D warnings` -> PASS (0 warnings, 2027-01-02).
- `cargo test -p goat2-acp-mcp-bridge` (with real Python on `PATH`) -> PASS (96 passed, 0 failed: `lib` 42, `lazy_stdio` 23, `bridge` 14, `cli` 2, `redirects` 1, `session_recovery` 14).
- `cargo clippy -p goat2-host-mcp-dispatch --lib -- -D warnings` -> PASS (0 warnings, 2027-01-02).
- `cargo test -p goat2-host-mcp-dispatch --lib tool_batch` -> PASS (4 passed, 0 failed, 2027-01-02).
- `cargo test -p goat2-host-mcp-dispatch --lib cancel_pending_start_tests` -> PASS (6 passed, 0 failed, 2027-01-02).
- `cargo test -p goat2-host-mcp-dispatch --lib thread_send_validation` -> PASS (1 passed, 0 failed, 2027-01-02).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS (0 findings, 2027-01-02).
- `git diff --stat origin/goat2..HEAD -- crates/goat2-host-core/src/` -> 0 files changed (`+0` net).
- Independent C-Gate review round 1 identified 6 P1 items (TOCTOU unconditional interrupt across `.await`, mutex-held sink callback / unbounded history & registry, malformed `HttpRelay::send_raw_with` pass-through, object-typed duplicate keys, schema-preservation for dynamic `object` schemas & `Checks::Gateway`); all 6 resolved and re-verified before round 2 sign-off.
- `NOT RUN:` full workspace tests (scoped to touched crates and Stage 1 PR Fast Gate).

## Open Gaps
- Independent C-Gate round 2 sign-off, push branch, open PR against `goat2`, verify Stage 1 green, clean up build artifacts.
