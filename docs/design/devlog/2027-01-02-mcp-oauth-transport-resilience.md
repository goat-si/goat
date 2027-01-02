# MCP OAuth & Transport Resilience Pack (L1-P1-08)

## Goal

Harden GOAT 2 MCP OAuth and transport paths against concurrent token-refresh storms, sign-out/account-switch races, upstream 429 rate limits, DCR 4xx refusals when CIMD is configured, stalled SSE handshakes, unresolved `${...}` secret placeholders, token expiry during idle periods, inherited server overrides in project workspaces, and slow first-run `npx`/`uvx` package downloads without growing core-tool prompt budgets or `crates/goat2-host-core/src`.

## Baseline & Audit Evidence

- Initial baseline: `origin/goat2` at `926123a41d`; merged `origin/goat2` at `d4cdec9473b3` (2027-01-02) to preserve L1-C forbidden headers, outbound egress scan, cancellation replay filter, and `observe_reqwest_error`.
- GOAT 1 comparison (reported by C-Gate R4 `thr_4b7062dff27b4ae2b47f580e290117e3`, 2027-01-03): GOAT 1 `bd37d35b333b` `apps/server/src/auth/McpOAuth.ts:504-505` supported only `authorization_code` without single-flight epoch-fenced refresh coalescing, shared per-issuer 429 backoff, or CIMD 4xx-DCR fallback.
- Two read-only pre-implementation research passes (`RESEARCH-GATE-01`) audited lock ordering, cross-process `FileLock`, existing OAuth tests, SSE gateway semantics, contract ratchets, and `lazy-stdio` startup.
- Independent C-Gate review history (read-only `codex` / `gpt-6.3-astra` high reasoning effort):
  - **R2 (`thr_f96423edad7abefd2cfc10a7f01313a8` on `5a0f6b8df0`)**: `CHANGES_REQUESTED` — 0 P0, 6 P1 findings (production wiring for project tombstones, waking idle renewal on first login + cooling down retained failures, uncached first-run `npx`/`uvx` initialize grace, restricting 15 s SSE connect timeout to `GET` stream opens so slow `POST`/`LostCall` stay intact, fencing broker refresh flights on login commit, and fail-closed refusal of unresolved stored header placeholders before dialing) plus P2s (`clear_if_recorded_before`, 429 backoff decay window, `Debug`/serde secret redaction, `relay.rs` listen lifetime). All resolved in `ddf6ca3466`..`3c1af24756`.
  - **R3 (`thr_488a37ddcc73e50d7a8a7b5ceb5945be` on `3c1af24756`)**: `CHANGES_REQUESTED` — 0 P0, 2 P1 findings (`crates/goat2-host-mcp/src/oauth/flow/callback.rs:197-199` server-wide target epoch bump on default-account login disrupting named-account refreshes; `crates/goat2-host-mcp/src/oauth/flow/pending.rs:106-110` bumping committed-session epoch during `begin_login` so abandoned logins revoked in-flight rotated credentials). Both resolved in `566083389a`..`6df14a1ce6`.
  - **R4 (`thr_4b7062dff27b4ae2b47f580e290117e3` on `6df14a1ce6`)**: **APPROVE** — 0 P0, 0 P1.

## Decisions

