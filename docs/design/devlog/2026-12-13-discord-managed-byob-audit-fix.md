# Managed + BYOB Discord End-to-End Audit & Fix

## Goal
Make Managed (1-Click OAuth / HTTP Interactions) and BYOB (Gateway WebSocket) Discord work reliably end-to-end:
- Installing Managed Discord captures the installing owner's Discord identity (`identify` scope + `/users/@me`), auto-links the owner in `discord_user_links` (`RuntimeMode::FullAccess`), binds `user:<id>` for 1:1 Bot DM routing, and registers guild slash commands (`/goat`, `/new`, `/link`) immediately with the full managed bot permission bitfield (`ADD_REACTIONS` + `SEND_MESSAGES_IN_THREADS`).
- Slash commands preserve all options/subcommands, component interactions (`type 3`) and modal submits (`type 5`) extract text, autocomplete (`type 4`) returns `{ type: 8, data: { choices: [] } }`, `/link` defers ephemerally (`flags: 64`) including on dedup hits, Group DMs and unbound scopes return immediate ephemeral `{ type: 4 }` (never hanging on `"GOAT is thinking..."`), and outbound delivery completes deferred interactions via `edit_interaction_original` (`PATCH /webhooks/{appId}/{token}/messages/@original`) and `send_interaction_followup` (`POST /webhooks/{appId}/{token}`) without sending `Authorization: Bot`.
- Host inbound/outbox handling provides Managed + BYOB parity: zero-race interaction tracking, `/link` in DMs and guild interactions, multi-server DM `/link` lookup, `Workspace` DM auth fence, `/new` `notified_seq` reset, `AccountNotLinked` / deny notices without BYOB guild spam, BYOB 3s deferred ACK + chunked replies, and `4014` / invalid-token status persistence.
- Web & client copy honestly explains Managed slash commands (`/goat`, `/new`, `/link`) vs BYOB plain-message DMs.

## Baseline & Audit Evidence
- Baseline branch commit: `0f756c0b65` (branched from `origin/goat2`; tip `9385f919b0` at audit time).
- Live read-only forensics (reported by remote read-only audit subagents on 2026-12-13 across Discord Developer Portal, Discord Web application-command-index, Cloudflare bridge/D1 state, and local host SQLite/logs):
  - **0 Global and 0 Guild slash commands** were registered for the managed Discord app, so typing `/link ...` sent plain text and 0 HTTP interaction requests reached `/v1/channels/discord/interactions` after initial PING verification.
  - `packages/channels-bridge/src/oauth.ts` (at `0f756c0b65`): requested `scope: "bot applications.commands"` without `identify`, omitted `integration_type=0`, used `permissions=68608` (missing `ADD_REACTIONS` bit 6 and `SEND_MESSAGES_IN_THREADS` bit 38), dropped installer identity, and never bound `user:<id>` or registered guild commands.
  - `packages/channels-bridge/src/webhooks.ts` (at `0f756c0b65`): emitted only `text: "/${commandName}"` (dropping 100% of `data.options`), silently dropped DM interactions (`guildId.length === 0`) while returning hanging `{ type: 5 }`, returned `{ type: 5 }` for unbound scopes and autocomplete, and lacked ephemeral `/link` deferral.
  - `packages/channels-bridge/src/outbound.ts` (at `0f756c0b65`): lacked `edit_interaction_original` / `send_interaction_followup` actions and always sent `Authorization: Bot` without scrubbing tokens from upstream errors.
  - `packages/channels-bridge/wrangler.toml` (at `0f756c0b65`): Workers Observability was not enabled.
  - `crates/goat2-host-channels/src/unified_manager.rs`, `src/unified_runtime.rs`, `src/unified_outbox.rs`, `src/discord/*` (at `0f756c0b65`): left `discord_user_links` empty on OAuth complete, lacked interaction-token tracking/relay for Managed & BYOB, did not handle `/goat`/`/new`/`/link` in guild interactions or unlinked DM notices, did not reset `notified_seq` on `/new`, skipped BYOB 3s deferred ACKs and reply chunking, and did not persist Gateway `4014` / `get_gateway_bot` auth errors.

