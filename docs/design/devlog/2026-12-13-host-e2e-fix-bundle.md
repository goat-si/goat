# Host E2E Fix Bundle (#5822, #5820, #5819, #5818, #5817)

## Goal

Fix five host/Linux/macOS E2E defects on `goat2` (`origin/goat2` @ `3981a027f9f4`):

1. **#5822** (`Closes #5822`): Persist a sealed, non-authenticating pending-revocation record before deleting an MCP OAuth record on removal/sign-out, and retry RFC 7009 revocation across network outages and host restarts until upstream accepts or permanently rejects it.
2. **#5820** (`Refs #5820` — in-repo partial fix): Surface pre-dispatch `AdapterError::Transport` failures during `handle_bind` as `Effect::NotSent` `phone_unavailable` refusals with actionable diagnostics rather than `unknown_outcome` (`possibleCommit: true`), while preserving `Effect::Unknown` for post-bind input calls. *(Rebuilding and publishing the external `agent-iphone` Linux x86_64 archive on Ubuntu 22.04 glibc 2.35 in `goat-si/agent-iphone-releases` remains external and cannot be closed solely from this repository.)*
3. **#5819** (`Closes #5819`): Reconcile crash-interrupted Computer Use `attempted` audit rows at host startup by appending one idempotent, privacy-safe `unknown` row (no target window/bundle attribution) for each dangling attempt whose owning run settled as interrupted/unknown.
4. **#5818** (`Closes #5818`): Consume `BridgeWsRunner`'s `watch::Receiver<BridgeWsState>` in `spawn_bridge_ws_worker` to transition enabled managed OAuth Slack connections (`!has_app_token` with OAuth bundle) between `Reconnecting`/`Connecting` and `Connected` without touching `Disabled`, `Error`, or BYOB Socket Mode rows; refresh `useBotChannelsHost` while any connection is `connecting` or `reconnecting`.
5. **#5817** (`Closes #5817`): Ensure fresh-thread scheduled-task dispatch awaits `host.providers_ready(...)` when the live provider catalog is absent or unsettled so a headless server selects an available authenticated provider (e.g. `claudeAgent`) instead of falling back to unconfigured `codex`.

## Baseline & Audit Evidence

- **Baseline commit**: `3981a027f9f4b4d2e73120c366722bc788bc5f52` (`origin/goat2`, 2026-12-13).
- **Root-cause verification (read directly on baseline)**:
  - **#5822**: `crates/goat2-host-mcp/src/oauth/records.rs:65-72` and `crates/goat2-host-mcp/src/oauth/flow.rs:610-655` remove the sealed `McpOAuthRecord` before calling best-effort `revoke_upstream`, which drops network failures with only a debug log.
  - **#5820**: `crates/goat2-host-screen/src/screen/phone_engine_handlers.rs:43,60` passes `Effect::NotSent` to `map_adapter_error`, but `crates/goat2-host-screen/src/screen/phone_engine_support.rs:541` unconditionally maps `AdapterError::Transport(_)` to `unknown_phone_error("transport_error")` (`Effect::Unknown`).
  - **#5819**: `crates/goat2-host-cua/src/cua/engine/app_engine.rs:32-36,119-141` writes `Phase::Attempted` synchronously before `call_inner` and the terminal row only after return; host startup (`crates/goat2-host-core/src/core/host_lifecycle.rs:44-66`) settles interrupted runs without reconciling dangling audit attempts.
  - **#5818**: `crates/goat2-host-channels/src/slack/mod.rs:437-442` reloads enabled connections as `Reconnecting`; `crates/goat2-host-channels/src/unified_runtime.rs:1328-1333` discards `BridgeWsRunner`'s state receiver; `apps/web/src/settings/botChannelHostAdapter.ts:344-361` only loads on mount/reconnect/retry.
  - **#5817**: `crates/goat2-host-core/src/scheduled_tasks/runner/dispatch.rs:255-257,529-568` reads `host.inner.providers.current()` synchronously without calling `host.providers_ready(...)` (`crates/goat2-host-core/src/core/host_threads.rs:418-430`).

## Decisions

