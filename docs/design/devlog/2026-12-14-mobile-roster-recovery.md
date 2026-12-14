# Mobile member roster recovery

Baseline `935f1d0038f5c17cb8d3066a2b06db21697bd0b2`, after TestFlight `f9f9aaaad904`.
Paths below are relative to `apps/mobile/src` unless otherwise marked. The screenshot shows a main preview and eight online machines. It does not establish which transition occurred on the phone.

## Audit

- `features/workspace/BotsTabScreen.tsx:429-460,507,711` derives the preview from a readable saved Home thread independently of the directory. An offline Home and eight other online machines suppress the fleet-wide warning. `features/goat-bot/goatBotHomeMode.ts:100-119,161-169` retains a saved legacy Home even without config. Claims take priority when supported. No automatic switch to an online peer.
- `packages/client-runtime/src/state/channels.ts:174-186` uses two list keys. `packages/client-runtime/src/state/runtime.ts:595,637-665,712-725` follows session changes with five-minute idle retention. `packages/goat2-client/runtime/state/runtimeRevalidation.ts:4-11,24-44` revalidates stale direct mounts, including failures without a prior success. Two seconds is a freshness threshold. A mounted failure has no retry timer. `state/query.ts:39-47` can return a previous success, but a new key or an evicted query may have none.
- `features/goat-bot/useKeptPerComputer.ts:268-272` and `features/goat-bot/useMobileBotRoster.ts:76-97` together drop both candidates on that failure. `useMobileBotPreview.ts:33-40` shares the read. The panel's retry at `MobileBotRosterPanel.tsx:372-380` is below the offline branch at 317. Member resolution uses full profiles in `useMobileBotRoster.ts:144-163`. Chat must never infer a session from a summary. GOAT 1 at `916b5ccc1b2:apps/mobile/src/features/goat-bot/useMobileBotRoster.ts:60-66` exposed retry beside errors.
- `features/goat-bot/useOfflineBotSummary.ts:75-88,118-125` rejects the held projection for a newly allocated catalog entry or a connected session awaiting its route. `useKeptPerComputer.ts:195-211` correctly resets full answers on a different pairing. A reset also blocks the new route's own display cache until settlement.
- `features/goat-bot/keptPerComputerStore.ts:136-157` consumes the answer before asynchronous authorization. `features/cloud/cloudAccountService.ts:130-139` saves the account before activating it. `features/goat-bot/keptSummaryPersistence.ts:337-353` can return no scopes between those events or before a prepared route arrives.
- `features/connection/MobileAccountSignInCard.tsx:135-148` passes the account phone key. `connection/penPairing.ts:620-638` uses the host identity and `connection/penMachines.ts:171-215` writes the indexed record before registration. `features/goat-bot/keptSummaryPersistence.ts:90-119` binds both peers, pairing time and key. Direct addresses and labels do not change this scope. A missing record, index entry, key or matching identity remains a refusal to restore.

## Changes and evidence

- RED at `48e3b5236b2a250d10439d32311ea287a957e778`. Eleven initial failures across the roster and 8/10 screen plus a separate real SQLite/secure-record test showing an empty commit before the Pen name returned. Follow-up failures covered a replacement route going unprepared, the read-only panel losing its retry button, an ambiguous deferred write, route-switch recovery and Home waiting for config.
- `features/goat-bot/keptAnswerWrites.ts` coalesces per registry and read, supersedes older work and listens only until completion, replacement, expiry or teardown. An unprepared listing with multiple possible routes requires another read. No schema change. A different credential gets only its own projection, never the previous route's full profiles.
- `useMobileBotRoster.ts` and `useOfflineBotSummary.ts` separate actionable profiles from projected names and avatars. One foreground retry per failure episode, manual retry in both roster surfaces and the existing Machines action for disconnected Home. A successful empty listing wins.
- Focused verification with `pnpm --filter @goat/mobile test useMobileBotRoster.hydration.test.tsx keptSummaryPersistence.test.tsx BotsTabScreen.test.tsx useKeptPerComputer.test.tsx MobileBotRoster.refusal.test.tsx useMobileBotRoster.test.tsx cloudAccountService.test.tsx MobileBotRoster.test.tsx` passed 161/161. Mobile typecheck, oxlint and i18n passed. React Compiler reported zero bailouts in ten changed production files. First full mobile run before the last edge cases passed 10,358 tests with one skipped. Final-head checks and both reviews belong to the PR evidence.
- NOT RUN: iOS Simulator, physical-device confirmation and device frame timing. The coordinator owns the paired Release Hermes run. No shared runtime files changed.

## Credential provenance and recovery review

At `8541a05315f7a1aff57660c2c2ba63e1b3b67c8a` the first review identified that a bearer re-pair can reuse a route ID. The new same-URL tests failed with an old listing in the new scope, and a follow-up test exposed the held names while preparation was absent. An unprepared answer now requires a new read even for a single route. No unbound full profile goes into memory. Catalog re-registration rechecks bearer authority. A pending write with a known fingerprint still retries when account hydration finishes.

A failed refresh carrying a previous success now yields only display rows. A new transport failure after restart offers retry while keeping prior profiles fenced. Both failed before the repair. The same focused command passed 165/165 and mobile typecheck passed.

## Warm registration replacement

At `04855951f70c6c818ecd25451ca66e713e5d5e33` the unprepared write and previous-success failures were closed. Re-registering after a previously bound success could still expose the warm profile while the route was settling. Mounted and unmounted reproductions both failed. A third test caught the old prepared route still pointing to its own disk rows. The app-wide catalog follower now fences both reads on a registration change, including before a new fingerprint is ready. Pen metadata with unchanged peers is continuous.

Three screen assertions reproduced a missing refusal explanation or a failed member tap opening a loading screen. Both roster surfaces now explain refusal without offering query retry, and tapping a projected row during a list failure leaves recovery on Home. Focused suite 171/171, mobile typecheck and changed-file compiler audit passed.