## Decisions
1. **Non-overlapping slash command registration (`packages/channels-bridge/src/discordCommands.ts`, `scripts/register-discord-commands.ts`):** Guild commands register automatically on OAuth install (`context 0`), while the deploy-time global command helper registers strictly `integration_types: [0]` + `contexts: [1]` (`BOT_DM` only, omitting deprecated `dm_permission`) so guilds never show duplicate `/goat`, `/new`, `/link` entries and Group DMs (`context 2`) are excluded.
2. **Atomic DM cascade unbind (`packages/channels-bridge/src/oauth.ts`):** Unbinding a Discord guild executes `[revokeScopeStmt, cascadeDmStmt]` inside a single `env.DB.batch([...])` transaction so transient D1 failures roll back cleanly and remain retryable.
3. **Host-core and mobile boundaries:** Kept `crates/goat2-host-core/src/` at `0` net diff and left `apps/mobile/` untouched (`0` diff) because Mobile production changes require a macOS iOS Simulator Hermes Release screenshot gate. Mobile still inherits the updated honest host `DISCORD_MANAGED_ATTACHMENT_NOTE` via `crates/goat2-host-channels/src/discord/mod.rs`, and `@goat2/client`'s `botChannelLinkCommand(code, platform?, mode?)` is ready for any follow-up Mobile UI slice.
4. **File-length ratchet splits:** Extracted `packages/channels-bridge/src/discordWebhooks.ts`, `packages/channels-bridge/src/discordWebhooksOutbound.test.ts`, `crates/goat2-host-channels/src/unified_discord_outbox.rs`, and `crates/goat2-host-channels/src/discord/rest_interactions.rs` to stay cleanly isolated from sibling Slack work and keep every authored file `<= 1000` lines.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/87202728` | Managed + BYOB Discord audit lane | `packages/channels-bridge/`, `crates/goat2-host-channels/`, `packages/goat2-client/`, `apps/web/` | Base `0f756c0b65` -> Ready PR (2026-12-13, `merge=false` during freeze) |

## Verification Proofs
Observed on working tree before commit (2026-12-13):
- `scripts/disk-preflight.sh` -> exit `0`
- `pnpm --filter @goat2/channels-bridge typecheck && pnpm --filter @goat2/channels-bridge test` -> exit `0` (`7/7` files, `46/46` tests)
- `cargo fmt -p goat2-host-channels && cargo clippy -p goat2-host-channels --all-targets --no-deps -- -D warnings && cargo test -p goat2-host-channels` -> exit `0` (`244/244` unit + `1/1` integration tests)
- `pnpm --filter @goat2/client typecheck && pnpm --filter @goat2/web typecheck` -> exit `0`
- `pnpm --filter @goat2/web exec vitest run src/settings/DiscordSettingsPage.test.tsx src/settings/ChannelsSettingsPage.test.tsx` -> exit `0` (`2/2` files, `22/22` tests)
- `pnpm check:i18n` -> exit `0` (`9` languages, `10467` keys, `0` missing, `0` problems)
- `pnpm check:ratchets` -> exit `0` (`file-lines-over-1000: 0/0`, `rust-file-lines-over-1000: 133/134`, `ts-orphan-exports-and-stubs: 252/254`)
- Dual A-Gate (2 reviewers, R1/R2) and Dual C-Gate (2 reviewers, R1/R2) -> both `APPROVE`, `0` P0/P1 remaining.
- `NOT RUN:` Live Cloudflare Worker deploy (`wrangler deploy`), live global Discord command registration (`packages/channels-bridge/scripts/register-discord-commands.ts` against production bot credentials), live Discord client end-to-end DM test after deploy, iOS/Android Mobile simulator run (`apps/mobile/` untouched), and full workspace `cargo test --workspace`.

## Open Gaps
1. **Post-merge / production rollout (owner action):** Deploy `packages/channels-bridge/` to Cloudflare Workers, run `packages/channels-bridge/scripts/register-discord-commands.ts` once with `DISCORD_CLIENT_ID` + `DISCORD_BOT_TOKEN` to register global `BOT_DM` commands (`/goat`, `/new`, `/link`), then reconnect Managed Discord in GOAT Settings > Channels to auto-link the owner and register guild commands.
2. **Optional Mobile UI follow-up (on macOS with iOS Simulator):** Pass `connection.platform` and `connection.mode` into `botChannelLinkCommand` in Mobile channel settings screens to display `/link <code>` explicitly on Managed Discord (the shared `@goat2/client` helper already supports it).
