# 2026-12-12 — Unified Multi-Platform Bot Channels & 1-Click OAuth Bridge

- **Branch:** `goat/a6ee0864`
- **Base SHA:** `6a2386c01f9` (`origin/goat2`)
- **PRD:** [`docs/design/unified-bot-channels-oauth-bridge.md`](../unified-bot-channels-oauth-bridge.md)
- **Work Class:** C4 (OAuth/secrets, JWT/PoP auth, webhook signatures, multi-tenant isolation, zero-egress SSRF boundary, shared contracts across Host/Web/Desktop/Mobile/Bridge)
- **Merge Policy:** Release freeze active — open Ready PR targeting `goat2`, **DO NOT MERGE**.

---

## Cycle 1 — Research, Docs-First PRD & A-Gate

### Research & Audit Summary
1. **Clean-Room Channel & Gateway Synthesis:** Completed architectural design for positive-list adapter capabilities, two-phase durable ingestion, 3-tier self-echo suppression, `ambiguous` non-retry outbox invariant, 4-layer privilege narrowing, DNS-pinned zero-egress attachment pipeline, and platform-specific chunking/formatting/rate-limiting.
2. **Host, Layer & Contracts Audit (`crates/goat2-host-channels`, `goat2-contracts`, `goat2-host-core`, `goat2-host-ws`, `goat2-host-kit`, `goat2-host-ports`):**
   - Confirmed `slack_connections` SQLite schema is already multi-row, while `slack_runtime.rs` currently pins `DEFAULT_CONNECTION_ID = "slack-default"`.
   - Confirmed `slack_runtime/flow.rs:260` drops inbound Slack attachments (`attachments: Vec::new()`).
   - Verified crate layer rules (`scripts/check-layers.py`): `goat2-host-kit` is Layer 1, `goat2-host-channels` is Layer 2, `goat2-host-ports` is Layer 4, `goat2-host-core` is Layer 5, and `goat2-host-ws` is also Layer 5. Shared pure SSRF/URL/size validators therefore belong in Layer 1 (`goat2-host-kit/src/channel_ssrf.rs`), re-exported by `goat2-host-ports`, consumed by Layer 2 `goat2-host-channels/src/attachments.rs` via an `AttachmentStageSink` trait implemented in Layer 5 `goat2-host-core`.
   - Verified `http_guard.rs` (`is_oauth_callback_navigation`), `remote_settings.rs` (`PeerSecretFilter`), `phone_policy.rs` (exhaustive op gating), and `dedupe.rs` (secret bypass).
3. **GOAT 1 Parity Audit (`916b5ccc1b2`):**
   - Verified GOAT 1 supported multi-connection manual Socket Mode Slack (`apps/server/src/channels/slack/slackChannelSettingsFile.ts:28-66`, `SlackChannelRuntime.ts:2-4, 158-163`), `userAccess` (`linked` / `workspace`) + `unlinkedRuntimeModeCeiling`, `channelScope` (`all` / `listed`), `botBindings`, `revoked` state, and pinned-conversation + deleted-bot + name-prefix routing (`slackBotRouting.ts:22-110`).
   - Verified GOAT 1 had zero Discord or Telegram adapters, contracts, or settings.
4. **Web / Desktop / Mobile / Parity Audit:**
   - Confirmed `ChannelsSettingsPage.tsx` currently shows Discord and Telegram as read-only placeholder cards (`SIDECAR_CHANNELS`), `apps/desktop/src/app/deepLinks.ts` lacks a `goat2://oauth/callback` handler, and all 9 Web/Mobile i18n catalogs + `scripts/surface-parity.json` + `scripts/ratchets.json` + Mobile React Compiler / color token gates must remain green.

### A-Gate Log
- **Round 1 (`REQUEST_CHANGES`, 6 P1 blockers):** Caught (1) underspecified bridge JWT/node/ownership verification & D1 conflict handling, (2) contradiction between universal file pipeline goal and Managed Telegram/Discord ambient attachment boundaries, (3) Layer 2 → Layer 4 dependency violation (`goat2-host-channels` → `goat2-host-ports`), (4) unfenced intermediate roadmap cycles before `phone_policy`/`dedupe`/`remote_settings` wiring, (5) inaccurate GOAT 1 Slack single-workspace claim & omitted `slackBotRouting.ts` behaviors, and (6) private portal/workspace inventory details in public repo docs.
- **Round 2 (`REQUEST_CHANGES`, 3 P1 blockers + 1 P2 layer diagram fix):** Closed attachment capability matrix, GOAT 1 parity, and clean-room hygiene. Caught (1) JWT claim mismatch vs `pen/internal/relayserver/entitlement.go` (`nodeId`, `scopes`, `accountId`/`sub` reconciliation, plus revocation push/staleness/live-WS termination), (2) missing provider-verified scope proof on claim & Discord channel-to-guild verification on managed sends, (3) `HostStatus.bot_channels = false` needing to be a server-enforced admission gate across every WS/HTTP/bridge entry point in Cycles 2–3, and (4) `goat2-host-ws` being Layer 5 rather than Layer 6.
- **Round 3 (`REQUEST_CHANGES`, 2 P1 blockers):** Closed provider-verified scope proof, Discord channel-to-guild check, server-enforced default-off gate, and Layer 5 diagram. Caught (1) `relayAllowed === true` alone admitting phone/client-only tokens without `HasUplinkScope()` (`entitlement.go:207-211`), and (2) unconfigured revocation feed & account/JTI-only revocation fan-out across multiple live nodes (`revocation.go:29, 66-77`).
- **Final A-Gate Polish & Lock:** Locked mandatory `REVOCATION_FEED_URL` + `REVOCATION_FEED_TOKEN` cursor-based catch-up/replay alongside `REVOCATION_PUSH_SECRET`, startup fail-closed before first sync (`503`), silent push outage / staleness fail-closed (`503` HTTP + `4503` active WS close), and durable `pending_terminations` retryable multi-node fan-out (`4401`). All Cycle 1 A-Gate P1s are locked in spec; proceeding into Cycle 2 implementation.

### Verification Log (Cycle 1)
- `scripts/disk-preflight.sh`: PASS (`521 GB free`, `kache 2.4.0` ok)
- `NOT RUN:` Rust/TS build & test suites (Cycle 1 is docs-only roadmap; execution begins in Cycle 2 after A-Gate APPROVE).
