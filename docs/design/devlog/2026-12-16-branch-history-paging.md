# Paging after conversation rewind

## Baseline and plan

On `b343ff5ebbb01101fcb722472f366b938e7c9f6a` including #6132 (`9d674ddbfc`), the four web files below reproduced 6 failures and 72 passes. Trace the page through both consumers, keep stale replies inert, and verify the rendering fixtures against the production providers and lazy chunks.

## Findings and changes

- The store counts skipped tags toward the raw page boundary (`crates/goat2-thread-store/src/store/read.rs:573-588`). A final page can start with a readable seq above 1. Both clients mistook this for more prefix history. The new client test observed a second request before 3 instead of 20. The runtime also exposed more history after exhaustion.
- At `45ab9d2944`, `packages/goat2-client/src/threadSync.ts:427` records the exhausted prefix before local eviction. Independent internal gaps remain pageable. The follow-up empty page of skipped tags previously raised a progress error in both clients. Compare its cursor to the oldest retained seq to recognize an internal read, even when seq 1 is unavailable. The linear stuck-page guard stays in place.
- The only production caller supplies activity in `apps/web/src/components/chat/MessagesTimeline.tsx:1485` as in GOAT 1 at `916b5ccc1b2`, same path line 1322. Supply it to the isolated PR-watch fixture. Match the status flag from `crates/goat2-host-ws/src/ws/feeds_status.rs:470` and preload the two deferred rollback controls. Keep the original store, Turn 41, Turn 0 and refusal assertions.

## Observed on 45ab9d2944

- Web Vitest with `store.test.ts`, `c52c.test.ts`, `PrWatchEventRow.test.tsx` and `checkpointRollback.guards.test.tsx` passed 78/78. The neighboring host, PR-watch, fork and rollback run passed 607/607 across 96 files. Chromium BranchSwitcher passed 6/6.
- `pnpm --filter @goat2/client test` passed 2,494/2,494 and `pnpm --filter @goat2/client-runtime test` passed 5,022/5,022.
- `pnpm --filter @goat2/web build && node apps/web/scripts/check-entry-bundle.mjs` passed with gzip sizes of 1,426,473 B for entry and 2,959,200 B for threads with a terminal drawer.
- `pnpm -r typecheck`, `pnpm lint:oxlint`, `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD` and `git diff --check origin/goat2 HEAD` exited 0.
- NOT RUN: release CI and full web E2E. This pre-release fix uses targeted web coverage and both shared suites.
