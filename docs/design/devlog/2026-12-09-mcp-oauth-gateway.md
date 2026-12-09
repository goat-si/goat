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
