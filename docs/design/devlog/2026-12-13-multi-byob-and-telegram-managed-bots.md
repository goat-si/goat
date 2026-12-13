# Multi-BYOB Web/Mobile Settings & Telegram Managed Bots (Bot API 9.6)

- **Date:** 2026-12-13
- **Base:** `origin/goat2` (`3981a027f9f`)
- **Scope:** Remove single-BYOB overwrite lock-in across Web and Mobile channel settings, enable paired-phone BYOB and `botBindings` management, and add Telegram Bot API 9.6 Managed Bots (`KeyboardButtonRequestManagedBot`, `managed_bot` / `managed_bot_created`, `getManagedBotToken`).

## Architecture & Changes

1. **Multi-BYOB Web Settings (`apps/web/src/settings/`):**
   - Added `ChannelByobConnectionsList` in `ChannelCommonParts.tsx` showing each BYOB connection's status, independent `Edit` selection, inline-confirmed `Remove`, and `Add another bot` action.
   - Updated `DiscordSettingsPage.tsx`, `TelegramSettingsPage.tsx`, and `SlackSettingsPage.tsx` so `Add another bot` omits `connectionId` on `configure_byob` (letting the host mint a fresh connection ID) while `Edit` targets a specific `connectionId`.
   - Added all 9 locales in `apps/web/src/i18n/translations/*/settings.channels.json`.

2. **Mobile BYOB & `botBindings` Management (`apps/mobile/src/features/settings/`, `packages/goat2-client`, `packages/client-runtime`, `crates/goat2-host-ws`):**
   - Updated `bot_channel_policy` in `crates/goat2-host-ws/src/ws/phone_policy.rs` so `BotChannelOp::ConfigureByob` requires `settings:write` on owner-paired phones (temporary web sessions and remote machine pivots remain denied; destructive `Disconnect` and `RemoveConnection` remain `LocalUiOnly`).
   - Added `MobileBotBindingsSection` and `MobileByobConfigPanel` in `apps/mobile/src/features/settings/MobileBotChannelsByobParts.tsx` wired into `MobileBotChannelsParts.tsx`.

3. **Telegram Managed Bots (Bot API 9.6) (`crates/goat2-host-channels`, `packages/channels-bridge`, Web/Mobile Telegram settings):**
   - Added `KeyboardButtonRequestManagedBot`, `KeyboardButton`, `ReplyKeyboardMarkup`, `ManagedBotCreated`, and `ManagedBotUpdated` types to `crates/goat2-host-channels/src/telegram/bot_api_types.rs` and added `"managed_bot"` to `ALLOWED_UPDATES`.
   - Added `send_managed_bot_request` and `get_managed_bot_token` (with secret redaction) in `bot_api.rs`, plus `TelegramChannelManager::provision_managed_bot` in `manager.rs`.
   - Added `buildManagedBotRequestMarkup`, `getManagedBotToken` outbound support, and `update.managed_bot` / `message.managed_bot_created` webhook handling in `packages/channels-bridge`.
   - Added Managed Bots (Bot API 9.6) disclosure section to `TelegramSettingsPage.tsx` and Mobile Telegram BYOB panel.

## Verification

- `cargo test -p goat2-host-channels telegram::tests_http`
- `cargo test -p goat2-host-ws bot_channel`
- `pnpm --filter @goat2/channels-bridge test`
- `pnpm --filter @goat2/client-runtime exec vitest run src/goat2/unifiedBotChannelMethods.test.ts`
- `pnpm --filter @goat2/web exec vitest run src/settings/DiscordSettingsPage.test.tsx src/settings/TelegramSettingsPage.test.tsx src/settings/SlackSettingsPage.test.tsx src/settings/ChannelsSettingsPage.test.tsx`
- `pnpm --filter @goat2/mobile exec vitest run src/features/settings/SettingsChannelsRouteScreen.test.tsx src/features/settings/useMobileBotChannels.test.tsx`
- `pnpm check:i18n`, `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:frontend --changed origin/goat2`, `pnpm check:parity`, `node apps/web/scripts/check-entry-bundle.mjs`, `node scripts/check-discipline.ts origin/goat2 HEAD`
- `NOT RUN:` Release Hermes iOS Simulator proof (`thr_9e715430`) for `apps/mobile` production changes.
