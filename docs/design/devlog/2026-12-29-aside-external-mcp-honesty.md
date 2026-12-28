# Aside External MCP Capability Honesty & Bridge Requirement Hygiene

## Goal
Make GOAT 2 honestly advertise external MCP capabilities for the `aside` driver and stop requiring or injecting `goat2-acp-mcp-bridge` over per-session ACP `mcpServers` for `EngineDriver::Aside` when per-session ACP MCP injection is unsupported, while preserving Lane A2's opt-in HTTP MCP / out-of-band MCP pathways and fail-closed bridge enforcement for all other ACP drivers.

## Baseline & Audit Evidence
- Baseline `origin/goat2`: `5fdcd8358238318adedbfcb2dc0a842d2cde4b8c` (2026-12-28).
- **Inferred from reading code** (`crates/goat2-aside-acp/src/server.rs:505-610` @ `5fdcd83582`): `aside-acp` advertises neither `mcpCapabilities.http` nor `mcpCapabilities.acp` during `initialize` and ignores `mcpServers` on `session/new` (Aside manages MCP servers globally in Aside Settings).
- **Observed before fix** (`crates/goat2-host-gateway/src/mcp_servers/mod.rs:94-102, 550-558` @ `5fdcd83582`):
  - `supported_transports_for_driver_kind("aside")` returned `&[McpTransportKind::Stdio]`, falsely advertising per-session stdio MCP injection in `mcp_server.list` (`engineCompatibility`) and session resolution.
  - `resolve_for_driver_kind_with_timeout` allowed `via_gateway` HTTP entries even when `supported` was empty, which would still resolve OAuth gateway HTTP entries for drivers that support no per-session MCP transport.
- **Observed before fix** (`crates/goat2-engine-acp/src/mcp.rs:252-298` @ `5fdcd83582`):
  - `mcp_servers_for` fell through to the stdio bridge branch for `EngineDriver::Aside`, failing session startup with `EngineError::StartFailed("GOAT's MCP bridge (goat2-acp-mcp-bridge) was not found...")` when `bridge` was absent, and injecting a `McpServer::Stdio("goat", goat2-acp-mcp-bridge)` entry (plus external stdio / gateway bridge entries) with bearer credentials into an ignored `session/new` payload when `bridge` was present.
- **Observed before fix** (`crates/goat2-engine-acp/src/capabilities.rs:110-131` and `crates/goat2-engine-acp/src/engine/session.rs:134-154` @ `5fdcd83582`):
  - `negotiated_capabilities` unconditionally set `caps.tools.supports_mcp_tools = true` under the v1 assumption that every ACP agent receives GOAT's stdio bridge, contradicting `Aside::capabilities()` (`supports_mcp_tools = false`).

## Decisions
1. **External MCP honesty (`crates/goat2-host-gateway/src/mcp_servers/mod.rs`)**:
   - Remove `"aside"` from the `&[McpTransportKind::Stdio]` arm of `supported_transports_for_driver_kind` so `"aside"` returns `&[]`.
   - Guard `resolve_for_driver_kind_with_timeout` with `supported.is_empty()` so drivers without any supported per-session transport (`"aside"`, `"cursor"`, unknown) skip both direct and OAuth-gateway entries as `SkipReason::UnsupportedTransport`.
   - Preserve exact behavior for `codex`, `claudeAgent`, `opencode`, `muse`, `pi`, `omo`, `mhc`, `grok`, `antigravity`, `acpRegistry`, and `fx`.
2. **Unified built-in MCP transport selection (`crates/goat2-engine-acp/src/mcp.rs`)**:
   - Introduce `BuiltinMcpTransport` (`Http`, `Acp`, `StdioBridge`, `None`), `supports_stdio_mcp_injection(&dyn AcpFlavor)`, and `builtin_mcp_transport(&InitializeInfo, &dyn AcpFlavor)`.
   - `supports_stdio_mcp_injection` returns `false` only for `EngineDriver::Aside`.
   - When `builtin_mcp_transport` returns `BuiltinMcpTransport::None`, `mcp_servers_for` succeeds without requiring `goat2-acp-mcp-bridge`, emits no built-in stdio bridge entry, and suppresses external stdio and gateway-bridge entries.
   - Preserve opt-in HTTP MCP (`init.mcp_http && flavor.prefers_http_mcp()`), MCP-over-ACP (`init.mcp_acp`), fail-closed Private Inference (`ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED`), and fail-closed missing-bridge errors for all non-Aside ACP drivers.
