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

## Compatibility gate (2026-12-12, coordinator lane)

Inferred from code at `907259c81ed`: `PullRequestDiffArgs` is `deny_unknown_fields`
(`crates/goat2-contracts/src/forge_pr.rs:464`) and `mergeProof` arrived in #5189 (2026-12-11). A host older than that
decodes the diff frame with closed fields and refuses the whole read, so always sending `mergeProof: true` would break
the diff itself on such hosts, including another machine's older host reached through this one.

Decision: the host advertises `pull_request_diff_merge_proof` in `pullRequestMethods`
(`crates/goat2-host-ws/src/ws/feeds_status.rs`), and the forge port forwards `mergeProof` only when this machine's
host advertises it and the diff is not on another machine (`apps/web/src/forge/forgePort.ts`, `getPullRequestDiff`).
Otherwise the field is dropped and the banner shows its unavailable state. Another machine's diff gets the report once
peers advertise per-machine forge capabilities (follow-up).

Proof: `forgePort.test.ts` "asks for the merge hazard report only from a local host that advertises it" fails before
the gate (`mergeProof` sent without the capability) and passes after; `forge_wiring.rs`
`p1_5_host_status_forge_switch_and_preflight_readiness` asserts the advertised name.

Gate note: `pnpm --filter @goat2/web test -- <names>` passes the names after `--` to Vitest and runs the whole web
unit suite; the focused commands are `pnpm --filter @goat2/web exec vitest run --project unit src/forge/forgePort.test.ts`
and `pnpm --filter @goat2/web exec vitest run --project browser src/forge/PrMergeProofBanner.browser.test.tsx
src/forge/Code.browser.test.tsx`. `src/composer/V1ThreadComposer.test.tsx` "places voice immediately before send"
(2 tests) also fails on origin/goat2 without this branch.

## Review round 1 (2026-12-12)

Independent review (Codex gpt-6.1-terra, high) of `c9c6e102269`: BLOCK on one P1, fixed before the pull request.

- P1: after a refresh or a new version the Code tab keeps the previous pages until the new read lands, so the banner
  kept saying "No hazards found" while the pull request might already have moved to a hazardous head. The Code tab now
  records which read produced its pages (version, refresh, retry, commit, generation); while a newer first-page read is
  in flight the banner says it is checking instead of repeating the old verdict. Loading further pages of the same read
  does not count. Proof: `PrMergeProofBanner.browser.test.tsx` "does not keep the previous verdict while a refreshed read
  is pending" fails before the fix and passes after.
- P2 fixed: the expanded findings list is bounded (`max-h-40`, scrolls) so it cannot push the diff out of the pane.
- P2 follow-up: `merge_proof.rs` sets `complete: false` whenever a page has a next cursor, so a fully loaded clean
  multi-page diff still reads as incomplete. Telling pagination apart from a truncated scan needs more host metadata;
  until then the banner stays conservative ("Hazard report incomplete").
