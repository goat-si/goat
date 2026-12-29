# Host Ports & MCP OAuth Gateway Monolith Splits

## Goal
Decompose 3 remaining production Rust monoliths (8,762 total lines) into cohesive submodules
(`<= 1,000` lines each), deduplicating intra-file boilerplate while preserving 100% of external
APIs, `#[serde]` wire shapes, and C4 security invariants, clearing 3 files from
`rust-file-lines-over-1000` with 0 lines in `crates/goat2-host-core/src` and 0 edits to external
crates.

## Baseline & Audit Evidence
- Base: `origin/goat2` at `4bc33b8cce27ead7bef0936cb943c97cc210584e` (2026-12-29).
- Allowlist audit (read-only): checked `scripts/`, `.github/`, and
  `crates/goat2-host/tests/vault_fence_starts.rs` — zero path-keyed allowlist entries pin
  `api.rs`, `control/settings.rs`, or `oauth/gateway.rs`.
- Original file sizes:
  - `crates/goat2-host-ports/src/api.rs`: 3,019 lines
  - `crates/goat2-host-ports/src/control/settings.rs`: 2,798 lines
  - `crates/goat2-host-mcp/src/oauth/gateway.rs`: 2,945 lines
  - Total: 8,762 lines

## Decomposition & Deduplication Decisions

### 1. `crates/goat2-host-ports/src/api.rs` (3,019L -> 2,343L across 4 files)
- `crates/goat2-host-ports/src/api.rs` (24L): facade re-exporting `goat2_host_api::*`, `WsHost`,
  `McpHost`, and every public item from `api/types.rs` so `goat2_host_ports::api::*` is 100%
  unchanged.
- `crates/goat2-host-ports/src/api/types.rs` (364L): shared port structs/enums/type aliases,
  small helper traits (`RemoteThreadView`, `ChannelOAuthCallbackApi`, `OrchestrationUi`),
  `thread_groups_not_served`, and deduplicated private default-error constructors
  (`not_available`, `not_available_boxed`, `unavailable`, `not_supported_msg`, `not_supported`,
  `memory_unavailable`). Preserves custom redacted `Debug` on `ChannelOAuthCallbackQuery`,
  `SealedSender::may_pick_saved_item`/`viewer`, and `HtmlRenderArgs`/`StorageCleanArgs` checks.
- `crates/goat2-host-ports/src/api/ws_host.rs` (994L): `WsHost` trait with deduplicated
  `not_available`/`not_available_boxed` default replies (including `start_project_clone`, which
  matches `command_error(Reason::NotAvailable, ...)` field-for-field) and transparent private
  aliases (`WatchRx`, `BoxCmdRes`, `OptArc`, `OptWatch`). All fail-closed defaults preserved.
- `crates/goat2-host-ports/src/api/mcp_host.rs` (961L): `McpHost` trait with deduplicated
  `not_supported`, `not_supported_msg`, `memory_unavailable`, and `unavailable` default replies
  (preserving `thread_set_model` `ErrorCode::FailedPrecondition` / `"not_available"` and
  `authorize_channel_action` `ErrorCode::PermissionDenied` / `"channel_action_denied"`).

### 2. `crates/goat2-host-ports/src/control/settings.rs` (2,798L -> 2,678L across 6 files)
- `crates/goat2-host-ports/src/control/settings.rs` (155L): facade re-exporting every public
  symbol (including `#[cfg(any(test, feature = "test-support"))] pub use parse::parse_cli_value;`),
  provider allowlist helpers, and `validate_update_settings_extras`.
- `crates/goat2-host-ports/src/control/settings/catalog.rs` (679L): `SettingDescriptor`,
  `ALL_SETTING_DESCRIPTORS`, key classification (`known_setting_keys`, `is_known_key`,
  `is_agent_writable`, `is_person_only`, `person_only_reason`), `redact_unknown_key`,
  `validate_read_keys`, and `agent_setting_value`.
