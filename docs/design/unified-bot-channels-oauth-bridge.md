# Unified Multi-Platform Bot Channels & 1-Click OAuth Bridge (PRD & Roadmap)

- **Current state (2027-01-02):** shipped in #5436 (2026-12-12); the text below is the plan as locked that day, with a few later notes that cite their own PRs or files. Since then the React Native app (`apps/mobile`) and the Go sources under `pen/internal/` were removed.
- **Status:** Cycle 1 — Docs-First PRD (Locked for Cycle 2 Execution — All A-Gate P1s Resolved)
- **Work Class:** **C4** (OAuth/secrets, JWT/PoP auth, webhook signature verification, multi-tenant isolation, zero-egress SSRF boundary, public wire contracts across Host/Web/Desktop/Mobile/Bridge)
- **Base Commit:** `6a2386c01f9` (`origin/goat2`)
- **Date:** 2026-12-12
- **Release Gate:** Release freeze active (`DO NOT MERGE` — open Ready PR targeting `goat2` only)

---

## 1. Problem & Product Goal

Today GOAT 2 has a single-connection, manual Socket Mode Slack runtime (`DEFAULT_CONNECTION_ID = "slack-default"`, requiring manual App Manifest setup and pasting `xapp-` + `xoxb-` tokens), while **Discord** and **Telegram** appear as read-only placeholder cards in `Settings › Bots & Channels` (`apps/web/src/settings/ChannelsSettingsPage.tsx`) and are absent from the host, contracts, and mobile client. Inbound Slack attachments are also dropped (`crates/goat2-host-core/src/channels/slack_runtime/flow.rs:260` passes `attachments: Vec::new()`), and no 1-click OAuth or deep-link onboarding exists for any messaging platform.

**Goal:** Ship a unified, production-grade **Multi-Platform Bot Channels & 1-Click OAuth Bridge** across **Slack**, **Discord**, and **Telegram** with:

1. **1-Click Onboarding + Full BYOB Fallback on All 3 Platforms:**
   - **Slack:** 1-Click OAuth v2 install (`Connect Slack Workspace`) supporting **1 Bot → N Workspaces** (multi-row `slack_connections` + per-workspace `bot_bindings`), while keeping Socket Mode BYOB and legacy `ClientFrame::SlackChannel` working with zero regression.
   - **Discord:** 1-Click OAuth2 invite/link (`Connect Discord`) + BYOB Bot Token fallback (native Gateway v10 WebSocket + REST v10), guild/channel/thread/DM binding, typing indicators, reactions, and fence-aware `<= 2000` code-point chunking.
   - **Telegram:** 1-Click Deep-Link onboarding (`https://t.me/<GoatBot>?start=<signed-nonce>`) + BYOB `@BotFather` token fallback (native `getUpdates` long-polling), DM/group/forum-topic binding, safe HTML/MarkdownV2 escaping with plain-text fallback, typing indicators, and fence-aware `<= 4096` code-point chunking.
2. **$0 Zero-Egress Direct File Pipeline (Mandatory Invariant with Explicit Per-Mode Capability Matrix):**
   - Cloud bridge file egress = **0 B** across every platform and every mode.
   - Where the user's host holds a tenant-isolated credential or token-free signed platform URL (Slack Managed & BYOB, Discord BYOB, Discord Managed inbound & active interaction replies, Telegram BYOB), the user's host transfers attachments **directly** with platform CDNs/APIs under strict SSRF/size/MIME controls.
   - Where a platform hard-couples binary file transfer to a shared global managed bot token (Telegram Managed inbound/outbound; Discord Managed ambient non-interaction outbound), the bridge NEVER exposes the shared bot token and NEVER proxies file bytes: those modes explicitly surface structured metadata/unsupported status and guide users to BYOB mode for full direct file sync (see §5.2 & §5.4).
3. **Full Surface Parity:** Shared Rust/TS contracts (`goat2-contracts` + `packages/contracts-rs` + `packages/contracts`), Host + Remote Pen 2 machines + Phone policy, Desktop, Local Web, Hosted Web (`app.trygoat.ai`), Mobile (`apps/mobile` iOS/Android), `scripts/surface-parity.json`, `SETTINGS_ACCESS`, and all 9 i18n locales (`de`, `en`, `es`, `fr`, `ja`, `ko`, `pt-BR`, `ru`, `zh`).

---

## 2. GOAT 1 Parity Baseline (`916b5ccc1b2`)

Verified directly against pinned GOAT 1 commit `916b5ccc1b2`:
- **`ChannelKind`:** `["goat", "slack", "mcp", "imessage"]` (`packages/contracts/src/channelCommon.ts:43`). GOAT 1 had **zero Discord or Telegram** adapters, contracts, or settings.
- **GOAT 1 Slack Multi-Connection Settings (`apps/server/src/channels/slack/slackChannelSettingsFile.ts:28-66`, `SlackChannelRuntime.ts:2-4, 158-163`):**
  - GOAT 1 already stored an **array** of Slack connections (`connections: StoredConnection[]`) and ran one supervisor per connection (all manual Socket Mode with `appToken` + `botToken`, no OAuth v2).
  - Each connection supported `enabled`, `teamId`, `botUserId`, `revoked` (`"bot_revoked" | "app_uninstalled"`), `allowedChannelIds`, `channelScope` (`"all" | "listed"`), `userAccess` (`"linked" | "workspace"`), `unlinkedRuntimeModeCeiling`, `defaultTarget`, and `botBindings`.
