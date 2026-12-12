# 2026-12-12 — Channels bridge live repair (Slack / Telegram / Discord 1-Click)

## Problem
Every authenticated route on `channels.trygoat.ai` (Slack, Discord, Telegram 1-Click start, host connect)
answered `503 revocation_unconfigured`. Fixing that exposed three more live faults, each of which alone
would have refused every real host.

## Root causes (live, observed)
1. **No revocation feed.** `REVOCATION_FEED_URL/TOKEN` and `REVOCATION_PUSH_SECRET` were unset on
   `goat2-channels-bridge`, and `auth.trygoat.ai/v1/revocations/feed` did not exist (404).
2. **Wrong audience.** The bridge required `aud = pen-relay`; goat-cloud mints host entitlements with
   `goat2-pen-relay` (the Pen relay checks the same value).
3. **Wrong key endpoint.** `auth.trygoat.ai/v1/keys` serves the Go relay's `{kid, pub}` list; the bridge's
   JWK verifier needs `/.well-known/jwks.json` (OKP/Ed25519). Scratch interop run (goat-cloud
   `mintEntitlementToken` + JWKS handler against the bridge's `verifyEntitlementJws`): old config
   rejects with `untrusted_entitlement` / `audience_mismatch`, new config accepts with matching
   account, node and `uplink` scope.
4. **Live D1 schema drift.** `migrations/0001_init.sql` was edited after it had been applied, so live
   `goat2-channels-db` kept `active_host_sessions` keyed by `node_id` (no `session_id`) and lacked
   `telegram_bound_handoffs`, `pending_webhook_deliveries` and four indexes.

## Changes
- goat-cloud (`goat-si/goat-cloud` `main` `b250812`, `9cc2918`): `GET /v1/revocations/feed` over an
  append-only AUTOINCREMENT event log fed by an `AFTER INSERT` trigger on `revocations` (migration
  0006, backfilled; the `revocations` rowid can be reused after `clearMeshForgetNodeRevocation`
  deletes the newest row). Fails closed (503 unset token, 401 missing/wrong bearer); random per-log
  epoch; `latestEventId` read before the page and bounding it. Relay revocation fan-out also pushes
  to `/v1/internal/revocations/push` when `CHANNELS_BRIDGE_REVOCATION_PUSH_URL/_SECRET` are set.
- Bridge (this branch): audience `goat2-pen-relay`; JWKS `/.well-known/jwks.json`;
  `REVOCATION_FEED_URL` var; `syncRevocationFeed` drains every page, clears `last_synced_at` as soon as
  a page says `hasMore` and restores it only after the last page, restarts from zero when the epoch
  or `latestEventId` changes between pages; migration 0002 repairs the drifted schema and aborts if
  any `active_host_sessions` row exists. Applied migrations are never edited again.

## Live actions (2026-12-12)
- goat-cloud: migration 0006 applied remotely (2 existing revocations backfilled); deployed from
  `deploy/revocation-feed-live` = the previously live `d6e20a4` + the feed commits, so the undeployed
  mesh-vouch PR (#1, `9c01d24`, migration 0005) stays undeployed.
- goat2-channels-bridge: live `active_host_sessions` count 0 checked, migration 0002 applied remotely,
  deployed from this branch; new 32-byte feed token and push secret bound on both workers (values
  never printed).

## Verification
- goat-cloud: `vitest` 53/53 on `main`, 37/37 on the deploy branch; `tsc --noEmit` clean; RED: feed tests
  fail without the implementation.
- Bridge: `pnpm --filter @goat2/channels-bridge typecheck` clean, `test` 36/36; RED: the 4 sync tests,
  the schema-repair test and both config tests fail without their fixes; wrangler local D1 applies
  0001+0002 and goat-cloud 0001-0006.
- Live: `/v1/revocations/feed` 401 without or with a wrong bearer, 200 with the token;
  `/v1/internal/revocations/sync` 200 (cursor 2); `revocation_sync_meta.last_synced_at` fresh;
  Slack, Discord and Telegram start routes answer `401 missing_entitlement` without a token (gate passed).
- Review: Codex `gpt-6.1-terra` xhigh, two rounds; all P1s fixed (feed paging, epoch generation,
  freshness during partial drains, epoch change mid-drain, session-row guard on the 0002 drop).

## Open
- Discord: `DISCORD_CLIENT_ID/SECRET/PUBLIC_KEY/BOT_TOKEN` are still unset on the bridge; Discord start
  answers `503 discord_unconfigured` once authenticated. Owner action in the Discord Developer Portal.
- goat-cloud `main` is ahead of live by the mesh-vouch PR #1 and its migration 0005 (owner decision).
- P2 (fix forward): after a same-second `mesh_forget` → re-register, goat-cloud only looks at current
  revocations when choosing a fresh `iat`, so the bridge can briefly refuse the new token until it
  expires or is refreshed.
- NOT RUN: a real host token from a signed-in GOAT host through Slack/Telegram start; a live
  goat-cloud-originated push to the bridge; Telegram `setWebhook` target and Slack redirect URL checks.
