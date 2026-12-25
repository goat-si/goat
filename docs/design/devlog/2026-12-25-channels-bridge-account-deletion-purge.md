# The channels bridge erases an account's channel data when the account is deleted

## Goal

When a person deletes their account, the channels bridge forgets their Slack, Discord and Telegram connections and every
message waiting for their machine at once, and stores nothing new for them (App Store 5.1.1(v), Google Play account deletion).

## Baseline & Audit Evidence

- Baseline `039284051d` (2026-12-25). Observed: `account_deleted` was handled like any revocation. It closed host sockets and left
  every `channel_bindings` row (Discord user IDs, Telegram chat IDs) and `pending_webhook_deliveries` row (message text) in D1.
  Webhooks for those bindings were still queued for 24 hours each.
- A queued delivery named only its host node, which cannot tell two accounts on one machine apart.
- `pending_oauth` (Slack bot token, Discord user ID), `telegram_bound_handoffs` (chat and user ID), `pending_deeplinks` and the
  `discord_channel_guilds` cache also held data of the account.
- An event read from the feed after its `expiresAt` was skipped.

## Decisions

- Only the reason `account_deleted` with a `sub` erases. Any other revocation keeps the data, as on the relays.
- The revocation row and the purge are one D1 batch. A failed purge therefore records nothing, and the feed delivers the event again.
- Rows are deleted, never marked revoked. The purge covers the six tables above.
- Migration 0003 adds `pending_webhook_deliveries.account_id`. Older rows are matched by the workspace,
  server or chat in the stored frame, so another account on the same machine keeps its own.
- A request that was already running cannot write the account back. Queueing requires the account's binding in the same batch.
  Bindings, sign-in handoffs and Telegram links require that no deletion is recorded. An outbound Discord call caches a channel only
  while the account has the server bound.
- An expired deletion still erases rows written up to its `expiresAt`, so replaying the feed keeps what a sign-in after that
  stored. One without a usable expiry erases what exists when it is read.
- `account_deleted` ends every entitlement of the account whatever its issue time, as on the relays.

## Active Branches/SHAs

| Branch | Scope | Base |
|---|---|---|
| `fix/channels-bridge-account-deleted-purge` | `packages/channels-bridge` | `039284051d` |

## Verification Proofs

- `src/accountDeletion.test.ts` runs against SQLite with the real migrations. All its tests fail on the baseline source except the
  control for other revocation reasons.
- Independent review of `a2a5fc268d`: PASS with no P0 or P1. Its P2s are fixed in the next commit, each with a test.
- `pnpm --filter @goat2/channels-bridge test` and `typecheck` results are on the pull request.

NOT RUN: a deletion against the deployed bridge, and migration 0003 on the live database.

## Open Gaps

1. Deploy order: apply migration 0003 first, then deploy the Worker. Without the column the new Worker cannot queue webhooks or
   process a deletion, and once the feed sync is 300 seconds stale the bridge refuses every host.
2. Accounts deleted before this ships keep their rows. After the deploy, `UPDATE revocation_sync_meta SET last_event_id = 0` makes the
   next sync read the feed from the start and erase them, as far back as goat-cloud's feed goes. That reach was not checked. First
   check for accounts that signed in again under the same ID before their old deletion expired: the replay erases those bindings.
3. `webhook_dedup` keys can hold a Slack workspace ID for up to 24 hours.
4. An expired deletion records no revocation. A Slack or Discord sign-in started before the expiry and finished within 10 minutes
   after it can still bind, if the bridge missed both the push and the feed until then.
5. An expired deletion that is pushed is refused (400), and events after it in the same push are not read. The feed delivers them.
6. A message already being sent to the host when the deletion arrives is not recalled.