- `crates/goat2-host-ports/src/control/settings/parse.rs` (692L): typed value parsers,
  `StrictMcpSecretSlot`/`StrictMcpServerEntry` (preserving `#[serde]` tags and
  `deny_unknown_fields`), `read_setting_json_file` (preserving regular-file check and 1 MiB
  metadata + `.take()` cap), `parse_cli_value`, `parse_human_cli_value`, plus shared helpers
  (`parse_cli_bool`, `parse_memory_dream_model`, `parse_proactive_bot`,
  `parse_allowed_model_providers`, `invalid_setting_file_error`).
- `crates/goat2-host-ports/src/control/settings/validate.rs` (292L): fail-closed agent and human
  patch/value validators preserving exact check order (empty -> person-only -> unknown -> values ->
  `agent_value_refusal` blocking `computerUseEnabled: true`).
- `crates/goat2-host-ports/src/control/settings/frames.rs` (622L): `build_update_frame`,
  `text_generation_update_frame`, `build_human_update_frame`, `build_human_update_frames`, backed
  by shared `empty_update_settings_frame` (deduplicating three 78-field `UpdateSettings` literals
  while keeping every unaddressed field `None`).
- `crates/goat2-host-ports/src/control/settings/tests.rs` (238L): all existing inline unit tests.

### 3. `crates/goat2-host-mcp/src/oauth/gateway.rs` (2,945L -> 3,206L across 8 files)
- `crates/goat2-host-mcp/src/oauth/gateway.rs` (669L): facade re-exporting all `pub`,
  `pub(crate)`, and `pub(super)` symbols for sibling `oauth/*` modules, `gateway_router`,
  `serve_gateway`, `bearer_grant`, and `handle_gateway` orchestrator (preserving RAII
  `held_changes` lock guard lifetime through dispatch and `!sends_stored_draft` non-repeatability).
- `crates/goat2-host-mcp/src/oauth/gateway/grants.rs` (189L): `GATEWAY_TOKEN_PREFIX`,
  `GatewayGrant` (redacted `Debug`), `GatewayGrants` SHA-256 token map, and `McpOAuthBroker`
  token mint/lookup/revocation methods.
- `crates/goat2-host-mcp/src/oauth/gateway/errors.rs` (250L): `GATEWAY_SIGN_IN_ERROR`,
  `AsksSignIn`, `no_store_json` (`Cache-Control: no-store` deduplicated across all refusals,
  JSON-RPC `-32001` responses, and Draft-to-Send 403s), `record_and_insufficient_scope`, and auth
  error builders.
- `crates/goat2-host-mcp/src/oauth/gateway/stream.rs` (458L): bounded readers (16 MiB / 1 MiB),
  `drain_utf8_for_redaction`, `redacted_whole`, redirect-blocking `answer_head` (3xx -> 502,
  no `Location`), `whole_back`, `read_answer`, `describe_answer`, `stream_back`, and shared
  `flush_stream_tail` deduplicating the SSE EOF flush path.
- `crates/goat2-host-mcp/src/oauth/gateway/upstream.rs` (369L): NetGuard-pinned `Upstream`
  (`prepare`, `dispatch`, `send_again`) and `resolve_upstream_auth` (configured-header 401
  refusal, 401/403 challenge recording, single refresh + Gate D-1 P1-3 host-verified replay-safety
  retry, `mark_rejected_for_account`).
- `crates/goat2-host-mcp/src/oauth/gateway/policy.rs` (618L): `evaluate_request_policy`,
  `check_d5_external_sends`, and `enforce_draft_to_send` (session scope, permanent email deletion
  block, lazy surface verification, W2-B12 tiers, D5 peeks, P1-1/P1-2/P1-4/P1-8 Draft-to-Send).
