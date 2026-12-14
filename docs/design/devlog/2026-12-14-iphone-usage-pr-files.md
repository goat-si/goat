# iPhone Usage and PR Files

The report showed an unsupported viewed-file RPC in Files, a single paired machine in Remaining with clipped quota text, and a Korean Usage error screen with an English exit. The error screen did not include an exception trace.

## Evidence and decisions

At base `385c147beca4`, `crates/goat2-host-ws/src/ws/feeds_status.rs:486,502` advertised the two commands. The phone policy allowed them at `crates/goat2-host-ws/src/ws/phone_policy.rs:230,414`. The client session at `packages/client-runtime/src/goat2/session.ts:1314` lacked their handlers and status checks. The new adapters translate the existing contracts, preserve account checks and issue one write per path. Environment-local viewed storage is unavailable on this adapter. The hook suppresses only the two unsupported-method messages. Commit-local viewed state remains independent.

At the same base, Metro resolved the re-export in `apps/mobile/src/features/usage/UsageDailyChart.ios.tsx:1` to itself. The iOS-first React test failed on a populated token tab with an undefined element. Removing the shim lets Metro reach the shared chart. This reproduces a render failure on the reported path. Only a device trace could confirm the original exception.

The paired environment filter at `apps/mobile/src/features/usage/UsageRouteScreen.tsx:324` lacked the Pen membership that the phone already receives. Match visible peers by node and relay. Subscribe to the existing fleet quota feed only while Remaining is active. Keep remote readings separate by machine and instance, including offline and missing readings. Route a single-machine ledger to its relay. The host aggregates the All machines ledger within its own fleet. The phone cannot force another machine to refresh its providers. Preserve the existing direct account drill-down and never send remote cards into that account store.

GOAT 1 at `bd37d35b333b` used a separate Swift chart (`apps/mobile/src/features/usage/UsageDailyChart.ios.tsx:1`), fixed masks (`UsageLimitsPooled.tsx:60`) and the existing viewed hook (`apps/mobile/src/features/pull-requests/usePullRequestFilesViewed.ts:15-22`). This change fixes the GOAT 2 adapter and shared chart and retains the hook's optimistic ordering. No new v1 lift.

## Checks

- RED `3b6750aabe` against the base. The runtime selection failed 6 tests, including the exact unsupported-method message and an unadvertised fleet subscription. The mobile selection failed 19 tests including the token tab, Korean and English quota rows, peer visibility and the back action.
- GREEN development runs through `1e045bebb2` and the refinements in `475c2068ee`. Mobile Usage, viewed hook, catalogs, color coverage and fleet session checks passed 103 tests. Client-runtime PR, policy and fleet usage checks passed 59. Focused typechecks passed. The PR records the final head gates.
- NOT RUN: Release Hermes simulator verification and evidence upload belong to the coordinator on the reviewed head. Check both populated Usage tabs, the filter, and PR Files before merge. React DOM tests exercise line limits and layout structure, without measuring iOS text.

## Independent review follow-up

The first Astra review of `62eaa9c687` found two blockers. At `b2f7dbf80f`, `pnpm --filter @goat/mobile test --maxWorkers=6 UsageRouteScreen.test` failed three cases. After dropping a relay, both a Pen peer and a ledger-only machine were sent to a second host. A hidden peer also reappeared in an aggregate report. `pnpm --filter @goat2/client-runtime test --maxWorkers=6 prMethods.reads` sent one request when the caller required a viewer guard the read frame cannot carry.

Retain the chosen relay for each machine selection, require live membership for peers, filter hidden or switched-off report rows and stop the read when its route disappears. Reject account-guarded reads before dispatch. Use compact reset durations even in the last minute. The two focused selections with the scoped hook suite passed 28 mobile and 6 adapter tests after the corrections. Re-run both reviews on the corrected head.