- **Single-flight coalescing & epoch fencing** (`crates/goat2-host-connectors/src/token_flight.rs`, `crates/goat2-host-mcp/src/oauth/refresh.rs`, `crates/goat2-host-mcp/src/oauth/flow/callback.rs`, `crates/goat2-host-mcp/src/oauth/flow/pending.rs`, `crates/goat2-host-mcp/src/oauth/flow/revocation.rs`): leaf-mutex `tokio::sync::watch` coalescer keyed by `(server_or_connector, account)` with detached leader tasks. Pending-login supersession (`sign_in_epochs`) is kept separate from committed-session fencing (`refresh_flights`): `begin_login` only bumps `sign_in_epochs`, `complete_login` bumps only the saved account's flight epoch after persisting, and `revoke`/`revoke_account` fence target/account epochs immediately before waiting on `lock_record`.
- **Shared per-issuer 429 backoff** (`crates/goat2-host-connectors/src/token_flight.rs`, `crates/goat2-host-mcp/src/oauth/mod.rs`, `crates/goat2-host-mcp/src/oauth/refresh.rs`): bounded `IssuerBackoffTable` (256 issuers, `Retry-After` delta-seconds/HTTP-date clamped `1s..=300s`, exponential fallback `2s..=60s` with 60 s quiet decay window and `clear_if_recorded_before` so late successes never clear a sibling's newer 429).
- **CIMD 4xx-DCR fallback** (`crates/goat2-host-mcp/src/oauth/flow.rs`): `register_client_detailed` falls back to `McpOAuthClientKind::Cimd` only when a verified HTTPS metadata URL is configured, public clients are allowed, and DCR returns a non-429 4xx refusal; `429` and `5xx` propagate without fallback.
- **SSE connect deadline** (`crates/goat2-host-mcp/src/oauth/gateway/upstream.rs`, `crates/goat2-acp-mcp-bridge/src/relay.rs`): dedicated 15 s header-open timeout applied strictly to `GET` SSE stream opens (leaving `POST` RPC calls and `LostCall` intact) and `subscriptions/listen` connect headers, while routing `401`/`403` `WWW-Authenticate` challenges to auth/scope step-up handling.
- **Unresolved `${...}` secret placeholders** (`crates/goat2-contracts/src/skills_mcp/project.rs`, `crates/goat2-acp-mcp-bridge/src/endpoint_url.rs`, `crates/goat2-host-mcp/src/oauth/server_headers.rs`, `crates/goat2-host-mcp/src/oauth/fetch.rs`, `crates/goat2-host-mcp/src/oauth/gateway.rs`): linear detector catching raw and percent-encoded (`$%7B...%7D` / `%24%7B...%7D`) placeholders in URLs and stored headers, failing closed before dialing.
- **Background idle early-renewal** (`crates/goat2-host-mcp/src/oauth/refresh.rs`, `crates/goat2-host-mcp/src/oauth/records.rs`, `crates/goat2-host-mcp/src/oauth/flow/callback.rs`): `renew_expiring_records` (5-minute lead window capped at half lifetime, 30 s transient cooldown, 300 s rejected cooldown) integrated into `spawn_record_reconcile` and woken via `revoke_wake` on first login save.
- **Project `{ "disabled": true }` tombstones** (`crates/goat2-contracts/src/skills_mcp/project.rs`, `crates/goat2-host-gateway/src/mcp_servers/resolve.rs`, `crates/goat2-host-mcp/src/oauth/inject.rs`, `crates/goat2-host-core/src/core/mcp_oauth_scope.rs`): strictly narrowing `.mcp.json` tombstone loader (regular file check + 2 MiB cap, never injecting untrusted commands/URLs) wired through `HostOAuthScope::project_mcp_overrides` via `crate::worktree::wiring::thread_cwd_candidate` (`raw-engine-cwd-reads = 0`, `<= +0 net` lines in `crates/goat2-host-core/src`).
- **First-run `npx`/`uvx` 8 s non-blocking startup grace** (`crates/goat2-acp-mcp-bridge/src/lazy_stdio.rs`, `crates/goat2-acp-mcp-bridge/src/lazy_stdio/proxy.rs`, `crates/goat2-acp-mcp-bridge/src/lazy_stdio/routing.rs`): `DEFAULT_PACKAGE_STARTUP_GRACE = 8s` replies synthetically to uncached `initialize` (`0.0.0-starting`, `tools.listChanged: true`), serves empty `tools/list` (`+0 B` prompt budget) and non-blocking `status: "starting"` for `tools/call` while download continues up to `start_timeout` (60 s), then replays/emits `notifications/tools/list_changed` when ready.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/mcp-oauth-transport-resilience` | L1-P1-08 (`thr_4d3a3e9cf7ae47ef823d38ec215f5a69`) | MCP OAuth & Transport Resilience Pack | `6df14a1ce6` + devlog commit (2027-01-03) |

## Verification Proofs

Observed on `6df14a1ce6` (and unchanged crates on `3c1af24756`):

- `cargo test -p goat2-contracts --lib skills_mcp`: 8 passed, 0 failed (`6df14a1ce6`).
- `cargo test -p goat2-contracts --test w4_3_skills_mcp --test generated --test roundtrip`: 67 passed, 0 failed (`06476862f2`, `goat2-contracts` unchanged since).
- `cargo test -p goat2-host-connectors --lib token_flight`: 2 passed, 0 failed (`6df14a1ce6`); full `cargo test -p goat2-host-connectors --lib`: 172 passed, 0 failed (`d960d34402`, unchanged since).
- `cargo test -p goat2-acp-mcp-bridge --lib --test lazy_stdio`: 46 + 23 = 69 passed, 0 failed (`3c1af24756`, unchanged since).
- `cargo test -p goat2-host-gateway --lib mcp_servers`: 31 passed, 0 failed (`3c1af24756`, unchanged since).
- `cargo test -p goat2-host-mcp --lib oauth::`: 230 passed, 0 failed, 1 pre-existing ignored (`566083389a`, plus `oauth::refresh::tests::` 3/3 passed on `6df14a1ce6`).
- `cargo clippy -- -D warnings`: 0 warnings across `goat2-acp-mcp-bridge --all-targets`, `goat2-host-gateway --all-targets`, `goat2-host-connectors --all-targets`, `goat2-host-mcp --all-targets`, `goat2-host-core --lib`, and `goat2-contracts --all-targets`.
- `pnpm check:ratchets`: PASS (`prompt-budget 13877/14733`, `file-lines-over-1000 0/0`, `rust-file-lines-over-1000 26/26`, `test-files-over-1000 282/311`).
- `python3 scripts/check-layers.py --manifests`: PASS (`80 crates, 0 without a layer, 0 layer violations`).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS (`0 finding(s)` on `6df14a1ce6`).
- `git diff --numstat origin/goat2 -- crates/goat2-host-core/src`: `<= +0 net` (`raw-engine-cwd-reads = 0`).
- Disjointness check: `crates/goat2-host-mcp/src/mcp/http.rs`, `crates/goat2-host-mcp/src/oauth/net_guard.rs`, and quota projection untouched; all 27 changed files < 1,000 lines (max 998).
- C-Gate R4 independent review (`thr_4b7062dff27b4ae2b47f580e290117e3` on `6df14a1ce6`): **APPROVE** (0 P0, 0 P1).
- `NOT RUN:` Full workspace `cargo test --workspace` (Stage 3 / `lane=full`), macOS/Windows cross-OS test runs, `DISCIPLINE_TRAIN=1` (train-manifest only; feature PR runs `node scripts/check-discipline.ts origin/goat2 HEAD`).

## Open Gaps

- Push `feat/mcp-oauth-transport-resilience`, open PR against `goat2`, verify Stage 1 CI (`PR Fast Gate` and `Repo Ratchets & Bloat Gate`) green on exact head, clean `target/`, and hand off `READY_TO_MERGE` (`authority.merge = false`).