3. **Negotiated capability honesty (`crates/goat2-engine-acp/src/capabilities.rs`, `crates/goat2-engine-acp/src/engine/session.rs`)**:
   - Update `negotiated_capabilities` (no shadow overload left behind) to take `has_mcp_transport: bool` and compute `caps.tools.supports_mcp_tools = base.tools.supports_mcp_tools || has_mcp_transport`.
   - Wire its sole production caller `AcpSession::negotiated_capabilities` to pass `builtin_mcp_transport(&init, flavor) != BuiltinMcpTransport::None`, preserving `supports_mcp_tools = true` for all stdio-bridge/HTTP/ACP agents and any future out-of-band Lane A2 `base.tools.supports_mcp_tools = true` override, while honestly reporting `false` for default Aside sessions.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/aside-external-mcp-honesty` | Track A Wave 2 — Lane D | `goat2-host-gateway` (`mcp_servers`), `goat2-engine-acp` (`mcp`, `capabilities`, `engine/session`, `tests/aside_mcp_hygiene`) | Base `5fdcd83582` (2026-12-28) |

## Verification Proofs
- **Red-first proof (observed before production edits)**:
  - `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-gateway supported_transports_matrix_matches_every_driver_and_rejects_unknown` -> FAILED (`left: [Stdio], right: []`).
  - `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-engine-acp --lib aside_does_not_require_or_inject_stdio_mcp_bridge` -> FAILED (`StartFailed("GOAT's MCP bridge (goat2-acp-mcp-bridge) was not found...")`).
  - `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-engine-acp --test aside_mcp_hygiene` -> 2 FAILED (`aside_starts_without_mcp_bridge_and_reports_honest_mcp_capabilities` with `StartFailed`, `aside_does_not_inject_stdio_bridge_even_when_bridge_binary_exists` injecting stdio `goat` entry), 1 PASSED (`aside_opt_in_http_mcp_works_without_stdio_bridge_and_sets_supports_mcp_tools`).
- **Green verification (observed fresh on final code)**:
  - `cargo fmt --all -- --check` -> PASS (exit 0).
  - `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-gateway -p goat2-engine-acp` -> PASS (exit 0: `goat2-host-gateway` 267 passed, 0 failed; `goat2-engine-acp` 945 unit + all integration suites incl. 3/3 `aside_mcp_hygiene`, 0 failed).
  - `CARGO_BUILD_JOBS=2 cargo clippy --locked --all-targets -p goat2-host-gateway -p goat2-engine-acp -- -D warnings` -> PASS (exit 0, 0 warnings).
  - `wc -l` on modified production `.rs` files -> `crates/goat2-host-gateway/src/mcp_servers/mod.rs` (999), `crates/goat2-engine-acp/src/mcp.rs` (889), `crates/goat2-engine-acp/src/capabilities.rs` (246), `crates/goat2-engine-acp/src/engine/session.rs` (424) — all `<= 1,000`.
  - `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
  - Independent pre-PR review (Round 1, read-only subagent): `APPROVE` (0 P0, 0 P1, 2 P2, 3 P3; P2-1 stray `versions.log` removed and P3-3 `mcp_http: true` + `prefers_http_mcp: false` unit test added before final verification).
- **NOT RUN**: full workspace `cargo test --workspace`, `goat2-host` / `goat2-host-mcp*` crates, macOS/Windows builds, live Aside desktop E2E, and UI Playwright suites (out of file-disjoint crate scope).

## Open Gaps
- **P2 (follow-up after sibling PRs unlock `engine/factory_handshake.rs` and `engine/launch.rs`)**: `crates/goat2-engine-acp/src/engine/factory_start.rs:466-490` and `crates/goat2-engine-acp/src/engine/factory_handshake.rs:303-322` still inject `GOAT_ACP_MCP_ENDPOINT` / `GOAT_ACP_MCP_AUTHORIZATION` / `GOAT_ACP_MCP_CALL` and compute `with_acp_tool_fallback` without consulting `builtin_mcp_transport`. Keep untouched until Lane A2's out-of-band HTTP MCP design finalizes whether `aside-acp` reads those env vars.
- **P3**: `crates/goat2-host-gateway/src/mcp_servers/mod.rs` sits at 999 lines; extract a submodule before adding further production code there.
