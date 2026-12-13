# PRD Part 2 §4 + §5: `readOnlyHint` Write-MCP `"Always allow"` Block Gate & MCP Process Supervisor

Base: `origin/goat2` @ `3798426838`. Class: C4 (security boundary).
Constraint: **0 net lines added to `crates/goat2-host-core/src/`**.

## Summary of Changes

1. **Part 2 §4 — `readOnlyHint` Write-MCP `"Always allow"` Block Gate, Folder-Scoped Revocation & Safety Classifier Ceiling (`crates/goat2-host-mcp/src/mcp/tool_approval_policy.rs`)**
   - `McpApprovalPolicy` with strict fail-closed default `mcp_write_tools_always_allow: false`.
   - `McpToolAnnotations` (`readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint`) with fail-closed `from_tool_json` parsing and `is_strictly_read_only()` requiring `readOnlyHint == Some(true)` AND `destructiveHint != Some(true)`.
   - `evaluate_approval_request` & `downgrade_unauthorized_always_allow` returning `ERR_WRITE_MCP_ALWAYS_ALLOW_BLOCKED` (`PermissionDenied`, non-retryable).
   - `McpToolApprovalStore`: bounded (`4096`), thread-safe, durable atomic JSON persistence (0600 on Unix, fail-closed on corrupt/unreadable files), keyed by canonical 3-tuple `(server_id, tool_name, canonical_workspace_root)` using `std::fs::canonicalize` / realpath to block symlink bypasses, optionally bound to server config and tool schema SHA-256 fingerprints (`McpGrantFingerprints`) to block server replacement and silent schema rug-pulls.
   - Runtime `check_always_allow` ignores previously persisted grants fail-closed whenever `mcp_write_tools_always_allow == false` and live annotations are not strictly read-only.
   - Per-folder revocation (`revoke_folder`, `revoke_folder_server`, `revoke_tool`) isolating unrelated folders.
   - Unoverridable safety classifier ceiling (`evaluate_safety_ceiling`): `SafetyClassifierVerdict::Block` can never be overridden by `PreToolUseHookDecision::Allow`.

2. **Part 2 §5 — MCP Process Supervisor (`5/10min` Restart Cap + Fail-Closed Quarantine, `crates/goat2-host-mcp/src/mcp/process_supervisor.rs` + `crates/goat2-acp-mcp-bridge/src/lazy_stdio.rs`)**
   - Deterministic `McpProcessSupervisor` FSM (`Stopped`, `Starting`, `Running`, `IdleStopping`, `Crashed`, `Quarantined`, `FailedClosed`) with `*_at(..., now: Instant)` transitions, `MAX_RESTARTS = 5` inside `WINDOW = 600s`, exponential backoff (`1s..30s`), fail-closed `FailedClosed` on sandbox/env setup failure (never falling back to unsandboxed mode), idle-stop gating on `in_flight_calls == 0 && active_subscriptions == 0`, bounded capacity never evicting `Quarantined`/`FailedClosed`/`Running` entries, and explicit `manual_restart_at` recovery.
   - Safe cross-OS Python executable probe (`validate_python_executable` / `probe_local_python_executable`) rejecting Windows Store app execution alias stubs and unconfigured macOS Command Line Tools shims.
   - Real stdio process lifecycle enforcement in `crates/goat2-acp-mcp-bridge/src/lazy_stdio.rs` (`DEFAULT_MAX_CRASHES_IN_WINDOW = 5`, `DEFAULT_CRASH_WINDOW = 600s`) transitioning into `McpServerQuarantined` fail-closed without spawning further child processes.

3. **Host Dispatch Enforcement (`crates/goat2-host-mcp-dispatch/src/mcp/control_extended/mcp_servers.rs`)**
   - `evaluate_external_mcp_tool_approval` combining the unoverridable safety classifier ceiling, `mcp_write_tools_always_allow` policy ceiling, and folder-scoped `McpToolApprovalStore`.
   - `overlay_supervisor_status` surfacing `quarantined` / `failed_closed` supervisor state and diagnostics onto `mcp_server.status`.

## Verification Status

- [x] A-Gate plan audit (Codex `gpt-6.1-terra` `xhigh`)
- [x] Build & focused tests (`tool_approval_policy` 11/11, `process_supervisor` 7/7, `lazy_stdio` real-process E2E 15/15 including 5-crash quarantine & cross-session persistence, `control_extended` 5/5)
- [x] Dual C-Gate reviews (2 rounds, Codex `gpt-6.1-terra` `xhigh`): hardened late-crash terminal state guards, mandatory server/schema fingerprints, process-wide per-path durable file lock, merged on-disk quarantine persistence with fail-closed corruption handling, and strict CLI flag validation.
- [x] `cargo fmt --all --check` (0) & `cargo clippy -p goat2-host-mcp -p goat2-host-mcp-dispatch -p goat2-acp-mcp-bridge --all-targets --no-deps -- -D warnings` (0)
- [x] `node scripts/check-discipline.ts origin/goat2 HEAD` (`0 finding(s)`) & `pnpm run check:ratchets` (0 regressions; `crates/goat2-host-core/src/` = 0 lines changed)
- NOT RUN: macOS / Windows native test execution (verified cross-OS compilation structure and CI Fast Windows Rust check on PR).
