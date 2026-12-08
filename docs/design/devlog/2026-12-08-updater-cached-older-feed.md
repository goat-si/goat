# Desktop updater: cached older feed reads as up to date

## Goal
After a person installs a fresh nightly by hand, a manual update check reports "Up to date" while
GitHub Raw still serves the previous `feeds/nightly.json` for its ~5 minute cache window, instead of
"Could not check for updates: Error: Update manifest contains an invalid version.".

## Baseline & Audit Evidence
- Baseline `origin/goat2` 1f57e7bbd9 (2026-12-08).
- Reported (owner, 2026-12-08): installing `0.1.0-nightly.20261208.1` while the CDN served
  `0.1.0-nightly.20261207.5` showed the error above until the cache expired.
- Inferred from code at 1f57e7bbd9: `checkForUpdates()` in
  `apps/desktop/src/updates/ElectronUpdaterAdapter.ts:532-536` threw `updateDiagnostic10` for any verified
  manifest older than the running version when `allowDowngrade` was false. `DesktopUpdates.checkFeed()`
  already maps `update-not-available` to the `up-to-date` state.

## Decisions
- An older verified manifest with `allowDowngrade = false` clears `pendingOffer`, emits
  `update-not-available` and returns `{ updateInfo }`. Every earlier check (envelope signature, expiry,
  channel, semver parse, manifest/artifact version match, URL policy) still runs first and still throws.
- `downloadUpdate()` and `quitAndInstall()` keep their own `cmp <= 0 && !downgradeAuthorized` guards.
- The manifest request passes `cache: "no-store"` (URL unchanged). This only skips a client HTTP cache;
  the GitHub Raw edge cache still decides what the feed returns, which is why the check must tolerate it.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix_updater_cached_feed | updater cached feed fix | adapter + tests + this entry | eeff8a3893 code commit (2026-12-08) |

## Verification Proofs
On eeff8a3893:
- `cd apps/desktop && node --test 'src/updates/**/*.test.ts'` -> 183 tests, 183 pass, 0 fail.
- `cd apps/desktop && pnpm typecheck` -> exit 0.
- `pnpm check:ratchets` -> exit 0. `node scripts/check-discipline.ts` -> 0 findings.
- With only the adapter change reverted, the new regression test and the updated security test fail
  with "Update manifest contains an invalid version." (both pass with the fix).

NOT RUN: packaged-app manual check against the live nightly feed; full CI (`scripts/ci-full.sh`).

## Open Gaps
None known for this fix.
