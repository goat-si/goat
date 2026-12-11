# 2026-12-12 — Unified Multi-Platform Bot Channels & 1-Click OAuth Bridge

- **Branch:** `goat/a6ee0864`
- **Base SHA:** `6a2386c01f9` (merged latest `origin/goat2` `6f72454b721`)
- **PRD:** [`docs/design/unified-bot-channels-oauth-bridge.md`](../unified-bot-channels-oauth-bridge.md)
- **Work Class:** C4 (OAuth/secrets, Ed25519 JWS + revocation sync, webhook signatures, multi-tenant isolation, DNS-pinned zero-egress SSRF boundary, shared contracts across Host/Web/Desktop/Mobile/Bridge)
- **Merge Policy:** Release freeze active — open Ready PR targeting `goat2`, **DO NOT MERGE**.

---

## Cycle 1 — Research, Docs-First PRD & Terra A-Gate
- Completed 5-way parallel research & audit (clean-room channel architecture synthesis, GOAT 2 host/contracts/layer audit, Web/Desktop/Mobile/9-locale i18n/parity audit, Pen 2/Cloud/OAuth infra audit, and GOAT 1 `916b5ccc1b2` parity baseline).
- Iterated with Terra A-Gate (`gpt-6.1-terra`, `high`) to lock:
  - Exact Pen Ed25519 JWS verification (`accountId`/`sub` reconciliation, `nodeId`, `HasUplinkScope()` rejecting client/phone/empty/onboarding/anonymous tokens).
  - Mandatory fail-closed revocation sync (separate push vs contiguous pull cursors, startup/staleness `503` + live WS `4503`, per-session `session_id` + `jti` tracking, multi-node `4401` fan-out + retryable `pending_terminations`).
  - Provider-verified scope claims (`team.id` from Slack `oauth.v2.access`, `guild.id` from Discord `oauth2/token`, `chat_id` from verified Telegram `/start <nonce>`) + Discord `channel_id`-to-`guild_id` verification.
  - Honest per-mode `$0` zero-egress attachment capability matrix (0 B bridge file egress across all platforms/modes).
  - Strictly downward Rust crate layer graph (`Layer 1 goat2-host-kit` → `Layer 2 goat2-host-channels` → `Layer 4 goat2-host-ports` → `Layer 5 goat2-host-core` / `goat2-host-ws`).
  - GOAT 1 (`916b5ccc1b2`) multi-connection Slack + `slackBotRouting.ts` parity.

## Cycles 2–5 — Implementation Across All 4 Layers
1. **Shared Contracts & Atomic Security Fences (`crates/goat2-contracts`, `packages/contracts-rs`, `packages/contracts`, `crates/goat2-host-kit`, `goat2-host-ws`, `goat2-host-core`, `apps/desktop`):**
   - Added `crates/goat2-contracts/src/bot_channels.rs`, `InputSource::{Discord, Telegram}`, `ClientFrame::BotChannel`, `CommandValue.bot_channel`, `HostFrame::HostStatus.bot_channels`, and blessed `packages/contracts-rs` (TS + JSON Schemas).
   - Wired atomic fences: `dedupe.rs` secret bypass, exhaustive non-wildcard `phone_policy.rs` (`ConfigureByob`/`Disconnect`/`RemoveConnection` = `LocalUiOnly`), `remote_settings.rs` `PeerSecretFilter`, generalized `capabilities.rs` `NO_PERSONAL_CAPABILITIES` for unlinked Discord/Telegram/Slack threads, `http_guard.rs` `/api/channels/oauth/callback` navigation guard, `channel_oauth_http.rs` recessed-precision zero-JS CSP callback, and Desktop `goat2://oauth/callback` deep links (`apps/desktop/src/app/deepLinks.ts`).
2. **Layer-Compliant `$0` Zero-Egress Direct Attachment Pipeline (`goat2-host-kit/src/channel_ssrf.rs`, `goat2-host-channels/src/attachments.rs`, `goat2-host-core/src/channels/attachments.rs`):**
   - DNS-pinned HTTPS direct CDN downloader rejecting private/loopback/link-local/CGNAT/mapped-v6 IPs on every hop, manual `<= 3` redirect verification stripping `Authorization` on cross-origin redirect, hard streaming 20 MiB byte caps, magic-byte MIME sniffing (rejecting HTML/SVG/ELF/PE/Mach-O), `0o600` blob staging into `<thread_dir>/blobs/` via `AttachmentStageSink`, wired into Slack Socket Mode + Managed Slack + Discord BYOB/Managed + Telegram BYOB inbound paths.
