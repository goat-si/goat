# 2026-12-13 — Channels Live Audit (Slack, Discord, Telegram) & Telegram Fixes

## Scope & Base
- Base SHA: `0f756c0b65e` (`origin/goat2`)
- Work class: **C3** (channels bridge + Telegram host adapter/runtime/outbox + Web Telegram handle polish; `crates/goat2-host-core/src/` untouched, net lines `= 0`; `apps/mobile/` untouched, net lines `= 0`).
- Sibling lanes coordinated to minimize overlap:
  - Managed Slack lane (`thr_2d9311c5`)
  - Managed Discord lane (`thr_a3d25ea7`)

## Live Portal & Cloudflare Audit Summary (Read-Only, 2026-12-13)
1. **Cloudflare `goat2-channels-bridge` (`channels.trygoat.ai`)**:
   - Live worker deployment is stale at commit `9aefaadc361` (`2026-12-12T07:22Z`; later versions `v9..v12` were secret-only updates). Missing `#5647` (`state_ref` / hosted-web handoff) and `#5829` (Telegram Bot API 9.6 Managed Bots).
   - All 13 expected secrets configured (verified existence only; zero values inspected). Plaintext vars match `packages/channels-bridge/wrangler.toml`.
   - D1 `goat2-channels-db`: `0001_init.sql` and `0002_live_schema_repair.sql` applied; 12 tables and 17 indexes present; revocation sync healthy (`*/2 * * * *`). Worker Observability is `null`.
2. **Slack Developer Portal (`GOAT Channels`)**:
   - Publicly distributed; Event Subscriptions (`.../slack/events`), Interactivity (`.../slack/interactions`), and OAuth Redirect (`.../slack/oauth/callback`) configured.
   - Missing: `/new` slash command (0 commands configured), `commands` bot scope (also missing in `packages/channels-bridge/src/oauth.ts`), and `message.mpim` bot event.
   - Code gap noted for sibling lane: `packages/channels-bridge/src/webhooks.ts` (`handleSlackEventsWebhook`) and `crates/goat2-host-channels/src/unified_runtime.rs` strip `bot_id`/`subtype` on Managed Slack messages.
3. **Discord Developer Portal (`GOAT#6642`)**:
   - Interactions Endpoint (`.../discord/interactions`), OAuth2 Redirect (`.../discord/oauth/callback`), Public Bot ON, and Message Content Intent ON.
   - Missing: 0 Global and 0 Guild slash commands registered (`/goat`, `/new`, `/link`); Guild Install defaults omit `bot` scope and permissions (`0`).
   - Code gap noted for sibling lane: `packages/channels-bridge/src/oauth.ts` `permissions=68608` omits `SEND_MESSAGES_IN_THREADS` and `ADD_REACTIONS`.
4. **Telegram (`@trygoat_ai_bot` & `@BotFather`)**:
   - Webhook active and delivering; Allow Groups ON; Group Privacy ON.
   - Missing in BotFather/API: **Bot Management Mode (Bot API 9.6) is OFF**; command menu is empty (`/new`, `/link`, `/start`, `/createbot` unset); profile/about/description unset; verify webhook `allowed_updates` includes `managed_bot`.

## Telegram Fixes (4-Layer Plan)
1. **Bridge (`packages/channels-bridge`)**:
   - Extracted Telegram webhook handler into `src/telegramWebhook.ts` (re-exported from `src/webhooks.ts`, keeping both files well below the 1,000-line TS ratchet and isolating diffs from Slack/Discord lanes).
   - Ignore `from.is_bot === true` messages/callbacks and `edited_message`; send best-effort post-commit confirmation on `/start <nonce>` redemption and private-chat-only guidance (60s D1 `webhook_dedup` cooldown, `AbortSignal.timeout(3_000)`, body cancel) on invalid/expired/replayed nonces or unbound DMs; forward `/start <CODE>` on already-bound chats and ignore `/start@OtherBot`; gate `message.managed_bot_created` on `isPrivateChat`; include `chatTitle` on inbound Telegram messages.
   - `src/outbound.ts`: Propagate Telegram HTTP 429 `parameters.retry_after` (falling back to upstream `Retry-After` header) as `retryAfterSecs` + `Retry-After` response header, include `errorCode`, and redact both raw and URL-encoded `botToken`.
