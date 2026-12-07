# Usage page: one account shown once across the fleet

## Goal
The Usage page (All machines, Remaining) shows each provider account once, however many machines use it, without
telemetry and without naming an account the host cannot name. Providers that no machine has set up stop taking a row
each in the sidebar, and a "No current reading" badge says why.

## Baseline & Audit Evidence
Baseline: origin/goat2 at cb48c6861d (2026-12-07).

Reported (owner, 2026-12-07, 22-machine fleet): "Codex 11 accounts across 11 machines", every card "Unattributed · No
current reading · 1 machine", although several readings clearly share one account (same remaining percent, same reset).
The sidebar listed Claude Code, Grok Build, Cursor, OpenCode, Pi, OmO and Muse Code with no accounts.

Observed on one OpenCodex-routed lane VM (no tokens, environments or command lines printed):
- Codex config sends model traffic to a local OpenCodex child (`openai_base_url` on 127.0.0.1); the child is
  linked to a remote OpenCodex home that owns the upstream ChatGPT accounts.
- The host's Codex entry: auth status `unknown` (Codex `account/read` returns no account), probe endpoint set, a quota
  reading last checked 49 minutes earlier and marked stale by `scheduler.status`.
- The child serves no usage or account route locally: `GET /v1/usage` answers `hub_usage_not_a_hub`,
  `GET /v1/usage/windows` is 404.
- Codex 0.172 app-server schema: `GetAccountRateLimitsResponse` carries `accountId`; the turn-time
  `account/rateLimits/updated` snapshot does not.

Inferred from code (cb48c6861d):
- crates/goat2-host-engines/src/providers/usage_account.rs `identity()` returns None when auth is not Authenticated, when
  `probe.auth.endpoint` is set, and for Codex when no account id came with the limits. An OpenCodex-routed machine hits
  all three, so its usage has no `accountKey`.
- apps/web/src/usage/fleetAccountQuota.ts `resolveEntryAccountIdentity` then keys the card per (machine, instance):
  one "Unattributed" card per machine.
- "No current reading" is the client's 5-minute freshness rule (QUOTA_MAX_AGE_MS in quotaVerdict.ts). An
  OpenCodex-routed machine only gets readings from Codex turns, so an idle machine's reading is always stale.
- Sidebar rows came from every enabled entry, installed or not.

Root cause per machine class:
| Class | Host key | Card before | Why |
|---|---|---|---|
| OpenCodex-routed (custom endpoint) | none | one Unattributed card per machine | no account from Codex, custom endpoint; OpenCodex's upstream account key stays on the home |
| Direct ChatGPT login | `acct1_` from `rateLimits/read` accountId | merged (keyed) | works today |
| API key | none | Unattributed per machine | no account; API limits are not plan windows |

## Decisions
- (lane, 2026-12-07) No telemetry: the merge uses only readings each machine already reports to the client.
- (lane) Fallback (b) in the client: unattributed readings from two or more machines fold into one "Likely the same
  account" card when driver, route kind (custom endpoint or native, never mixed), plan label and every window's id,
  kind, length and reset second match. At least one matching reset must fall off the whole minute (a rolling window
  started by the account's own first request); calendar resets (billing month, midnight) land on whole minutes, are
  shared by many accounts and never count on their own (review round 1, P1). Keyed and email cards never take part; a
  group with two instances on one machine is left alone; the card id is a hash of the signature, so it survives
  machines joining or leaving. False-merge risk: two different accounts whose rolling windows started in the same
  second. The card says "Likely", explains the rule in one line and lists every machine; a reading with a different
  reset second on any window stays separate (fails closed).
- (lane) Option (a), a real upstream account key, needs OpenCodex to expose its existing `uai1_` upstream account key
  (HMAC of the ChatGPT account and user id under the home's admin token) for the account that produced the limits, on
  a data-plane read the child relays. Not built here: a GOAT side without the OpenCodex side would be an unwired stub.
  Proposed for lidge-jun/opencodex as a separate change.
- (lane) Sidebar: a provider is set up when a machine has a reading for it, or has it installed, not signed out and
  not in an error state. Providers set up nowhere share one "Not set up" row that opens Providers; a selected one keeps
  its row. Fleet "No reading yet" no longer lists a CLI that is not installed on that machine.
- (lane) A stale badge reads "No current reading · last read {age} ago" when the reading has a time.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_usage_account_merge | lane usage_account_merge | web Usage page, fake host fleet feeds, e2e | see READY report (2026-12-07) |

## Verification Proofs
- `pnpm exec vitest run --project unit src/usage/ src/v1/seam/goat2/usage/ src/host/` (apps/web) -> 86 files, 503 tests passed.
- `pnpm exec playwright test e2e/usage-fleet.spec.ts` -> 2 passed (light, dark); with the four product files reset to
  cb48c6861d -> 2 failed at the "Likely the same account" card count (0 of 1).
- `pnpm typecheck` (apps/web), `node scripts/check-web-i18n.ts` -> 0 missing keys, `pnpm check:ratchets`: see READY report.
- NOT RUN: e2e/usage.spec.ts (its rail selector uses the macOS title "Usage (⌘U)" and fails on Linux before and after
  this change); full CI; a live 22-machine fleet.

## Open Gaps
1. OpenCodex: expose the upstream account key of the account behind the latest limits to linked children (data
   plane), then key it on the host into `acct1_` (usage_account.rs) so these cards become "keyed".
2. Readings on idle OpenCodex-routed machines stay stale until a Codex turn runs there; the badge now says how old.
3. GOAT 1 shows OpenCodex pool origins, pool-wide blocks and per-account pool status
   (packages/v1/shared/src/usageLimitsBoard.ts:43, :143; apps/web/src/v1/components/usage/UsageLimitsPooled.tsx:327).
   The fleet card has no pool data; it needs the OpenCodex change in gap 1.
