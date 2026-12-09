# Centralized MCP OAuth 2.1 gateway (Nightly .4, W4-5)

## Goal
A person signs in once per external HTTP MCP server in GOAT 2. GOAT keeps the tokens encrypted, refreshes them,
and every engine (Codex, Claude, Cursor/OpenCode/Pi, and the stdio-only ACP family: Grok, Antigravity, ACP registry)
reaches that server through one host gateway, so no engine sees the upstream token and no provider keeps its own copy.

## Baseline & Audit Evidence
Baseline `origin/goat2` `ae6a3d309475c2f616c7ccfc9037f3fd2901d45e` (2026-12-09).

Inferred from reading code at the baseline:
- External MCP servers live in `HostSettings.mcp_servers` (`crates/goat2-contracts/src/skills_mcp.rs`), secrets in
  `McpServerStore` (`crates/goat2-host-gateway/src/mcp_servers/mod.rs`), resolved per session in
  `crates/goat2-host-core/src/core/actor/permit.rs` (two call sites) into `SessionSpec.external_mcp_servers`.
- HTTP servers are passed straight to HTTP-capable drivers with their static headers; stdio-only drivers
  (`grok`, `antigravity`, `acpRegistry`, `fx`) skip them (`supported_transports_for_driver_kind`).
- No OAuth support for external MCP servers exists; engines that do their own OAuth keep per-provider tokens.
- `goat2-acp-mcp-bridge` already relays stdio to any streamable HTTP MCP endpoint (`GOAT_ACP_MCP_ENDPOINT`,
  `GOAT_ACP_MCP_AUTHORIZATION`), so stdio-only engines can reach an HTTP gateway through it.
- `http_guard` rejects any `Origin` on `/mcp` and `/mcp/*` paths (`crates/goat2-host-kit/src/http_guard.rs`).
- Bot `tools.mcpServers` allowlists are validated (`crates/goat2-host-core/src/bot/tools.rs`) but not applied to
  external servers at session start; the only gate is the `personal_vaults` capability.

## Plan
1. Contracts (`crates/goat2-contracts/src/mcp_oauth.rs`, TS regenerated): `McpOAuthState`, `McpOAuthConnection`,
   `McpOAuthStatusResponse`, `McpOAuthLoginRequest`/`Response`, `McpOAuthRevokeRequest`, paths.
2. Encrypted token store (`crates/goat2-host-secrets/src/mcp_oauth_store.rs`): one AES-256-GCM sealed record per
   server in `<dataDir>/secrets` (AAD = server name), key in an owner-only file beside it; `Debug` redacted.
3. Broker (`crates/goat2-host-mcp/src/oauth/`): RFC 9728 protected-resource discovery (WWW-Authenticate
   `resource_metadata`, then well-known), RFC 8414 / OIDC metadata with issuer match, PKCE S256 required, RFC 7591
   DCR or a static client id, RFC 8707 `resource`, RFC 9207 `iss` check, single-use state with expiry,
   single-flight refresh per server, RFC 7009 revoke. SSRF guard on every metadata/registration/token URL:
   https only for public servers, no userinfo, resolved IPs checked (private, link-local, metadata, CGNAT,
   unspecified refused; loopback only when the MCP server itself is loopback), redirects off, pinned resolution.
4. Gateway (`/mcp/gateway/{server}`, host-mcp): per (thread, server) gateway token minted at session start;
   each call re-checks the scope port (capability ceiling + bot `tools.mcpServers`), adds the upstream bearer,
   retries once after a forced single-flight refresh on 401, marks `needs_sign_in` when refresh fails, and
   streams the answer back. Engines get `http://127.0.0.1:<port>/mcp/gateway/<name>` plus a gateway bearer; stdio-only
   engines get the bridge with the same two values.
