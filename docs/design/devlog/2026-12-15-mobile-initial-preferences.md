# Batch the initial iOS preference reads

## Goal and result

The workspace and the appearance provider can request the same preferences before the first
read finishes. On `goat2_native1215_prefs`, the mounted iOS fixture now makes one SQLite
SELECT and two secure-storage reads, down from two SELECTs and four secure-storage reads.
These counts come from synthetic storage with the production callers. Device launch time is
unmeasured.

The branch started from `71cc3f750064bcaf2f3d99907f8ab97d0ff0b0b5` (#6082). Implementation
and tests are at `d9994d2eca62454b16d342f56154062a83e51dd8`. The only production edit is
`apps/mobile/src/persistence/mobile-preferences.ts`.

## Why two callers reached storage

Source inspection at the base, with paths relative to `apps/mobile/src` where indicated.

- `App.tsx:106` starts iOS workspace hydration through
  `features/workspace/workspace-selection-store.ts:39,72-82` and
  `persistence/imperative.ts:21-30`. `AppProviders.tsx:12-18` mounts
  `features/settings/appearance/AppearancePreferencesProvider.tsx:103-108`, which reads
  `state/preferences.ts:25-36,132-135`. Both use `lib/runtime.ts:32-54` and
  `persistence/layer.ts:10-18`. `lib/protectedData.ts:12-35` still controls initialization.
- `persistence/mobile-preferences.ts:585-588,675-684` serialized the two calls. Within
  each call the database and fallback reads already ran concurrently. For a missing fallback,
  `packages/goat2-client/runtime/storageMigration.ts:114-127` checks the legacy alias from
  `packages/contracts/src/legacyT3Names.ts:252-256`, accounting for the second secure read.
- Observed before editing via an in-memory Vitest probe. A mounted iOS provider with
  an asynchronous SQLite fixture requested its load while the workspace SELECT was pending.
  The same happened behind the protected-data gate. The Android control made one round because
  workspace restoration is iOS-only. An unmounted server render did not establish overlap.
- GOAT 1 at `bd37d35b333b06b79ef3de8c69716730300e1510` also serialized each load in
  `apps/mobile/src/persistence/mobile-preferences.ts:648-656`. Keep the same semaphore
  and independent write reads.

## Decision and review

The architecture check and independent Neon plan audit found no blocking issues. Applied the
audit's strict eligibility, cancellation and saved-view checks. At `d9994d2eca`,
`apps/mobile/src/persistence/mobile-preferences.ts:656-723` admits only callers already
overlapping the first load on a given store. Only a clean DB payload or confirmed empty store
can be shared. Recovery, malformed input, partial failures and interruption leave queued
readers to try independently. Each consumer parses its own value. The store drops the group
on settlement. A writer invalidates sharing before it queues, including savePatch. Removing
the batching logic requires no data migration. Independent Terra code review passed on that
commit with no findings.

## Verification

- Observed RED before the production edit. The new
  `apps/mobile/src/persistence/mobile-preferences.startup.test.ts:101-128` failed its
  three-read assertion with six reads. After the change the same mounted provider and workspace
  test passed, with no storage reads before unlock and correct outputs for both consumers.
  A separate already-active in-memory run also observed one SELECT and two secure reads.
- The two preference files passed 33 tests. Coverage includes independent stores, nested
  values, later reads, interrupted leaders and waiters, both writer paths, Keychain and DB
  failures, stale fallback cleanup, migration and saved-view recovery. The cleanup check
  verifies the deletion marker and the public null result.
- Observed at `d9994d2eca` with the command below. All 2,314 tests in 27 files passed, zero
  skipped. Expo emitted three missing source-map warnings.
- `pnpm --filter @goat/mobile typecheck`, `pnpm lint:oxlint`,
  `git diff --check 71cc3f75006 HEAD` and `node scripts/check-discipline.ts 71cc3f75006 HEAD`
  exited 0. `pnpm check:ratchets` exited 0 after scanning 12,031 source files.

```sh
pnpm --filter @goat/mobile test --maxWorkers=4 --no-fsModuleCache src/persistence/ \
  src/state/preferences.test.ts src/lib/storage.test.ts src/lib/protectedData.test.ts \
  src/features/workspace/workspace-selection-store.test.ts \
  src/features/settings/appearance/hostThemeCache.test.tsx \
  src/features/goat-bot/useMobileBotRoster.test.tsx src/connection/runtime.boot.test.ts \
  src/startupModuleGraph.test.ts src/hermesRuntimeSafety.test.ts src/dependency-graph.test.ts \
  src/reactCompilerCoverage.test.ts src/freezeGuard.test.ts
```

NOT RUN: Full mobile suite, Release Hermes simulator proof, device launch timing, and
`ci:mobile`. The parent owns device checks, PR and delivery.