2. **Telegram Core (`crates/goat2-host-channels/src/telegram/`)**:
   - `format.rs`: `parse_new_command` and `parse_createbot_command` (with `@BotUsername` targeting and ASCII-letter username validation), plus `chunk_telegram_html_safe` with strict forward-progress and oversized-fence guards (guarantees rendered HTML `<= 4,096` code points even under heavy entity escaping).
   - `config_store.rs`: `delete_conversation_by_key` for `/new` resets.
   - `bot_api_types.rs`: Deserialize `audio`, `video`, `voice` on `TelegramMessage`.
   - `manager.rs`: `record_runtime_error`, `auto_link_verified_user`, `provision_managed_bot_for_owner` (propagating parent link `account_id` + `runtime_mode_ceiling` without privilege escalation), and positive-`i64` filtering on `complete_deeplink_managed` `bot_id`.
   - `manager_inbound.rs`: `EmptyMessage`, `ConversationReset` (preserving media attachments on `/new` captions and requiring DM or linked user), and `ManagedBotRequested` (strictly gated on DM + linked + `RuntimeMode::FullAccess`).
3. **Unified Runtime & Outbox (`crates/goat2-host-channels/src/`)**:
   - `bridge_client.rs`: Carry `retry_after_secs` on `BridgeError::HttpStatus`, sanitize both `code` and `message` against JWT, and normalize `deep_link_bot_handle` with a leading `@` at the host source so Web (`TelegramSettingsPage`, `ChannelCommonParts`), Desktop, and Mobile (`useMobileBotChannels`) all display `@trygoat_ai_bot` consistently.
   - `unified_runtime.rs`: Respawn finished `bridge_worker` handles in `sync_bridge_runner()`; handle `ConversationReset`, `LinkCodeRejected`, `LinkCodeLockedOut`, `AccountNotLinked` (DM-only + 60s bounded per-`(cid, sender_id)` cooldown), and `ManagedBotRequested` replies; move `answerCallbackQuery` strictly after `admit_event`; authorize Bot API 9.6 `managed_bot` / `managed_bot_created` against enabled parent + verified `FullAccess` linked user, resolve entitlement `(jwt, nid)` via `resolve_runtime_creds`, skip duplicate re-provisioning, auto-link verified user, and immediately activate the BYOB worker; record `409 PollingConflict` as connection `Error`; extract BYOB `audio`/`video`/`voice`.
   - `unified_outbox.rs`: Use `chunk_telegram_html_safe` for both Managed and BYOB Telegram; add Managed Telegram HTTP 400 `"can't parse entities"` plain-text fallback; honor `retry_after_secs` on HTTP 429.

## Dual C-Gate Review Record
- **Round 1** (2 independent `gemini-4-neon` reviewers — Correctness/Edge-Cases & Security/Contracts):
  - Caught 1 P0 (`managed_bot` / `/createbot` auth bypass & `FullAccess` `"owner"` escalation), 3 P1s (`x-goat-node-id` mismatch using `holder_id` on Managed `getManagedBotToken`, group `AccountNotLinked` spam, and bridge group `/start` spam + unthrottled notice DoS / missing fetch timeout), plus P2/P3 hardening items (`answerCallbackQuery` pre-auth ordering, `/new@OtherBot` & caption attachment drop, duplicate `managed_bot` notice, long-fence termination guard, `complete_deeplink_managed` `bot_id` filter, encoded token redaction).
- **Round 2** (both reviewers re-audited updated diff):
  - Reviewer 1 (Correctness/Edge Cases): **VERDICT: PASS (0 P0/P1)**
  - Reviewer 2 (Security/Contracts): **VERDICT: PASS (0 P0/P1)**

## Verification Proof (Fresh Runs After Final Edit)
- `pnpm --dir packages/channels-bridge test && pnpm --dir packages/channels-bridge typecheck`: **44/44 passed**, `tsc` exit 0.
- `cargo fmt --check`: exit 0.
- `cargo test -p goat2-host-channels`: **246/246 unit + 1/1 integration passed** (0 failed).
- `cargo clippy -p goat2-host-channels --all-targets -- -D warnings`: exit 0.
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l`: `0`.
- `pnpm --dir apps/web exec vitest run src/settings/TelegramSettingsPage.test.tsx`: **3/3 passed**.
- `pnpm check:ratchets && pnpm --dir apps/web typecheck`: exit 0 (`file-lines-over-1000: 0/0`, all ratchets pass).
- `git diff --stat HEAD -- crates/goat2-host-core/src/ apps/mobile/`: empty (0 lines touched).
- `NOT RUN:` Full Rust workspace test (`cargo test --workspace`), full `apps/web` test suite, mobile simulator E2E (`apps/mobile/` untouched), live Cloudflare Worker deployment (`wrangler deploy`, gated on PR merge + owner confirmation).
