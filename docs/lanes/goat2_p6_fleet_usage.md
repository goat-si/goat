# goat2_p6_fleet_usage: provider limits from every machine, one row per account

Owner request 2026-12-05. Lane thread on cc-04, worktree `goat2_p6_fleet_usage`. Base: origin/goat2 2dc26716a.
GOAT 1 reference: v1 `916b5ccc1b` (~/Developer/goat). PRD: goat2-design `prd-src/part6/usage.md` (origin/main, revised
draft 2026-11-30: "Settings > Providers live limits" and the Usage page share one host contract; the Usage page adds
machine and account axes).

**Target.** Settings > Providers and the Usage page show every provider's limit windows (used %, resets at) from every
machine on the Pen mesh. One provider account used on several machines is one row, with those machines listed under
it. Two accounts of one provider are two rows. A reading whose account is unknown is never merged.

## 1. GOAT 1: how it merged, and why it flip-flopped

GOAT 1 merged on the client, from each environment's full provider list (`ServerProvider.auth.email`,
`auth.workspaceId`, `usageLimits.credentialFingerprint`).

| Surface | Identity it merged by | v1 file:line |
|---|---|---|
| Usage > Limits (web + mobile) | `driver:email`, else `driver:credential:<fingerprint>`; then `:workspaceId`; a report without a workspace takes the workspace when exactly one is known for that email, and gets **no key** when two are known | `packages/shared/src/usageAccounts.ts:3-45`, used by `usageLimits.ts:168-366` |
| Fleet quota chips | `[driver, credentialFingerprint]`, else `[host row, instanceId]` | `apps/web/src/components/fleet/fleetTelemetry.ts:752-770` |
| Hub / proxy accounts | `source.id:account.id`, then environment-scoped, then a shared public endpoint | `usageLimits.ts:316-318`, commits below |
| OpenCodex pools | one entry per `homeId`, newest snapshot wins | `fleetQuota.ts:86-120` (#704) |

Within a merged account the whole reading with the newest `checkedAt` won (`usageLimits.ts:205-218`), and machines
were listed as `environments` (`:211-217`).

Merge/split bugs in its history and their cause:

| Commit | What people saw | Cause |
|---|---|---|
| `780b62dd26` #10700 (2026-10-20) | one subscription shown twice | native accounts were listed per instance, never keyed |
| `c74804f990` #704 (2026-10-22) | Fleet repeated device readings for one OpenCodex Home "as separate subscriptions" and could show the wrong sign-in | Fleet keyed per host, Usage per account |
| `0caf9aa61a` #2025, `9933d1d9d7` #2145 (10-28/29) | pool totals counted as an account; an older Home snapshot hid an account | membership decided by whichever snapshot was read |
| `cd744af6ad` (11-19) | two machines' different proxy hubs merged into one row | key was the hub's local name (`source.id`), same string on both machines; fix split them per environment |
| `396670562e` (11-19, same day) | the split now broke one shared hub into rows per machine; email-less accounts "collapse" | re-merged when the hub endpoint is public or tailnet; key now depended on network classification |
| `6f07ecf15a` (11-19) | test renamed to "environment separation for unverified hub accounts" | the rule changed meaning a third time |

Root causes, in one line each:

1. **Three surfaces, three identity rules** (Usage by email, Fleet by credential fingerprint, hubs by source name).
   A re-login changes the fingerprint but not the email, so Fleet split what Usage merged.
2. **The key of one report depended on the other reports.** `accountKeyResolver` returns `email:ws` when one
   workspace is known and `null` when a second appears, so a machine coming online re-keyed (split) rows on other
   machines, and going offline merged them again.
3. **Keys from local names and network guesses** (hub file name, `source.id`, private vs public host), which differ
   or coincide by accident across machines.

## 2. GOAT 2 today (2dc26716a)

- Each host keeps the latest rate limits per provider instance (`goat2-host-engines/src/providers/mod.rs:2117-2300`)
  and serves them on `ServerProviderEntry.usage` as `ProviderWireUsage` (account id stripped,
  `goat2-contracts/src/usage.rs:308-345`; `latest_usage_in` at `providers/mod.rs:2657`), with `status`
  `stale` (the reporting session ended) or `unavailable` (last read failed).
- Account material on the host: `probe.auth.email` (Codex `account/read`, `engine-codex/src/probe.rs:1100`;
  Claude `auth status` / `initialize`, `engine-claude/src/probe.rs:408,988`), `ProviderUsageSnapshot.account_id`
  (Codex `account/rateLimits/read`, `engine-codex/src/usage.rs:259,348`). Grok and Antigravity send neither today.
  `probe.auth.workspace_id` exists but no driver fills it.
- Every machine's `PeerHostStatus` (`goat2-host-peer/src/peer.rs:315`) already carries
  `providers[].usage` (`PeerProviderSummary`, `:200-211`). The viewing host refreshes it every 15 s for unlinked
  machines (`pen_links.rs:72, 3940-4005`) and for linked machines with UI interest (`:67, 3922-3937`), and keeps it
  in `Member.last_status` (`:1170, 2643`). So every machine's usage is already on the viewing host, with no new poll.
- UIs see only the local machine: Usage page `V1UsageScreen` -> `buildQuotaView(entries)`
  (`packages/usage-model/src/limits.ts:212`), Settings > Providers `UsageSection` (`apps/web/src/providers/ProviderDetail.tsx:435`).
- GOAT 1 had no rail limits summary (the rail Usage icon only opens the page in both), so none is added here.

## 3. Identity rule (fixed for this lane; changing it needs a new key version)

1. **Owner computes, others compare.** The host that runs the provider computes `accountKey` from its own data and
   nothing else. A UI or another host never derives, guesses or rewrites a key, and merges only on byte-equal keys.
   No key depends on which other machines are visible, so a machine joining or leaving never re-keys another row.
2. **Material.** `driver`, the signed-in email (trimmed, lowercased) and an account scope: the account id the driver
   reported with the limits (`ProviderUsageSnapshot.account_id`, Codex ChatGPT account; blank ids ignored) or else
   `probe.auth.workspace_id` (Claude `orgId`). Both are sticky per instance within one usage epoch (the host already
   forgets an instance's usage when its account may change): the newest non-blank account id stays while readings
   lack one, and the workspace of the first probe that named the email holds until the epoch ends or another email
   signs in, so a probe that omits or adds the organization never re-keys the row (review r1 P1).
   A probe that names another email than the recorded one is an account change made outside GOAT (a CLI sign-in):
   the host starts a new usage epoch at once, dropping the previous account's readings and account id (and late
   reports from its sessions), and keys only the new login's own readings with the new email (review r2 P1).
3. **Key.** `acct1_` + the first 32 hex digits of SHA-256 over `goat2.usage-account.v1\0<driver>\0<email>\0<scope>`.
   Never the email, account id or a token. A future rule change uses `acct2_`; keys of different versions never merge.
   Privacy: the hash is unsalted, so someone who holds a key and guesses the email and scope can confirm the guess.
   The key travels only to the owner's own machines and phones (providers frame, mesh status, fleet_usage); a salt
   would have to be one secret every machine of the owner shares, or keys would split. The owner brief asked for a
   hashed login email. Coordinator decision (2026-12-05, mbp-hub thr_bade9072): keep the unsalted `acct1_` key while
   it only travels between the owner's own machines (which hold the login emails anyway).
   **Follow-up before a key ever leaves the mesh** (goat-cloud sync, telemetry, sharing with another person): switch
   to `acct2_` = HMAC-SHA256 with a per-mesh owner secret, with a migration that maps `acct1_` keys to `acct2_` so
   merged rows and totals do not split.
4. **No key when identity is unknown**: no email, not authenticated, or a custom endpoint (the limits are not the
   login's own). The UI then shows that reading as its own row, "Account unknown", under the machine's name, and never
   merges it with anything (GOAT 1 also fell back to a per-environment row).
5. **Label.** `accountLabel` is the masked email, first letter of the local part + "•••" + "@domain"
   (`b•••@example.com`, the mask Settings > Providers already uses, `apps/web/src/providers/view.ts` `maskEmail`);
   computed on the owner. The raw email never leaves its machine on these fields.
6. **One rule on every surface.** Settings > Providers, the Usage page and the phone all use the same pure merge
   (`@goat2/usage-model` `fleetLimits.ts`).

Per driver today: Codex (email + ChatGPT account id) and Claude (email; org id when the CLI reports `orgId`) get keys.
Grok, Antigravity and others stay "Account unknown" per machine until their drivers report an email; that is the
safe direction (a missed merge, never a wrong one).

**Feed churn.** A machine is resent only when its readings, name or state change; `lastSeenAt` alone moves on
every 15 s status read and sends nothing (review r1 P1).

**Merge.** Rows group by provider driver, then by `accountKey`. Per window id the freshest reading wins
(`observedAt`, else `checkedAt`), and the row shows its age and the machine it came from. A reading older than
5 minutes (v1 `QUOTA_MAX_AGE_MS`, `packages/shared/src/quotaVerdict.ts:18`), or marked `stale` by its host, is
shown greyed with its age; it never disappears. Every machine that reports the account is listed under the row,
each with its own reading age.

## 4. Transport (100 machines, no new polling)

- Contract (additive): `ProviderWireUsage.accountKey` / `accountLabel`; `subscribe_fleet_usage` ->
  `fleet_usage` (whole, on subscribe) then `fleet_usage_delta` (changed machines and removed ids only), the same
  shape as `fleet_summary` / `fleet_delta`; `host_status.fleetUsage` says the host serves it.
- Host: projects `Member.last_status.providers[].usage` plus this machine's providers; recomputed when host status
  wakes, sent only when a machine's usage changed (not on CPU samples), paced by the connection's push policy.
- 100-machine budget: a whole frame is about 2 KB per machine (3 providers x 3 windows); a delta carries only the
  machines whose usage changed.

## 5. Slices

| slice | what | lands |
|---|---|---|
| S1 contracts + host | fields, identity function, host fill, fleet usage feed + capability, tests (identity, host handler, 100-machine diff) | Desk A, full review (contracts + account identity) |
| S2 web | `fleetLimits.ts` merge (red-first: same account one row, two accounts two rows, unknown no merge, stale, 100 machines perf), client feed, Usage page + Settings > Providers | lane-merge.sh after a light check |

## NOT RUN

Filled in as slices land.
