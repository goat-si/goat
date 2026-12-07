## Summary

On a fleet where Codex runs through OpenCodex, the Usage page showed one "Unattributed · No current reading · 1 machine" Codex card per machine (owner: "Codex 11 accounts across 11 machines"), even when several machines share one upstream ChatGPT account. The sidebar also listed every provider nobody had set up (Claude Code, OpenCode, Pi, ...) with nothing behind it.

Root cause, by machine class (observed on an OpenCodex-routed lane VM; no tokens, environments or command lines read):

| Machine class | Host account key | Before |
|---|---|---|
| Codex through OpenCodex (custom endpoint) | none: Codex `account/read` returns no account (auth `unknown`), the endpoint is custom, and turn-time `account/rateLimits/updated` carries no account id, so `usage_account::identity()` returns None | one Unattributed card per machine |
| Direct ChatGPT login | `acct1_` from the `accountId` in `account/rateLimits/read` | merged already (keyed) |
| API key | none | Unattributed per machine |

"No current reading" is the client's 5-minute freshness rule. An OpenCodex-routed machine only gets readings during Codex turns, so an idle machine's reading is always stale, and the badge didn't say so.

What changes (web only, no telemetry, nothing leaves the client):

- **Likely the same account.** Unattributed readings from two or more machines fold into one card marked "Likely the same account" with every machine listed and the freshest reading shown. The rule: same driver, same route kind (custom endpoint or native login, never mixed), same plan label, and every window has the same id, kind, length and reset second. At least one matching reset must fall off the whole minute. Codex's 5-hour and weekly windows reset a fixed time after the account's own first request, so their reset lands on an arbitrary second, while calendar resets (billing month, midnight) land on whole minutes and never count on their own. Keyed and email cards never take part, a group with two instances on one machine is left alone, and the card id is a hash of the reset signature with no identity in it.
  - **False-merge risk:** two different accounts whose rolling windows started in the same second. It fails closed: any window resetting at another second keeps the readings apart, and the card says "Likely" and explains why in one line.
- **Sidebar.** Providers that no machine has set up (no reading anywhere, and nowhere installed, signed in and healthy) collapse into one "Not set up · N" row that opens Providers; its tooltip names them. A provider set up somewhere without a reading keeps its row, a selected provider keeps its row so its filter can be cleared, and counts are unchanged. The fleet "No reading yet" line no longer lists a CLI that isn't installed on that machine.
- **Stale badge.** It now reads "No current reading · last read 49m ago" (on both the fleet card and the single-machine view).
- **Fake host.** `serveFleetProviders(byNode, local)` serves per-machine provider feeds and `remoteSettings` only after it's called, for the new screen test.

The real account key (option a) needs OpenCodex to hand linked children its existing `uai1_` upstream account key for the account behind the latest limits. I'm proposing that separately in lidge-jun/opencodex, and the host side would then key it into `acct1_` in `usage_account.rs`. It isn't built here because a host change with nothing feeding it would be an unwired stub.

Screenshots (fake fleet: 3 machines on one OpenCodex account, 1 more OpenCodex account, 1 direct login, Claude Code/OpenCode/Pi installed nowhere):

| | Before (base cb48c6861d) | After |
|---|---|---|
| Light | ![before light](https://github.com/goat-si/goat/blob/goat2_usage_account_merge_shots/usage-account-merge/before-light.png?raw=true) | ![after light](https://github.com/goat-si/goat/blob/goat2_usage_account_merge_shots/usage-account-merge/after-light.png?raw=true) |
| Dark | ![before dark](https://github.com/goat-si/goat/blob/goat2_usage_account_merge_shots/usage-account-merge/before-dark.png?raw=true) | ![after dark](https://github.com/goat-si/goat/blob/goat2_usage_account_merge_shots/usage-account-merge/after-dark.png?raw=true) |

## Verification

- `pnpm exec playwright test e2e/usage-fleet.spec.ts` (apps/web): 2 passed (light, dark) on dc186d4358. With the four product files reset to cb48c6861d it fails both: "Likely the same account" card count 0, expected 1.
- `pnpm exec vitest run --project unit src/usage/ src/v1/seam/goat2/usage/ src/host/` (apps/web): 86 files, 508 tests passed on dc186d4358 (rebased onto origin/goat2 531f9a548a).
- `pnpm typecheck` (apps/web): passes on dc186d4358. `node scripts/check-web-i18n.ts`: 9 languages, 0 missing keys, 0 problems. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- `pnpm check:ratchets`: only `rust-file-lines-over-1000` 251/250 fails, and it failed the same way on base cb48c6861d; this branch changes no Rust.
- Design lint (`ui-lint.mjs`, static) on the three changed UI files: no findings.
- Local review: Codex gpt-6.1-terra xhigh, two rounds. Round 1 FAIL on one P1 (calendar resets taken as evidence), fixed in d923c62b2e along with its P2/P3s. Round 2 PASS, no P0/P1. Its P2 on id collisions is fixed in dc186d4358. Its other P2 (the off-minute rule is a heuristic for every driver) is the documented bound above.
- NOT RUN: `e2e/usage.spec.ts` (it clicks the macOS title "Usage (⌘U)" and fails on Linux both on base and with this change), full CI, `ci:*` slices, a live 22-machine fleet.

## Checklist

- [x] Scope stays focused and avoids unrelated cleanup.
- [x] Focused regression tests were added or updated for behavior changes.
- [x] Docs or provenance notes were updated when needed (docs/design/devlog/2026-12-07-usage-account-merge.md).
- [x] Security-sensitive changes were explicitly reviewed: no identity enters the inferred card or its id, and no telemetry.
- [ ] Contributor attribution: not applicable.

---
OpenCodex side (proposal for lidge-jun/opencodex, separate PR; not opened from this VM): (1) the home records, per Codex response, the codexUpstreamAccountKey (src/codex/auth-api/account-identity.ts, uai1_ = HMAC-SHA256 under the home admin token of [accountId, userId]) of the pool account that served it; (2) it exposes the key of the account behind the latest x-codex-* quota headers for the caller's link on a least-privilege data-plane GET relayed by the child (alongside /v1/usage and /v1/hub-state in src/link/routes.ts, same admission key), never the email or raw account id; (3) GOAT's codex driver then reads it when probe.auth.endpoint is an OpenCodex child and passes it as the usage account id, and usage_account.rs keys it into acct1_ (allowing the custom-endpoint case only for this proven key). The key is unlinkable outside one OpenCodex home and stable for one upstream account.
