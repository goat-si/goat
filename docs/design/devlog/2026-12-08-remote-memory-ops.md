# Remote memory operation routing

## Goal and baseline

On baseline `7bbf08d4b37a517ae3dc32bd0071ad5769103257`, the web remote operation structural test failed because `memory_search` could carry a machine but was classified local. The other machine-scoped thread frames passed that structural comparison. The client capability maps also omitted `remoteArtifacts` in web and `remoteArtifacts`, `remoteMemory`, and `remoteWorktreeScripts` in the v1 wire.

## Decision

Route thread-scoped memory search to its owner behind `remoteMemory`, and propagate the three existing host status flags through the relevant client maps. Older hosts continue to refuse these operations.

## Verification

- Baseline: `cd apps/web && pnpm exec vitest run --project unit src/host/remoteThreadOps.test.ts` failed as expected: 1 failed, 20 passed; `memory_search` missing from owner operations.
- Changed code: `cd apps/web && pnpm exec vitest run --project unit src/host/remoteThreadOps.test.ts src/host/` passed 78 files, 496 tests.
- Changed code: `cd packages/v1/client-runtime && pnpm exec vp test run src/goat2/commandMethod.test.ts` passed 42 tests, including new capability cases.
- `pnpm --filter @goat2/contracts-rs typecheck` passed.
- `git diff --check` and `node scripts/check-discipline.ts` passed.
- NOT RUN: full CI; coordinator runs it on the integration tip.
- `pnpm --filter @goat2/web typecheck` passed.
- `pnpm check:ratchets` passed.
