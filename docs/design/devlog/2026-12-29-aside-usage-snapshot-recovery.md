# Aside Usage Dashboard Snapshot, Quota/Auth Error Classification & Tool Hint Hygiene

## Goal

Give Aside first-class parity with Codex, Claude, Grok, and Antigravity in `goat2-engine-acp` without overlapping Lane A1 (`crates/goat2-engine-acp/src/agents/aside.rs` and `crates/goat2-aside-acp/`):

1. Emit real `ProviderUsageSnapshot` updates into GOAT 2's Usage Dashboard from `aside-acp`'s `model._meta.usage` (`AsideUsageSummary`) inside `probe_instance_full`, clearing stale snapshots when unauthenticated/disabled/empty and preserving them on closed-browser/timeout/omitted-billing probes.
2. Provide reusable Aside prompt auth and quota/credit/billing classification helpers in `usage_limit.rs` and wire `driver == "aside"` into `prompt_account_signal` so `-32000` (`ERR_AUTH_REQUIRED`), `-32002` (`ERR_RATE_LIMITED`), weekly credits / credit limit / `PAYMENT_REQUIRED` errors map cleanly without false positives on `browser_closed` or tool/MCP refusals.
3. Suppress the unreachable `$GOAT_ACP_MCP_CALL` shell fallback hint for Aside sessions, since Aside executes tools inside Aside's own background daemon / browser process rather than as children of `aside-acp`.

## Baseline & Audit Evidence

- Baseline commit: `8d6554eaa5` (`origin/goat2`, 2026-12-28).
- Inferred from reading code at `8d6554eaa5`:
  - `crates/goat2-aside-acp/src/usage.rs:10-23` defines `AsideUsageSummary` (`planSlug`, `planName`, `remainingPercent`, `usedPercent`, `resetsAt`, `addOnCredits`, `isTrial`), serialized into `model._meta.usage` at `crates/goat2-aside-acp/src/catalog.rs:584-586`.
  - `crates/goat2-engine-acp/src/probe.rs:359-450` dispatched only `"antigravity"` and `"grok"` in `probe_instance_full`, falling through to `ProbeUsageUpdate::Unchanged` for `"aside"`.
  - `crates/goat2-aside-acp/src/errors.rs:9-12,153-163` defines `ERR_AUTH_REQUIRED = -32000` (`data.kind = "signed_out" | "auth_required"`), `ERR_RATE_LIMITED = -32002` (`data.kind = "rate_limited"`), `BrowserClosed` (`-32603`, `data.kind = "browser_closed"` — message still says "Open Aside and sign in first"), and `RemoteUnavailable` (`-32603`, `data.kind = "remote_unavailable"`, including `PAYMENT_REQUIRED`).
  - `crates/goat2-engine-acp/src/engine/factory_handshake.rs:303-322` passed `has_bridge_call = true` into `with_acp_tool_fallback` (`crates/goat2-engine-acp/src/engine/launch.rs:41-68`) for every ACP driver including `"aside"`, instructing Aside models to run `$GOAT_ACP_MCP_CALL`.
- Observed red-first failures before implementation (against `8d6554eaa5`):
  - `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-engine-acp --lib -- probe_instance_full_emits_aside_usage_snapshot_and_clears_when_unauthenticated aside_quota_billing_and_auth_signals_classify_cleanly` -> 2 failed (`expected Usage Dashboard Snapshot, got Unchanged` in `probe.rs`; `is_rate_limit_or_quota(-32603, "credit limit reached")` returned `false` in `usage_limit.rs`).

## Decisions