5. UI API (`crates/goat2-host-ws/src/mcp_oauth_http.rs` behind a `McpOAuthApi` port in goat2-host-ports):
   `GET /api/mcp/oauth/status`, `POST /api/mcp/oauth/login`, `POST /api/mcp/oauth/revoke` (ui token), and the
   loopback `GET /api/mcp/oauth/callback` (single-use state). `mcp_server.status` gains an `oauth` field.
6. Web (`apps/web/src/settings/mcp/`): sign-in / reconnect / sign-out row on HTTP servers in Skills & MCP.

Host-core keeps only thin wiring: the broker handle, the scope port impl, the two permit.rs call sites, the
status field.

## A-Gate (plan audit, codex xai/grok-4.7 xhigh) and what changed because of it
- Gateway token vs MCP grant: the gateway is its own router (`/mcp/gateway/{server}`) with its own token table
  (`g2gw_` tokens, filed by SHA-256); `McpHost::grant` never sees them, so they cannot call GOAT tools, and the
  `/mcp` runtime-challenge layer does not apply to them.
- Callback guard: `/api/mcp/oauth/callback` joins the navigate + document exception in `http_guard`. Login CSRF:
  states come only from the ui-token `/login` route (256 random bits, single use, 10 min), and a code from any other
  authorization request fails PKCE at the token endpoint (test `a_code_from_another_login_fails_pkce_at_the_token_endpoint`).
- Stdio-only engines: `resolve_for_driver_kind_with_gateway` resolves signed-in HTTP servers for them; the ACP driver
  turns gateway entries (`goat2_contracts::is_goat_mcp_gateway_url`) into `goat2-acp-mcp-bridge` stdio servers with the
  endpoint and bearer in the environment. Private Inference leaves gateway entries out instead of refusing the session
  (those agents never received HTTP servers before), while direct external servers still fail closed.
- SSRF: IPv4-mapped, IPv4-compatible and NAT64 IPv6 are classified as their IPv4 address; every resolved address must
  pass; the request is pinned to the checked address; redirects are off for discovery, token calls and the gateway's
  upstream; the gateway never forwards `Location`.
- Approval scrubbing: each gateway token is registered with `ApprovalValues` inside `resolve_session`.
- Layers: the UI routes live in goat2-host-ws behind `goat2_host_ports::mcp_oauth::McpOAuthApi` (reached through
  `WsHost::mcp_oauth_api`); the broker and gateway live in goat2-host-mcp; host-core keeps the handle, the scope check,
  one resolve helper and the status field.
- Scope tokens follow RFC 6749 section 3.3 (no space, quote or backslash), as v1 `oauthScope.ts` does.

## Build (what landed in the branch)
- `crates/goat2-contracts/src/mcp_oauth.rs`: wire types, paths, `is_goat_mcp_gateway_url`; TS and JSON Schema regenerated.
- `crates/goat2-host-secrets/src/mcp_oauth_store.rs`: AES-256-GCM sealed record per server, AAD bound to the name,
  key in its own owner-only file; records are used only for the URL they were issued for.
- `crates/goat2-host-mcp/src/oauth/`: `net_guard` (SSRF), `fetch` (bounded guarded calls), `discovery`
  (RFC 9728 + RFC 8414 / OIDC, issuer and resource checks, S256 required), `flow` (DCR or static client id, PKCE,
  RFC 8707 resource, RFC 9207 iss, single-flight refresh, needs-sign-in, RFC 7009 revoke), `gateway`, `inject`, `port`.
- `crates/goat2-host-ws/src/mcp_oauth_http.rs`: `/api/mcp/oauth/{status,login,revoke}` (ui token) and the callback page
  (no script, `Referrer-Policy: no-referrer`, CSP `default-src 'none'`).
- Host-core: `core/mcp_oauth_scope.rs` (capability ceiling + bot `tools.mcpServers`), broker on `McpState`, gateway
  tokens dropped with the thread's grants, `mcp_server.status` reports `oauth` and `needs_sign_in`.