3. **Zero-Egress Cloudflare Worker Bridge (`packages/channels-bridge/`):**
   - Implemented Worker + D1 schema (`0001_init.sql`) + Durable Object `HostHub` with zero new npm dependencies (Web Crypto API).
   - Deployed live to `https://channels.trygoat.ai` (`GET /healthz` → 200 OK), provisioned distributed Slack App (`GOAT Channels`, Public Distribution ON, Events URL verified live by Slack) and Telegram `@trygoat_ai_bot` (webhook verified live).
   - Stopped cleanly at Discord Developer Portal hCaptcha ("I am human") when creating a new Discord app (owner follow-up item).
4. **Native Rust Channel Adapters & Supervised Host Runtime (`crates/goat2-host-channels/src/{discord/, telegram/, bridge_client.rs, slack_oauth.rs, unified_manager.rs, unified_runtime.rs}`):**
   - Multi-workspace Slack OAuth v2 (`SlackOAuthTokenStore` AES-256-GCM sealing + real `auth.test` ping + legacy `ClientFrame::SlackChannel` backward compatibility).
   - Native Discord Gateway v10 WS + REST v10 + dynamic bucket rate limiter + 2,000-codepoint fence-aware chunker + CJK table-to-bullets + `allowed_mentions` sanitization + 5-attempt link-code lockout + `ambiguous` non-retry outbox.
   - Native Telegram Bot API `getUpdates` long-polling + HTML/MarkdownV2 escaping with `400` plain-text fallback + 3,900-codepoint fence-aware chunker + forum topic General (`id=1`) omission + verified `/start <nonce>` deep-link redemption.
   - `UnifiedChannelSupervisor` driving live BYOB Discord Gateway, BYOB Telegram polling, Managed `BridgeWsRunner` (with `delivery_ack`), and outbound reply delivery (preserving `notified_seq` on error).
5. **Web, Desktop & Mobile Unified UX + 9-Locale i18n + Parity (`apps/web`, `apps/mobile`, `packages/goat2-client`, `packages/client-runtime`, `scripts/surface-parity.json`):**
   - Live 3-platform `Settings › Bots & Channels` overview (removing read-only sidecar stubs), Slack multi-workspace panel + BYOB disclosure, Discord & Telegram pages, `ConnectHub` / `BotInspector` / `signInReconcile` wiring, and all 9 Web & Mobile i18n locales (`de`, `en`, `es`, `fr`, `ja`, `ko`, `pt-BR`, `ru`, `zh`).

