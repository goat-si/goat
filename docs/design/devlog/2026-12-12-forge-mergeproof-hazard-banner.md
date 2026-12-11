# Forge merge hazard banner

## Goal
Show the host's diff hazard findings and distinguish clear, incomplete and unavailable reports.

## Baseline & Audit Evidence
Baseline `907259c81ed82b48ed37a3d7e320ff3aecd95ab2` (2026-12-12). Observed: `apps/web/src/forge/V1PullRequestCode.tsx:44-56` reads and pins diff pages; `apps/web/src/forge/forgePort.ts:642-658` caches them without a proof dimension. `crates/goat2-host-forge/src/forge/merge_proof.rs:93-116` marks pages incomplete for continuation, omitted files, truncation or scan limits. The generated contract records incomplete and truncated findings in `packages/contracts-rs/src/generated/PullRequestMergeProof.ts:6-21`.

## Decisions
Request the existing proof field, preserve the host's incomplete status and separate proof requests in the diff cache. A multi-page report is conservatively incomplete because the host does not distinguish continuation from other scan bounds in its completeness flag.

## Active Branches/SHAs
| Branch | Scope | Tip |
| --- | --- | --- |
| goat2_pr073-forge-mergeproof-banner | web hazard report | RED test `e8ae89e64e6` |

## Verification Proofs
On the baseline plus the test commit: `pnpm --filter @goat2/web exec vitest run --project browser src/forge/PrMergeProofBanner.browser.test.tsx` exited 1: 4 tests failed because the four banner states were absent while the Code surface rendered.
On the working tree: `pnpm --filter @goat2/web exec vitest run --project browser src/forge/Code.browser.test.tsx src/forge/PrMergeProofBanner.browser.test.tsx` exited 0: 2 files, 18 tests passed. `pnpm --filter @goat2/web typecheck` exited 0. `pnpm run check:i18n` exited 0: 9 languages, 0 problems.

NOT RUN: final-head gates, visual evidence and independent review.

## Open Gaps
Verify final head and the real fake-host scene in light and dark; check older peer behavior and diff cache isolation.