1. **Single-session Aside status + usage probe** (`crates/goat2-engine-acp/src/probe_aside.rs:163-376`, `crates/goat2-engine-acp/src/probe.rs:442-446`): Added `aside_usage_meta_to_snapshot` and `check_aside_provider_status_with_usage` so `probe_instance_full` for `"aside"` extracts both `ProviderProbeResult` and `ProbeUsageUpdate` from one bounded ACP probe session (no second process spawn). `check_aside_provider_status` delegates to it.
2. **Exact wire-code & anti-false-positive alignment** (`crates/goat2-engine-acp/src/usage_limit.rs:299-485,574-620`):
   - Added `ASIDE_AUTH_REQUIRED_CODE = -32000` and `ASIDE_RATE_LIMITED_CODE = -32002` matching `crates/goat2-aside-acp/src/errors.rs:9-10`.
   - Added reusable `classify_aside_prompt_auth_error` and `classify_aside_prompt_usage_limit` (ready for a 5-line follow-up binding in `crates/goat2-engine-acp/src/agents/aside.rs` once Lane A1 lands) and wired `driver == "aside"` into `prompt_account_signal`.
   - Tightened shared `is_rate_limit_or_quota` to qualified/generic markers only (excluding `payment_required` and unqualified `weekly credits`) and restricted Aside text inspection to sanitized `error.message` with explicit `browser_closed` and `invalid_selection | aside_offline | cancelled` exclusions so tool/MCP 401/402/403 refusals cannot quarantine accounts.
3. **Driver-gated bridge call hint** (`crates/goat2-engine-acp/src/engine/launch.rs:40-59`, `crates/goat2-engine-acp/src/engine/factory_handshake.rs:307-322`): Added `driver_inherits_bridge_call_env` (`driver != "aside"`) and `with_acp_tool_fallback_for_driver`, keeping `with_acp_tool_fallback` unchanged so existing `protocol_v2_tests.rs` assertions remain intact.
4. **Disjoint file scope**: Left `crates/goat2-engine-acp/src/agents/aside.rs`, `crates/goat2-aside-acp/`, and `crates/goat2-host-core/src/` untouched.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/aside-usage-snapshot-and-recovery` | Track A Wave 2 Lane A | `crates/goat2-engine-acp/src/{probe_aside,probe,usage_limit,engine/launch,engine/factory_handshake}.rs` + devlog | `f0569ee97b` (2026-12-28) |

## Verification Proofs

Observed now on `f0569ee97b`:
- `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-engine-acp` -> exit 0 (`949 passed; 0 failed` unit tests + all integration test targets green, 0 failures).
- `CARGO_BUILD_JOBS=2 cargo clippy --locked --all-targets -p goat2-engine-acp -- -D warnings` -> exit 0 (0 warnings).
- `cargo fmt --all -- --check` -> exit 0.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit 0 (`discipline: 0 finding(s)`).
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
- Independent read-only pre-PR review (2 rounds via isolated `research` subagent):
  - Round 1 on `a3ed0a5ef0`: `REQUEST_CHANGES` (2 P1 in `usage_limit.rs` on shared `is_rate_limit_or_quota` / tool-refusal anti-false-positive boundaries, 4 P2, 2 P3).
  - Round 2 on `f0569ee97b`: `APPROVE` (0 P0, 0 P1, 0 P2, 0 P3).

NOT RUN:
- Cross-model Opus 5.6 review via GOAT `task.create`: returned `permission_denied (depth_limit: a worker thread cannot start children (depth 1))`; substituted with 2-round independent fresh-context read-only subagent review.
- Workspace-wide `cargo test --workspace` and `pnpm check:ratchets` (scoped to `goat2-engine-acp`; zero changes in `goat2-host-core/src` or JS/TS packages).

## Open Gaps

1. **CLOSED (2026-12-29, `feat/aside-agent-recovery-and-slash-defusal`) — Bind Aside flavor prompt hooks (`crates/goat2-engine-acp/src/agents/aside.rs`)**: Wired `Aside::is_prompt_auth_error`, `Aside::prompt_usage_limit`, `Aside::defuses_untrusted_slash_commands`, and `Aside::untrusted_slash_command_fallbacks` (`&["proactive"]`), and hardened the classifiers in `usage_limit.rs` / `usage_limit_aside.rs`. See [2026-12-29-aside-agent-recovery-slash-defusal.md](./2026-12-29-aside-agent-recovery-slash-defusal.md).