## Cycle 6 — Verification, Visual/Simulator Proof & Terra C-Gate
- **C-Gate R1 (`REQUEST_CHANGES`, 4 P1s + 1 P2):** Resolved (1) separate push vs contiguous pull revocation cursors, (2) per-session `session_id` + `jti` tracking for overlapping sockets, (3) eliminated caller-supplied Telegram handoff JSON trust in favor of bridge-verified `telegram_bound_handoffs`, (4) real supervised Discord/Telegram/Bridge runtime loops + real Slack `auth.test` ping, and (P2) `pending_webhook_deliveries` offline queue.
- **V3 Mobile Paired E2E catch (P0):** Caught duplicate Axum route merge for `GET /api/channels/oauth/callback` in `crates/goat2-host/src/server.rs:769`; removed duplicate merge (already mounted via `goat2-host-ws/src/lib.rs:42`).
- **C-Gate R2 (`REQUEST_CHANGES`, 4 P1s):** Resolved (1) exact Discord (`guildId`) & Telegram (`method` + `payload`) managed outbound envelopes + never advancing `notified_seq` on error, (2) live zero-egress direct attachments wired through `UnifiedInboundMessage` → `HostUnifiedChannelSink` → `download_inbound_attachments_with_text`, (3) `platform` + `bridge_nonce` `hostState` on Telegram `redeem_oauth` + `delivery_ack` in `BridgeWsRunner`, and (4) `webhook_dedup` rollback on D1 enqueue failure (`503`), real `sendFrame` failure propagation (`202`), and explicit `delivery_ack` before deleting queued deliveries.
- **C-Gate R3 (`REQUEST_CHANGES`, 3 durability P1s) & R4 (`REQUEST_CHANGES`, 2 atomic D1 P1s):** Resolved (1) Managed Discord/Telegram/Slack outbound routed through durable per-chunk SQLite outboxes (`crates/goat2-host-channels/src/unified_outbox.rs`) with automatic periodic retry (`run_managed_outbox_loop`, zero extra card updates needed) and strict terminal `Ambiguous` non-retry so earlier `Delivered` chunks are never replayed when a later chunk returns HTTP 5xx/timeout, (2) Bridge commits `webhook_dedup` + companion updates + `pending_webhook_deliveries` in ONE single atomic D1 `DB.batch([...])` transaction (zero split-commit event loss on Worker crash; live host crash redelivery + `inflightDeliverySentAt` 30s alarm unstick + `delivery_nack` immediate retry), and (3) Telegram `/start <nonce>` executes `spent_nonces` strict `INSERT` + `webhook_dedup` + `channel_bindings` + `pending_deeplinks` delete + `telegram_bound_handoffs` (with `NOT NULL` ownership subquery guard) + `pending_webhook_deliveries` in ONE single atomic D1 `DB.batch([...])` transaction (single winner across concurrent `/start <same-nonce>` updates; full rollback on mid-batch failure).

### Verification Proofs
- `python3 scripts/check-layers.py --manifests`: PASS (`56 crates, 0 violations`)
- `cargo clippy -p goat2-contracts -p goat2-host-kit -p goat2-host-channels -p goat2-host-ports -p goat2-host-ws --tests -- -D warnings`: PASS (`0 warnings`)
- `cargo test -p goat2-contracts --test generated`: PASS (`6/6`)
- `cargo test -p goat2-host-channels`: PASS (`195/195` unit + `1/1` integration)
- `cargo test -p goat2-host-core --lib channels::`: PASS (`39/39`)
- `cargo test -p goat2-host-core --lib bot_channel`: PASS (`3/3`)
- `cargo test -p goat2-host-ws channel_oauth_http::`: PASS (`3/3`)
- `cargo check --workspace --tests`: PASS (`0 errors`)
- `pnpm --filter @goat2/channels-bridge typecheck && test`: PASS (`27/27`)
- `pnpm --filter @goat2/web` channel suites: PASS (`30/30`)
- `pnpm --filter @goat2/client-runtime` channel methods: PASS (`11/11`)
- `node --test apps/desktop/src/app/deepLinks.test.ts`: PASS (`5/5`)
- `pnpm --filter @goat/mobile` `reactCompilerCoverage` + `colorClassCoverage` + `catalogs` (9 locales) + channel tests: PASS (`1,903/1,903`)
- `pnpm check:parity`: PASS (`0 findings`)
- `pnpm check:i18n`: PASS (`9 languages, 9,739 keys, 0 missing, 0 hardcoded UI strings`)
- `pnpm check:ratchets`: PASS (`38/38`)
- `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS (`0 findings`)
- Web Light & Dark Playwright visual captures: verified 5 screens (`0` errors, AAA contrast, `0` overflow)
- Mobile iOS Simulator Hermes Paired E2E (`GOAT Dev iPhone`, Hermes bytecode v99, isolated scratch GOAT Dev host, GOAT Phone Use `screen.phone()`): verified live populated `Settings › Channels` screen (`0` JS/LogBox errors, clean `xcrun simctl shutdown all` teardown)
- `.dSYM` bundles in `target/debug/deps`: `0`
- `NOT RUN:` Live Discord Managed OAuth2 end-to-end test (blocked on owner completing Discord Developer Portal hCaptcha and binding `DISCORD_*` + `REVOCATION_*` secrets on `goat2-channels-bridge`); re-deploying updated `packages/channels-bridge` durability commits to live Cloudflare Worker `goat2-channels-bridge` (owner follow-up alongside `DISCORD_*` + `REVOCATION_*` secret binding); full cross-platform `cargo test --workspace` (dispatched post-merge on `goat2` tip per `AGENTS.md`).