- `crates/goat2-host-mcp/src/oauth/gateway/draft_send.rs` (367L): `resolve_upstream_draft_for_url`
  and `McpOAuthBroker::execute_approved_draft_send` (P1-2 TOCTOU re-check, P1-3 live scope/policy
  re-check, P1-4 strict JSON-RPC 2.0 validation, never retry on 401).
- `crates/goat2-host-mcp/src/oauth/gateway/peer.rs` (286L): `verify_and_sync_connector_surface`,
  `verified_settings_http_url` (P1-6), `resolve_peer_draft`, and `forward_peer_mcp_call`.

## Cross-Model C4 Review
- Reviewer: Codex `anthropic/claude-opus-5-6` (`high`), `runtimeMode: "full-access"`, Round 1 on
  `3bf92f83963c9960b05b75f0d5679eee7d0e037b` vs `4bc33b8cce27ead7bef0936cb943c97cc210584e`.
- Verdict: **PASS** (0 P0, 0 P1, 0 P2; 1 optional P3).
- Addressed P3: restored inline safety comments beside `held_changes: _held_changes` and
  `!sends_stored_draft` in `crates/goat2-host-mcp/src/oauth/gateway.rs`, and ran
  `cargo test --locked -p goat2-host-ws --no-run` as recommended to verify all `WsHost` test
  doubles compile cleanly.

## Verification Proofs
Verified fresh after restoring the P3 safety comments:
- `scripts/disk-preflight.sh` -> exit 0 (104 GB free, kache 2.4.0 ok).
- `cargo fmt --all -- --check` -> exit 0.
- `cargo clippy --locked --all-targets -p goat2-host-ports -p goat2-host-mcp -- -D warnings` ->
  exit 0 (0 warnings).
- `cargo check --locked -p goat2-host-core -p goat2-host-ws -p goat2-host-mcp-dispatch -p goat2-host-cli -p goat2-host-control-runtime` ->
  exit 0 (0 errors, 0 external crate edits).
- `cargo test --locked -p goat2-host-ws --no-run` -> exit 0 (all `WsHost` test doubles compile).
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-ports` -> exit 0 (815 lib + 7
  channel_origin + 1 untrusted_json = 823 passed, 0 failed).
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-mcp --lib oauth::` -> exit 0 (220 passed,
  0 failed, 1 ignored).
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-mcp -- --skip mcp::stdio_pool::teardown_tests` ->
  exit 0 (610 passed, 0 failed, 1 ignored, 16 filtered).
- `pnpm check:ratchets` -> exit 0 (`rust-file-lines-over-1000`: 114 / 118, 3 files cleared;
  `scripts/ratchets.json` intentionally untouched to keep scope disjoint for Stage 1 batching).
- `python3 scripts/check-layers.py --manifests` -> exit 0 (80 crates, 0 without a layer, 0
  violations).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit 0 (0 findings).
- Replacement check (`rg`) -> 0 duplicate helpers left behind.
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
- `git diff origin/goat2..HEAD -- crates/goat2-host-core/src | wc -l` -> `0`.
- Max modified/new `.rs` line count -> `994` (`crates/goat2-host-ports/src/api/ws_host.rs`).

## Unrun / Environment-Affected Checks
- `NOT RUN: full workspace cargo test --workspace` (targeted `goat2-host-ports`, `goat2-host-mcp`,
  and `goat2-host-ws --no-run` + downstream `cargo check` ran locally; GitHub CI runs the full
  PR gate).
- `NOT RUN: Linux/Windows cross-OS builds` (macOS host only; CI covers cross-OS).
- Environment note: in `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-mcp`, 10 of 16
  untouched `mcp::stdio_pool::teardown_tests` (FIFO/child-group teardown) timed out at 20s in
  this agent subshell environment (`crates/goat2-host-mcp/src/mcp/stdio_pool/` has 0 diff lines).
  All 610 other `goat2-host-mcp` tests (including all 220 `oauth::` tests) passed with 0 failures;
  Stage 1 Fast CI verifies the untouched `stdio_pool` tests on a clean runner.