- **GOAT 1 Slack Bot Routing (`apps/server/src/channels/slack/slackBotRouting.ts:22-110`):**
  - **Pinned conversation routing (`L33-46`):** Once a Slack conversation is pinned to a `botId`, subsequent turns stay pinned to that bot. If a pinned member bot was deleted, GOAT replies with `"<name> was deleted. Restore it in GOAT or start a new Slack thread."`
  - **Legacy unpinned conversations (`L48-54`):** Existing conversations without a pinned `slack_bot_id` that already have an admitted inbox record continue routing to `main`.
  - **New conversation resolution (`L56-109`):** Supports channel `boundBotId` and name-prefix addressing (`slackBotAddresses(text)`) against active, non-hidden, ready bots; if a bound or addressed bot is unavailable or ambiguous, returns a deterministic notice listing up to 12 unambiguous reachable bots (`"Reachable bots: ..."`).
- **GOAT 2 Preservation & Acceptance Criteria:**
  - Preserve multi-connection Slack supervision, `userAccess` (`linked` default, optional `workspace` with `unlinkedRuntimeModeCeiling`), `channelScope` (`all` / `listed`), `botBindings`, `revoked` state surfacing, and pinned-conversation + deleted-bot + name-prefix routing semantics on Slack (with dedicated regression tests in `goat2-host-channels` / `goat2-host-core`).
  - Carry consistent `linked`-default auth, `unlinkedRuntimeModeCeiling`, `botBindings`, pinned-conversation routing, and deleted-bot notices to Discord and Telegram.

---

## 3. Infrastructure Topology (Repository-Safe Summary)

- **Dedicated Bridge Worker (`channels.trygoat.ai`):** Deploy a dedicated zero-egress Cloudflare Worker (`packages/channels-bridge/`, D1 + Durable Object host-WS router) on `channels.trygoat.ai`, keeping `auth.trygoat.ai` (`goat-cloud`) isolated and untouched.
- **Dedicated Platform Apps:**
  - **Slack:** Because Slack forbids enabling Socket Mode and Public Distribution simultaneously on the same app, 1-Click OAuth v2 + Events API uses a dedicated distributed Slack App, leaving existing Socket Mode BYOB apps untouched.
  - **Discord:** Dedicated GOAT Discord application with OAuth2 Redirect URL, Interactions Endpoint URL, and Bot user/intents.
  - **Telegram:** Dedicated GOAT Telegram bot handle registered via `@BotFather` with webhook secret token for 1-Click Deep-Link onboarding.

---

## 4. 4-Layer Vertical Wiring Table & Rust Crate Layer Graph

### 4.1 Legal Rust Crate Dependency Graph (`scripts/check-layers.py`)

`scripts/check-layers.py` enforces strictly downward dependencies (`layer N` may depend only on `< N` or listed `same_layer_deps`):

```
Layer 0: goat2-contracts          (BotChannelOp/Result, ClientFrame::BotChannel, InputSource::{Slack,Discord,Telegram})
            ▲
Layer 1: goat2-host-kit           (http_guard /api/channels/oauth/callback, NEW channel_ssrf.rs: is_forbidden_ip,
            ▲                      validate_channel_attachment_url, check_channel_attachment_size)
            │
Layer 2: goat2-host-channels      (attachments.rs DNS-pinned CDN downloader + AttachmentStageSink trait,
            ▲                      bridge_client.rs, slack/*, discord/*, telegram/*; same-layer: goat2-host-secrets)
            │
Layer 4: goat2-host-ports         (untrusted.rs re-exports channel_ssrf helpers from Layer 1 goat2-host-kit for zero breakage)
            ▲
Layer 5: goat2-host-core          (channels/attachments.rs implements AttachmentStageSink via goat2-host-assets,
                                   channels/{slack,discord,telegram}_runtime, bot/capabilities.rs, dedupe.rs, remote_settings.rs)

Layer 5: goat2-host-ws            (same layer as goat2-host-core; communicates only via permitted layer-5/lower deps,
                                   owns channel_oauth_http.rs, ws/phone_policy.rs, ws/remote_settings.rs)
```

No upward or cross-layer dependency is introduced (`goat2-host-ws` declares `layer = 5` in `crates/goat2-host-ws/Cargo.toml` and does NOT add any illegal direct dependency on `goat2-host-core` beyond what its manifest already permits); `python3 scripts/check-layers.py --manifests` is run in every cycle.

### 4.2 4-Layer Wiring Table