- Web: `apps/web/src/settings/mcp/mcpOAuthClient.ts` (store, polls only while a sign-in is pending) and
  `apps/web/src/v1/seam/goat2/McpOAuthRow.tsx` under each HTTP server in Settings > Skills & MCP, 9 languages.

## Remote machines
Sign-in stays on the machine that owns the server: the authorization server redirects to that host's loopback port,
which a browser on another machine cannot reach. The row is hidden for a remote settings scope; status for remote
hosts is a follow-up (it needs no secret and could ride the existing remote settings frames).

## Open
- Bot `tools.mcpServers` now limits OAuth-connected servers; plain (non-OAuth) external servers keep today's behaviour
  (only the `personal_vaults` gate). Applying the allowlist to every external server is a separate behaviour change.
- Per-project allowlists for external MCP servers do not exist yet (v1 P1-02.8 owes them too).

## C-Gate (implementation review, codex xai/grok-4.7 xhigh) on c5b3dbb358: no P0, five P1s, all fixed
- SSRF class upgrade: a server's class is now the least trusted of its answers (any public answer makes it public, any
  forbidden answer forbids it), and the endpoint policy is fixed in the sealed record at sign-in; refresh, revoke and the
  gateway use that stored policy instead of asking DNS again.
- Pin bypass: every guarded client is built with `no_proxy()`; a client that fails to build is an error (no fallback
  client without the pin).
- Gateway data path: each upstream call checks the server URL against the stored policy and pins the connection to
  the checked address (test `a_server_that_rebinds_after_sign_in_never_receives_the_bearer`).
- IPv6: 6to4 (2002::/16) is read as its IPv4 address; Teredo, local-use NAT64, discard-only, ORCHIDv2 and benchmarking
  prefixes are forbidden.
- Sign-out race: revoke and the callback's save take the server's refresh lock, and revoke deletes locally before the
  best-effort remote revocation (test `sign_out_during_a_refresh_stays_signed_out`; it fails with the lock removed).

## Verification (observed on this branch)
- `cargo test -p goat2-host-mcp --lib oauth`: 24 passed.
- `cargo test -p goat2-host-secrets --lib`: 152 passed; `cargo test -p goat2-host-gateway --lib mcp_servers`: 18 passed.
- `cargo test -p goat2-host-ws --lib mcp_oauth_http`: 3 passed; `cargo test -p goat2-host-kit --lib http_guard`: 15 passed.
- `cargo test -p goat2-engine-acp --lib mcp::`: 5 passed; `cargo test -p goat2-contracts --lib mcp_oauth`: 3 passed;
  `cargo test -p goat2-contracts --test generated` blessed and re-checked.
- `pnpm -C apps/web typecheck` exit 0; `vitest run src/settings/mcp/mcpOAuthClient.test.ts src/i18n/catalogLayout.test.ts`: 17 passed.
- `python3 scripts/v1-lift.py --check`: 0 problems; `scripts/check-layers.py`: 0 violations; `node scripts/check-discipline.ts`: 0 findings.

## Live sign-in (observed 2026-12-09 on this branch)
A scratch host (`target/debug/goat2-host serve`, data dir under `~/.cache/goat2/scratch/w45`, fake engine), a
loopback fake OAuth authorization server + MCP server, and the Vite dev web app: Settings > Skills & MCP shows the
Sign-in row as signed out, Sign in opens the authorization page in a new tab, Allow redirects to
`/api/mcp/oauth/callback` which answers "Signed in", and the row turns to "Signed in with 127.0.0.1:47811" without a
reload; `GET /api/mcp/oauth/status` then reports `connected`, a dynamic client and the `issues:read` scope. The same
run with the fake server down shows the `discovery` error code. Every process started for it was stopped afterwards.

NOT RUN: a live engine turn through the gateway (Codex/Claude/ACP binaries are not on this VM); the gateway, scope and
injection paths are covered by the goat2-host-mcp and goat2-engine-acp tests above.
NOT RUN: macOS and Windows builds and the full CI suite (owner dispatches `scripts/ci-full.sh` per batch).