1. **#5822 sealed revocation queue (Option 1 + A-gate P1-2 crash-atomicity)**: Store pending revocations under a separate reserved secret prefix (`mcp-oauth-revoke-<uuid>`) with distinct AAD (`goat2-mcp-oauth-revoke-v1\0` + queue id) in `McpOAuthTokenStore`. Write the pending revocation *before* removing the live `McpOAuthRecord`, AND guard the crash window between those two writes: `load_usable` / `reconcile_records` under `refresh_lock(server)` checks if a live record matches any pending revocation for `server` by token identity (never deleting a newer sign-in with different tokens) and removes the stale live record before returning/revoking. Retry per-token (`refresh_token` and `access_token` independently cleared upon 2xx or permanent non-408/429 4xx) with exponential backoff on a timed wake in `spawn_record_reconcile` independent of settings changes, bounded to 7 days of retention (logged explicitly on expiry; no raw HTTP bodies or tokens logged).
2. **#5820 honest partial scope (`Refs #5820` + A-gate P1-1 isolation)**: Keep shared `map_adapter_error` unchanged so post-bind input calls (including digitizer touch BEGIN at `phone_engine_handlers.rs:329-343`) preserve `Effect::Unknown` on `AdapterError::Transport`. Add a dedicated `map_bind_adapter_error` used exclusively in `handle_bind` (`phone_engine_handlers.rs:43,60`) to map pre-dispatch `AdapterError::Transport` to `Effect::NotSent` `phone_unavailable`. Leave `#5820` open until the external `agent-iphone` Linux x86_64 glibc-2.35 archive is published and pinned.
3. **#5819 append-only startup reconciliation (+ A-gate P2 durability)**: Add `AuditLog::reconcile_interrupted_attempts` in `crates/goat2-host-cua` (keeping `goat2-host-core` line growth minimal) and invoke it during `Host::start` after `settle::settle_interrupted_runs` and before `resume_queued_runs`. Scan active + rotated audit generations under the `AuditLog` writer lock, sanitize parsed fields, bound scan work, and query durable thread-store run outcomes (not just `StartupReport.settled`) so a second crash between store settlement and audit append still recovers on the next start. Never mutate prior lines; never synthesize `window`/`bundle`; remain idempotent across repeated restarts.
4. **#5818 managed transport sync + transitional refresh (+ A-gate P2 hygiene)**: Identify managed Slack connections by `!has_app_token` plus an existing `slack_oauth` bundle (`manager_views.rs:229`). Initialize the watcher from current `BridgeWsState`, handle `Revoked`/shutdown, and update in-memory status atomically without overwriting `Disabled`/`Error` or BYOB rows. In `useBotChannelsHost`, guard against stale async load responses overwriting newer edits and poll only while a row is `connecting` or `reconnecting` inside the single existing `useEffect`.
5. **#5817 wait for settled provider catalog (+ A-gate P1-3 zero-provider/timeout clarity)**: In `dispatch.rs` fresh-thread branch, await `host.providers_ready(crate::providers::FIRST_LIST_WAIT).await` before `resolve_new_thread_defaults` when the catalog is missing or unsettled. In `resolve_new_thread_defaults`, reject `ServerProviderState::Disabled` entries in the main-bot fallback when a settled catalog is present so a host with no usable provider records a failed firing without creating a thread.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip SHA (date) |
|---|---|---|---|
| `goat/7e8174cc` | E2E fix bundle | #5822, #5820 (partial), #5819, #5818, #5817 | `3981a027f9f4` (2026-12-13, baseline) |

## Verification Proofs

- `cargo fmt --check` -> exit 0
- `cargo clippy -p goat2-host-secrets -p goat2-host-mcp -p goat2-host-screen -p goat2-host-channels -p goat2-host-cua -p goat2-host-core --tests -- -D warnings` -> exit 0 (0 warnings)
- `cargo test -p goat2-host-secrets mcp_oauth_store` -> 6 passed; 0 failed
- `cargo test -p goat2-host-mcp oauth::tests::records::` -> 16 passed; 0 failed (includes network-outage restart retry, crash-window non-authenticating guard, and DNS-resolution-failure retry)
- `cargo test -p goat2-host-screen bind_transport_error` -> 2 passed; 0 failed (RED on base -> GREEN; includes post-bind `Effect::Unknown` negative regression)
- `cargo test -p goat2-host-channels managed_transport_status_transitions_only_enabled_managed_rows` -> 1 passed; 0 failed
- `cargo test -p goat2-host-cua reconciles_dangling_interrupted_attempt_once_and_preserves_live_and_terminal_rows` -> 1 passed; 0 failed
- `cargo test -p goat2-host-core scheduled_tasks::tests::` -> 23 passed; 0 failed (RED on base -> GREEN for fresh headless server provider wait)
- `pnpm --filter @goat2/web exec vitest run src/settings/botChannelHostAdapter.test.tsx` -> 2 passed; 0 failed
- `pnpm -r typecheck` -> exit 0 (21 workspace projects)
- `pnpm check:ratchets` -> exit 0 (`host-core-src-lines` 119802 / 119810, `react-effect-hooks` 139 / 139, `react-effect-hooks-justified` 397 / 397)
- `pnpm check:i18n` -> exit 0 (9 languages, 0 missing keys, 0 problems)
- `pnpm check:frontend --changed origin/goat2` -> exit 0 (0 new violations)
- `pnpm check:parity` -> exit 0 (0 findings)
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit 0 (0 findings)
- `NOT RUN:` full workspace `cargo test --workspace`, Playwright desktop E2E, live Ubuntu 22.04 Android emulator smoke test (blocked externally by `agent-iphone-releases` glibc 2.38/2.39 binary), and opt-in `ci:*` workflows (Fast CI only per policy).

## Open Gaps

1. **#5820 (P1 external)**: Rebuilding `agent-iphone` Linux x86_64 on Ubuntu 22.04 (glibc 2.35), publishing a new immutable release to `goat-si/agent-iphone-releases`, and pinning the new archive/SHA-256 in `crates/goat2-phone/src/pin.rs` remains outside this repository's build scope.