| Layer | Component / Path | Responsibility & Verification |
|---|---|---|
| **1. Core Logic** | `crates/goat2-host-kit/src/channel_ssrf.rs`, `crates/goat2-host-channels/src/{attachments.rs, bridge_client.rs, slack/*, discord/*, telegram/*}`, `packages/channels-bridge/src/*` | Pure SSRF/IP/URL/size guards (Layer 1), DNS-pinned CDN downloader with `AttachmentStageSink` trait (Layer 2), Slack multi-workspace OAuth v2 + Socket Mode, Discord Gateway v10/REST v10/OAuth2, Telegram `getUpdates`/Bot API/Deep-Link, shared SQLite WAL stores (config, auth/link-codes, dedup, conversations, fenced outbox, leases), Cloudflare Worker bridge (Ed25519 JWT auth, signature verification, state/nonce HMAC, D1 atomic ownership, zero-egress DO WS relay). |
| **2. Contracts & Host** | `crates/goat2-contracts/src/{bot_channels.rs, slack.rs, log/input_events.rs, subscribe/*}`, `packages/contracts-rs/src/generated/*`, `packages/contracts/src/{channelCommon.ts, agentSurface/settingsAccess.ts}`, `crates/goat2-host-kit/src/http_guard.rs`, `crates/goat2-host-ws/src/{channel_oauth_http.rs, ws/phone_policy.rs, ws/remote_settings.rs}`, `crates/goat2-host-core/src/{bot/capabilities.rs, channels/*, core/commands/*}` | Unified `ClientFrame::BotChannel` (`BotChannelOp` / `BotChannelResult`) + `HostStatus.bot_channels: bool` (default-off until Cycle 4 completes all security gates) alongside backward-compatible `ClientFrame::SlackChannel`. `InputSource::{Slack, Discord, Telegram}`. Atomic security fences wired in Cycle 2 (`dedupe.rs`, `phone_policy.rs`, `remote_settings.rs`, `capabilities.rs`). |
| **3. Client Surfaces** | `apps/web/src/settings/{ChannelsSettingsPage.tsx, SlackSettingsPage.tsx, DiscordSettingsPage.tsx, TelegramSettingsPage.tsx, botChannelHostAdapter.ts}`, `apps/web/src/bot-home/{ConnectHub.tsx, BotInspector.tsx, botSuggestions.ts}`, `apps/web/src/auth/signInReconcile.ts`, `apps/desktop/src/app/deepLinks.ts`, `apps/mobile/src/features/{goat-bot/MobileBotChannelsRow.tsx, settings/SettingsChannelsRouteScreen.tsx, settings/useMobileBotChannels.ts}`, 9-locale Web & Mobile i18n | Live 3-platform overview (zero read-only stubs), 1-click primary CTAs, multi-workspace Slack list + per-workspace bot bindings, Discord guild/channel bindings, Telegram deep-link pairing & chat/topic bindings, explicit Managed vs BYOB attachment capability badges, progressive disclosure BYOB tabs, Desktop `goat2://oauth/callback`, Mobile `ASWebAuthenticationSession` + deep-link connect. |
| **4. App, Parity & Proof** | `scripts/surface-parity.json`, `scripts/check-ratchets.ts`, `scripts/check-web-i18n.ts`, `apps/mobile/src/{reactCompilerCoverage,colorClassCoverage,i18n/catalogs}.test.ts`, Web Light/Dark screenshots, Mobile iOS Simulator Hermes paired E2E screenshot | Every parity check, ratchet, i18n check, Rust/TS test suite, Playwright Light/Dark visual capture, Mobile iOS Simulator paired E2E proof, and independent Terra C-Gate review green on exact head commit. |

---

## 5. C4 Security & Threat Model

### 5.1 Bridge Authentication, Entitlement JWS Verification, Revocation & Provider-Verified Ownership

Matching `pen/internal/relayserver/entitlement.go:115-180, 690-760` and `pen/protocol/CONTRACT.md`:

1. **Ed25519 Entitlement JWS Verification (Mandatory on ALL Host ↔ Bridge Endpoints):**
   - Applies to: `POST /v1/channels/*/oauth/init`, `POST /v1/channels/oauth/redeem`, `POST /v1/channels/telegram/deeplink/start`, `GET /v1/host/connect` (Bridge WS), `POST /v1/channels/bindings/unbind`, `POST /v1/channels/{discord,telegram}/send`.
   - Verify compact JWS (`alg === "EdDSA"`, non-empty `kid`) against `auth.trygoat.ai/v1/keys` JWKS (cached by `kid`, rate-limited refresh on unknown `kid`).
   - Validate claims against the exact Pen entitlement schema (`pen/internal/relayserver/entitlement.go:117-141`):
     - **Account reconciliation (`L718-726`):** If both `accountId` and `sub` are present and `accountId !== sub`, reject `401 conflicting_account_id`. Otherwise `canonicalAccountId = accountId || sub`; validate against `ValidAccountID` (`1..=128` ASCII `[A-Za-z0-9][A-Za-z0-9._:-]*`, no `".."`).
     - **Host node identity:** Require non-empty `nodeId` claim (`e.NodeID`). **Caller-supplied headers are never trusted alone:** if an `X-Goat-Node-Id` header is present, it MUST equal the verified JWT `nodeId` claim or the request is rejected (`403 node_id_mismatch`).
     - **Issuer, audience & explicit host/uplink scope (`entitlement.go:207-211`):** Require `iss === ENTITLEMENT_ISSUER` (`https://auth.trygoat.ai`), `aud === ENTITLEMENT_AUDIENCE` (matching `goat-cloud`'s configured audience), `exp > now`, `nbf <= now + 30s`, non-empty valid `jti` if present, `scopes` array non-empty and validated with no duplicates (`validEntitlementScope`), `tier !== "anonymous"`, `relayAllowed === true`, AND explicit host/uplink scope authorization: `scopes` MUST include at least one of `"uplink"`, `"relay:uplink"`, `"channels:bridge"`, or `"*"` (mirroring `Entitlement.HasUplinkScope()`). Tokens with client/phone-only scopes (`["client", "control"]`), empty `scopes`, `"onboarding"`-only tokens (`relayAllowed === false`), or `"anonymous"` tier are strictly rejected (`403 insufficient_host_scope`).
2. **Mandatory Revocation Synchronization, Multi-Node Fan-Out & Live Session Termination (Fail-Closed):**
   - **Mandatory verifiable source with bounded freshness & cursor catch-up (startup & runtime fail-closed):** Both `REVOCATION_FEED_URL` + `REVOCATION_FEED_TOKEN` (authoritative pull/catch-up feed supporting `?afterEventId=<cursor>` and epoch reset) and `REVOCATION_PUSH_SECRET` (instant push fast-path) are **mandatory** Worker configuration. On startup (before the first successful sync completes, i.e., `revocation_sync_meta.last_synced_at IS NULL`), when any required revocation config is missing, when `now - last_synced_at > MAX_REVOCATION_STALENESS_SECS` (default `300s`, e.g., during a push + feed outage), or on D1 error, **every** authenticated bridge endpoint fails closed with `503 revocation_unconfigured` / `503 revocation_sync_stale`. Active Bridge Durable Object WebSockets check `revocation_sync_meta.last_synced_at` on each heartbeat alarm and close with `4503` if freshness expires.
   - **Canonical Pen `RevocationEvent` ingestion (`pen/internal/relayserver/revocation.go:29, 66-77`):** `POST /v1/internal/revocations/push` (authenticated via constant-time `X-GOAT-Revocation-Authorization: Bearer <REVOCATION_PUSH_SECRET>`) and the mandatory pull-sync cursor loop both ingest `{ epoch?, eventId?, jti?, sub?, nodeId?, revokedAt, expiresAt, reason? }` (rejecting events where all three targets are empty or already expired) and advance the monotonic `last_event_id` cursor atomically in D1.
   - **Account/JTI/Node session fan-out, durable retry & race-free connect/refresh fence:**
     - D1 maintains `active_host_sessions(node_id PRIMARY KEY, account_id TEXT NOT NULL, jti TEXT NOT NULL, connected_at INTEGER NOT NULL, expires_at INTEGER NOT NULL)` indexed on `(account_id)` and `(jti)`, plus `pending_terminations(node_id TEXT NOT NULL, revocation_id TEXT NOT NULL, attempts INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL, PRIMARY KEY (node_id, revocation_id))`.
     - **Connect/refresh race fence (write-then-recheck + DO admission check):** On Bridge WS connect or in-band `auth_refresh`, the Worker verifies the JWS + revocation freshness, checks D1 `revocations`, upserts `active_host_sessions`, and **immediately re-checks D1 `revocations` + `pending_terminations`** inside the Durable Object before admitting traffic (eliminating connect/refresh vs push races).
     - **Durable push/pull fan-out:** Whenever a revocation event is inserted into D1 `revocations`, the Worker atomically queries `SELECT DISTINCT node_id FROM active_host_sessions` matching any specified `node_id`, `account_id` (`sub`), or `jti`, records rows in `pending_terminations`, dispatches termination to **every** matched `HOST_HUB.idFromName(matched_node_id)` Durable Object (closing matching WebSockets with Pen close code **`4401`** `CodeRevoked` and deleting `active_host_sessions`), and clears `pending_terminations` ONLY after DO acknowledgment; unacknowledged rows are retried automatically by the scheduled cron / DO alarm.
   - **Live Bridge WS expiry & in-band refresh:** Each Bridge DO WebSocket stores verified `(canonicalAccountId, nodeId, jti, exp)` and closes immediately when `now >= exp` unless refreshed via in-band `auth_refresh` carrying a newly verified host/uplink JWS.
   - **Account deletion:** a revocation with reason `account_deleted` and a `sub` also deletes, in the same D1 batch, every binding, queued delivery, unfinished sign-in and cached Discord channel of that account. Requests already running cannot write them back (`packages/channels-bridge/src/accountDeletion.ts`).
3. **Provider-Verified Scope Ownership & Channel-to-Guild Verification (D1 `UNIQUE` + CAS):**
   - D1 table `channel_bindings`:
     ```sql
     CREATE TABLE channel_bindings (
       platform TEXT NOT NULL,            -- 'slack' | 'discord' | 'telegram'
       external_scope_id TEXT NOT NULL,   -- provider-verified team_id | guild_id | chat_id
       account_id TEXT NOT NULL,
       host_node_id TEXT NOT NULL,
       connection_id TEXT NOT NULL,
       status TEXT NOT NULL,              -- 'active' | 'revoked'
       version INTEGER NOT NULL DEFAULT 1,
       bound_at INTEGER NOT NULL,
       updated_at INTEGER NOT NULL,
       PRIMARY KEY (platform, external_scope_id)
     );
     ```
   - **Provider-Verified Scope Proof (Clients NEVER Supply Arbitrary `external_scope_id`):**
     - **Slack:** `team_id` is extracted **solely** from Slack's `oauth.v2.access` response (`team.id`) inside `GET /v1/channels/slack/oauth/callback` tied to the signed, initiating `state` transaction (`accountId`, `nodeId`, `connectionId`).
     - **Discord:** `guild_id` is extracted **solely** from Discord's `POST /api/v10/oauth2/token` response (`guild.id`) inside `GET /v1/channels/discord/oauth/callback` tied to the signed, initiating `state` transaction.
     - **Telegram:** `chat_id` is extracted **solely** from a cryptographically verified (`X-Telegram-Bot-Api-Secret-Token`) Telegram webhook update carrying `/start <nonce>` that atomically redeems a live `pending_deeplinks` row bound to `(accountId, nodeId, connectionId)`.
   - **Atomic CAS Claim & Conflict Rejection:**
     - New scope → `INSERT INTO channel_bindings ... ON CONFLICT(platform, external_scope_id) DO NOTHING`.
     - Existing scope → succeeds ONLY if `account_id = :canonical_account_id` (same-account re-authorize/transfer incrementing `version`); if owned by a **different** `account_id` with `status = 'active'`, return **`409 Conflict` (`scope_already_bound`)**.
     - Release occurs ONLY via authenticated owner `POST /v1/channels/bindings/unbind` (`account_id = jwt.accountId AND host_node_id = jwt.nodeId`) OR cryptographically verified upstream uninstall/deauthorize webhook (`Slack app_uninstalled`/`tokens_revoked`, Discord guild removal).
   - **Destination Scope Verification on Every Managed Outbound Send:**
     - **Telegram:** Verify `channel_bindings` row exists with `(platform='telegram', external_scope_id=chat_id, status='active')` matching verified `(jwt.accountId, jwt.nodeId)`.
     - **Discord:** Verify `(platform='discord', external_scope_id=guild_id, status='active')` matches `(jwt.accountId, jwt.nodeId)` **AND** verify that the target `channel_id` (or thread parent) belongs to `guild_id` via `discord_channel_guilds(channel_id PRIMARY KEY, guild_id, verified_at)` populated on verified inbound events and checked on cache miss via `GET /api/v10/channels/{channel_id}` (`resp.guild_id === guild_id`, or DM `type === 1` matching the bound DM recipient). Cross-guild `channel_id` attempts fail with `403 channel_guild_mismatch`.
   - **Required Negative Tests:** Real-format Ed25519 signed entitlement fixtures (`accountId`/`sub` conflict, `nodeId`, `scopes`, `relayAllowed`, client-only `["client","control"]` / empty-scopes / `onboarding`-only / `anonymous` rejection with `403`), spoofed `X-Goat-Node-Id` (`403`), unconfigured revocation (`503`), startup before first sync (`503`), silent push outage + stale feed (`503` on HTTP + `4503` on active WS), cursor catch-up/replay after reconnect, multi-node live WS termination (`4401`) for `sub`-only, `jti`-only, and `nodeId` revocations + `pending_terminations` retry on transient DO error + connect/refresh race tests, arbitrary client-supplied `external_scope_id` rejection, cross-guild Discord `channel_id` injection (`403`), cross-account hijack (`409`), concurrent claim/transfer/send races, and replayed `handoff`/`state` `jti` (`409`).

### 5.2 OAuth `state`, Callback Allowlists, PKCE & Deep-Link Nonce Invariants
- **Host Transaction Binding:** Host generates 256-bit CSPRNG `host_state` + PKCE `code_verifier` (`S256` where supported), stored in `PendingChannelOAuthStore` (max 16 entries, **10-minute TTL**, single-use atomic take, bound to `(platform, connection_id, target_bot_id, callback_target, created_at)`).
- **Bridge Outer State:** Signed `HMAC-SHA256(BRIDGE_STATE_SECRET, payload)` binding `{ jti, platform, account_id, host_node_id, connection_id, host_state_hash, callback_target, exp }`; `jti` is recorded in D1 `spent_nonces` via atomic `INSERT` on callback so replay is impossible.
- **Explicit Callback Destination Allowlist (Bridge Rejects All Others Before Redirect):**
  - Desktop / Local Web loopback: `http://127.0.0.1:<port>/api/channels/oauth/callback` or `http://[::1]:<port>/api/channels/oauth/callback` (port `1024..=65535`, exact path `/api/channels/oauth/callback`, no userinfo/fragment).
  - Desktop / Mobile custom scheme: `goat2://oauth/callback`, `goat2-dev://oauth/callback`, `goat2-preview://oauth/callback`.
  - Hosted Web: `https://app.trygoat.ai/` or `https://nightly.app.trygoat.ai/` stay allowlisted (the bridge returns `#channel_oauth=<handoff>&platform=<p>&state_ref=<jti>`), but no web client asks for them yet: Apps/web has no `#channel_oauth` handler, so hosted web (and any page on a non-loopback http(s) origin) requests `manual` and finishes by pasting the handoff code into the pending banner (#5552). The host also maps a non-loopback http(s) `callbackOrigin` to `manual`; Desktop shells keep the host's own loopback callback.
  - Headless / Remote SSH fallback: Bridge renders a `Cache-Control: no-store`, `Referrer-Policy: no-referrer`, zero-JS CSP page with a short-lived one-time reverse-paste handoff code redeemed over E2EE Pen 2.
- **Callback wire shape (`state_ref`, #5583):** loopback and custom-scheme redirects carry `handoff`, `platform` and `state_ref=<outer jti>`, never the raw `host_state`. Init returns the same `stateJti`; the host stores it on the pending entry (`bridge_state_ref`) before handing out the authorize URL (an init without `stateJti`, or a failed store, fails the start unless the target is `manual`), the loopback route resolves the entry by `state` or `state_ref` (both must name the same entry when both are sent), and redemption always presents the stored raw `host_state`, which the bridge checks against `host_state_hash`.
- **State before provider errors (#5554):** the bridge verifies the signed outer state before honoring a provider `error` (forged or missing state: `invalid_state` / `missing_oauth_params`; verified: `oauth_denied`), and the host loopback route shows "Connection canceled" only for a transaction it recognises; an unknown one is an invalid-state page. Neither path changes pending state.
- **Query Hygiene & Loopback Guard:** Reject duplicate query parameters (`state`, `code`, `handoff`, `error`) on both bridge and host callback endpoints; `crates/goat2-host-kit/src/http_guard.rs` adds `/api/channels/oauth/callback` to `is_oauth_callback_navigation` (`GET` + `Sec-Fetch-Mode: navigate` + `Sec-Fetch-Dest: document` only).
- **Telegram Deep-Link Nonce:** Base64url (`[A-Za-z0-9_-]`), `<= 64` chars, 10-minute TTL, single-use (`spent_nonces`), bound to `(account_id, host_node_id, connection_id, bot_id)`. Redeemed atomically when `/start <nonce>` arrives at `POST /v1/channels/telegram/webhook`.

### 5.3 Tenant Credential Boundary & Honest Per-Mode Attachment Matrix (0 B Bridge Egress)

| Platform & Mode | Credential Location | Inbound Attachments | Outbound Attachments | Bridge File Egress |
|---|---|---|---|---|
| **Slack — Managed 1-Click OAuth v2** | Workspace-scoped `xoxb-` (+ optional refresh token) handed once to owning host & deleted from bridge (0 workspace tokens at rest in bridge). | **Supported (Direct CDN):** Bridge relays metadata; host downloads directly from `files.slack.com` with workspace `xoxb-`. | **Supported (Direct Upload):** Host uploads directly via `files.getUploadURLExternal` → Slack S3 → `files.completeUploadExternal`. | **0 B** |
| **Slack — BYOB Socket Mode** | Local `FileSecretStore` (`0600`) | **Supported (Direct CDN)** | **Supported (Direct Upload)** | **0 B** |
| **Discord — BYOB Bot Token** | Local `FileSecretStore` (`0600`) | **Supported (Direct CDN):** Host downloads directly from `cdn.discordapp.com` / `media.discordapp.net`. | **Supported (Direct Multipart):** Host uploads directly via `POST /channels/{id}/messages`. | **0 B** |
| **Discord — Managed 1-Click OAuth2** | Shared managed Bot Token stays **strictly in Bridge Worker secrets** (NEVER sent to hosts). | **Supported (Direct CDN):** Signed `cdn.discordapp.com` URLs require no bot token; host downloads directly. | **Active interaction (`<= 15 min` token):** Supported via direct host multipart upload to scoped `discord.com/api/v10/webhooks/{app_id}/{interaction_token}` (zero bot token exposure). **Ambient / expired-interaction messages:** **Explicitly unsupported** (`unsupported_managed_outbound_attachment`); UI displays explicit badge and guides user to BYOB Bot Token mode for ambient file uploads. | **0 B** |
| **Telegram — BYOB `@BotFather` Token** | Local `FileSecretStore` (`0600`) | **Supported (Direct CDN):** Host calls `getFile` → downloads directly from `api.telegram.org/file/bot<USER_TOKEN>/<path>`. | **Supported (Direct Multipart):** Host uploads directly via `sendDocument` / `sendPhoto`. | **0 B** |
| **Telegram — Managed 1-Click Deep-Link** | Shared managed Bot Token stays **strictly in Bridge Worker secrets** (NEVER sent to hosts; NEVER exposes `file/bot<TOKEN>/...` URLs). | **Metadata-only (binary download explicitly unsupported in Managed mode):** Bridge relays `{ file_id, file_name, mime_type, file_size }`; host surfaces structured notice & UI shows `BYOB required for file attachments`. | **Explicitly unsupported for binary upload in Managed mode** (text/HTML/inline keyboards supported; UI clearly marks `BYOB required for file attachments`). | **0 B** |

### 5.4 Webhook & Interaction Cryptographic Verification
- **Slack Events/Interactivity:** Constant-time `X-Slack-Signature` (`v0=HMAC_SHA256(signing_secret, "v0:<ts>:<raw_body>")`), reject `|now - ts| > 300s`, body cap `<= 512 KiB`, durable dedup on `event_id` / `(team_id, channel, ts)`.
- **Discord Interactions:** Pre-parse Ed25519 signature verification over `<X-Signature-Timestamp><raw_body>` against `DISCORD_PUBLIC_KEY`; reject `|now - ts| > 300s` (replay window) and invalid signatures with `401`; respond to `PING` (`type: 1`) immediately; durable 24h dedup on `interaction.id` / Gateway `message.id`.
- **Telegram Webhook:** Constant-time `X-Telegram-Bot-Api-Secret-Token` verification; reject mismatches with `401`; durable dedup on `update_id`.

### 5.5 Zero-Egress Direct Attachment Pipeline & SSRF Defense
Implemented across Layer 1 (`goat2-host-kit/src/channel_ssrf.rs`), Layer 2 (`goat2-host-channels/src/attachments.rs`), and Layer 5 (`goat2-host-core/src/channels/attachments.rs`):
1. **Auth-Before-Download:** Never fetch any attachment URL until sender admission (`Linked` / allowlist) succeeds.
2. **HTTPS + Exact Host Allowlist:** Slack (`files.slack.com`, `files-origin.slack.com`, `*.slack-files.com`, verified `*.slack.com` redirects), Discord (`cdn.discordapp.com`, `media.discordapp.net`), Telegram BYOB (`api.telegram.org`, path prefix `/file/bot`).
3. **DNS-Pinned Private-CIDR Blocking:** Resolve host once via `tokio::net::lookup_host`, reject if **any** returned IP matches `is_forbidden_ip` (`127.0.0.0/8`, `::1`, `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `169.254.0.0/16`, `fe80::/10`, `fc00::/7`, `100.64.0.0/10`, `0.0.0.0/8`, multicast, IPv4-mapped IPv6 `::ffff:0:0/96`), and pin validated addresses with `reqwest::ClientBuilder::resolve_to_addrs`.
4. **Manual Redirect Policy:** `redirect::Policy::none()`; at most 3 manual hops, re-validating scheme + host allowlist + DNS-pinned IPs on every hop, and **stripping `Authorization` headers** on any cross-origin redirect.
5. **Streaming Byte Caps & Staging:** Reject declared `Content-Length > 20 MiB` (`CHANNEL_ATTACHMENT_MAX_BYTES`) upfront and wrap the body stream in a hard byte-counting limiter (`<= 20 MiB` / file, `<= 10` files / msg, `<= 50 MiB` total / msg). Reject `text/html`, SVG, and active executables; sniff magic bytes; sanitize filenames; write via `AttachmentStageSink` as `0o600` temp file → atomic rename into `<thread_dir>/blobs/` → `Vec<ChatAttachment>`.
6. **Non-Blocking Slack 3s ACK:** Durable inbound event intent is committed before running async attachment download prior to turn dispatch (attaching a structured download-failure note rather than dropping the message if CDN fetch fails).

### 5.6 Explicit Reverse States & Failure Semantics
- **Disconnect:** Stops transport, increments/releases lease, keeps non-secret config with `enabled = false`. Any in-flight inbound event or outbox flush fails its monotonic `lease_seq` check and aborts cleanly.
- **Revoke / Remove Connection:** Immediately deletes local secrets (`FileSecretStore` + AES-256-GCM bundle), purges pending outbox rows, removes local config row, and calls bridge `POST /v1/channels/bindings/unbind` (and upstream token revoke when applicable). **Fail-safe on remote error:** if upstream/bridge revocation fails (e.g., offline), local purge STILL succeeds immediately and returns a non-fatal `remote_revoke_warning` so local security never fails open; a background/manual retry can clear the bridge binding.
- **Re-authorize:** Refreshes OAuth grant in-place (same `connection_id`), preserving `bot_bindings` and `linked_users`, incrementing binding `version`.
- **Unbind / Re-claim Scope:** After owner unbind or verified platform uninstall webhook, the scope transitions out of active ownership and can be cleanly claimed again without deadlock.
- **Unlink User:** Atomically removes `user_links` row, revokes linked capability immediately (`capabilities.rs` re-checks live link state), and purges queued undelivered outbox messages destined for that user.

### 5.7 Legacy `ClientFrame::SlackChannel` Compatibility Contract
- Older clients calling `ClientFrame::SlackChannel` continue to work unchanged:
  - When `request.connection_id` is `Some(id)`, routes to that exact connection row.
  - When `request.connection_id` is `None`, resolves `"slack-default"` if present, otherwise the lexicographically first connection in `slack_connections` (or creates `"slack-default"` on `Configure`).
  - Existing `SlackChannelResult` wire shape stays 100% backward-compatible.
  - Explicit compatibility test verifies legacy `ClientFrame::SlackChannel` operations against a host holding 2+ Slack workspace connections.

---

## 6. Platform Behavior Matrix

| Feature | Slack (1-Bot → N-Workspaces + BYOB) | Discord (1-Click OAuth2 + BYOB) | Telegram (1-Click Deep-Link + BYOB) |
|---|---|---|---|
| **Primary 1-Click Flow** | `Connect Slack Workspace` (OAuth v2 via `channels.trygoat.ai`) | `Connect Discord` (OAuth2 `bot` + `applications.commands` via `channels.trygoat.ai`) | `Connect Telegram` (`https://t.me/<GoatBot>?start=<signed-nonce>`) |
| **BYOB Fallback** | Pre-filled App Manifest + `xapp-` & `xoxb-` Socket Mode | Dev Portal invite link + Bot Token (Gateway v10 WS) | `@BotFather` token (`deleteWebhook` + `getUpdates` long-poll) |
| **Multi-Tenant Scope** | N Slack Workspaces (`team_id`) per host, per-workspace `bot_bindings` | N Discord Connections / Guilds (`guild_id`), per-guild/channel `bot_bindings` | N Telegram Bots/Chats (`chat_id` + `message_thread_id`), per-chat `bot_bindings` |
| **Outbound Chunk Limit** | `3,500` units, fence-aware, Markdown → `mrkdwn` | `2,000` Unicode code points, fence-aware, CJK table-to-bullets, `allowed_mentions: { parse: [] }` | `3,900` (`<= 4,096`) Unicode code points, fence-aware, Markdown → Telegram HTML (+ MarkdownV2 util) w/ plain-text fallback on HTTP 400 |
| **Presence & Reactions** | Native typing/status + progress message + Block Kit approval cards | `POST /channels/{id}/typing` (8s) + `👀` → `✅`/`❌`/`⏹️` + component buttons | `sendChatAction("typing")` (4s) + inline keyboard buttons + `answerCallbackQuery` |
| **Rate Limiting** | Tier 1–4 + 1/s/channel + `Retry-After` (existing `slack_native/rate_limit.rs`) | Dynamic `X-RateLimit-Bucket` / `Remaining` / `Reset-After` + 50 req/s global | 1/s/chat, 20/min/group, 30/s global + `parameters.retry_after` |
| **Zero-Egress Files** | Direct `files.slack.com` download + 3-step `getUploadURLExternal` | BYOB: direct CDN + multipart; Managed: direct CDN inbound + active interaction webhook outbound (ambient outbound unsupported) | BYOB: direct `getFile` + `sendDocument`/`sendPhoto`; Managed: metadata-only inbound, outbound binary unsupported |
| **Mesh Lease & Outbox** | `slack.conn/<id>` lease + fenced outbox (`ambiguous` non-retry) | `discord.conn/<id>` lease + fenced outbox (`ambiguous` non-retry) | `telegram.conn/<id>` lease + fenced outbox (`ambiguous` non-retry) |

---

## 7. Design System & UX Specification (`$cxc-dev-design` + `DESIGN.md`)

- **720px Settings Stack (`Settings › Bots & Channels`):** Single-column layout inside `<SettingsPageShell>`, using semantic CSS tokens only (`--surface-shell`, `--surface-well`, `--fg-primary`, `--fg-on-primary`, `--fg-muted`, `--border-subtle`, `--signal-needs`, `--signal-danger`). Zero raw hex/rgb literals, zero one-sided accent bars, zero nested cards inside cards, `>= 12px` font floor, `400/500/600` weights only.
- **Channels Overview (`ChannelsSettingsPage.tsx`):** Shows **Slack**, **Discord**, and **Telegram** as live first-class channel rows (removing the read-only `SIDECAR_CHANNELS` placeholder section), with platform brand mark (`18px`), live status pill, active workspace/server/chat summary, and neutral monochrome CTA (`Connect` / `Manage >`).
- **Platform Drill-Downs (`<- Back`, preserving `?scopeMachine=`):**
  - Primary 1-Click connect card (neutral ink primary button, pending state with spinner + cancel + copy-handoff fallback per `UX-STATE-01`).
  - Connected workspaces/servers/chats list with status pill, channel/guild/chat scope, `bot_bindings`, linked users + link code generator, explicit Managed vs BYOB file-capability note, `Test ping`, `Reconnect` / `Re-authorize`, `Disconnect`, and `Remove` (with confirmation).
  - Progressive disclosure BYOB section (`Advanced: Use your own bot token`) with live preflight validation (`auth.test` / `users/@me` / `getMe`) before saving.
- **Mobile (`apps/mobile`):** `MobileBotChannelsRow` (localized via `useSafeGT`, zero hardcoded English) and `SettingsChannelsRouteScreen` showing live 3-platform status, 1-click connect (`ASWebAuthenticationSession` `goat2://oauth/callback` / Telegram deep link), reconnect, ping, link codes, passing `reactCompilerCoverage` (0 bailouts), `colorClassCoverage` (0 errors), and `catalogs.test.ts` (all 9 locales).

---

## 8. Decade Implementation Roadmap (Multi-Cycle PABCD with Atomic Security Fences)

| Cycle / Unit | Scope | Atomic Gate / Feature State | Verification Floor |
|---|---|---|---|
| **Cycle 1 (00)** | Research, Inventory & Docs-First PRD | Docs-only (no runtime code) | Clean-room hygiene check, **Terra A-Gate APPROVE** |
| **Cycle 2 (10)** | Contracts, **All Security Fences (Atomic)** & Layer-Compliant Zero-Egress Attachment Core | **Server-enforced default-off gate (`bot_channels_enabled() == false`):** `HostStatus.bot_channels` reads this gate, AND host command dispatch (`routing.rs` for `ClientFrame::BotChannel`), remote Pen 2 dispatch (`remote_settings.rs`), and channel OAuth HTTP endpoints **actively reject** all requests with `bot_channels_disabled` / `503` while off. `ClientFrame::BotChannel` and `InputSource::{Discord,Telegram}` land **atomically with**: `dedupe.rs` secret bypass, exhaustive `phone_policy.rs` gating, `remote_settings.rs` `PeerSecretFilter` forwarding, `capabilities.rs` / `instructions_framing.rs` / `actor.rs` `NO_PERSONAL_CAPABILITIES` fences, plus Layer 1 `goat2-host-kit/src/channel_ssrf.rs` + Layer 2 `goat2-host-channels/src/attachments.rs` + Layer 5 `goat2-host-core/src/channels/attachments.rs` wired into Slack inbound (`flow.rs`). | `python3 scripts/check-layers.py --manifests`, `cargo test -p goat2-contracts -p goat2-host-kit -p goat2-host-ports -p goat2-host-channels -p goat2-host-core -p goat2-host-ws`, `pnpm typecheck`, negative tests sending `ClientFrame::BotChannel` directly while gate is off + SSRF/redirect/size/phone-policy/dedupe/unlinked-sender tests |
| **Cycle 3 (20)** | Zero-Egress Cloudflare Bridge, Host Bridge Client, Loopback/Deep-Link Callbacks & Cloud Portal Setup | **Server-enforced default-off gate remains `false`** across host WS dispatch, `/api/channels/oauth/callback` (`503 bot_channels_disabled` when off), Bridge WS dialer (not started while off), and bridge webhook activation until Cycle 4 adapters land. `packages/channels-bridge/` Worker (real Pen Ed25519 JWS verification, authenticated revocation push/pull + live WS `4001` termination, provider-verified D1 CAS ownership + Discord channel-to-guild verification, HMAC/Ed25519/secret-token webhook verification, callback allowlist, duplicate-param rejection, zero-egress DO WS relay), Host Bridge WS client, `/api/channels/oauth/callback` (`http_guard.rs`), Desktop `goat2://oauth/callback` (`deepLinks.ts`), live cloud/portal provisioning (pausing cleanly with `needs_input` if any 2FA/CAPTCHA/billing gate blocks). | `pnpm --filter @goat2/channels-bridge test` (real-format Ed25519 JWS, live WS revocation `4001`, provider-verified scope proof, cross-guild Discord channel injection `403`, cross-account `409`, concurrent races, callback interception, 0 B egress), `cargo test -p goat2-host-kit -p goat2-host-ws` (including direct calls rejected while default-off gate is off) |
| **Cycle 4 (30)** | Native Rust Multi-Workspace Slack + Discord + Telegram Adapters & Gate Activation | **Flips `bot_channels_enabled()` to `true`** ONLY once all 3 runtimes, GOAT 1 routing parity, and all negative security tests pass. Multi-workspace `slack_runtime` (OAuth v2 + Socket Mode BYOB + legacy `ClientFrame::SlackChannel` compat + v1 pinned/deleted-bot/name-prefix routing), native `discord/` + `discord_runtime/` (Gateway v10 WS + REST v10 + bucket limiter + 2000-char chunker + reactions/typing + Managed & BYOB modes), native `telegram/` + `telegram_runtime/` (`getUpdates` + Bot API + HTML/MarkdownV2 + 4096-char chunker + forum topics + typing + Managed & BYOB modes). | `cargo test -p goat2-host-channels -p goat2-host-core -p goat2-host-ws` (mock Slack/Discord/Telegram servers, v1 routing parity, legacy client compat, outbox `ambiguous` non-retry, lease fencing, rate-limit `429`, reverse-state remote-revoke failure safety) |
| **Cycle 5 (40)** | Web, Desktop & Mobile Unified Channels UX + Parity + 9-Locale i18n | Live 3-platform UI (`ChannelsSettingsPage`, multi-workspace `SlackSettingsPage`, `DiscordSettingsPage`, `TelegramSettingsPage`, `ConnectHub`, `BotInspector`, `botSuggestions`, `signInReconcile`, Mobile `MobileBotChannelsRow` & `SettingsChannelsRouteScreen`), `scripts/surface-parity.json`, `SETTINGS_ACCESS`, all 9 Web & Mobile i18n catalogs. | `pnpm --filter @goat2/web test`, `pnpm --filter @goat/mobile test` (`reactCompilerCoverage`, `colorClassCoverage`, `catalogs`), `pnpm check:i18n`, `pnpm check:parity`, `pnpm check:ratchets`, `pnpm typecheck` |
| **Cycle 6 (50)** | End-to-End Visual Proof, Terra C-Gate & Ready PR | Web Light & Dark Playwright captures, Mobile iOS Simulator Hermes paired E2E capture (`scripts/mobile-paired-e2e.ts` + Phone Use `screen.phone()`), `node scripts/check-discipline.ts origin/goat2 HEAD`, **Terra C-Gate Review** (`<= 2` rounds, 0 P0/P1), push branch, open Ready PR targeting `goat2` (**DO NOT MERGE**), upload mobile simulator screenshot via `scripts/pr-evidence-upload.sh`, `pull_request.link`, final `origin.report`. | All fresh checks exit 0, screenshots inspected, Terra C-Gate APPROVE, Ready PR open & linked |
