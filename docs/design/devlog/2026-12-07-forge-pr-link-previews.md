# Forge PR link previews

## Goal
Show linked comment, review and commit subjects in chat hover cards using the existing timeline read.

## Baseline & Audit Evidence
Observed baseline `dea308cda07115228b662e6b3319f64496c2c32a`: the seam card used the PR summary for every URL. GOAT 1 subject matching is at `apps/web/src/components/pullRequest/pullRequestLinkSubject.ts` @ `98ff572b9c2c2a4b1d2f8aeb7a7536cae7132c84`.

## Decisions
Use the existing scoped timeline port and retain the summary on missing subjects or read failure.

## Active Branches/SHAs
`goat2_forge_gh19_pr_link_previews` based on `dea308cda07115228b662e6b3319f64496c2c32a`.

## Verification Proofs
Observed: initial browser regression failed on missing parser; after implementation `pnpm exec vitest run --project browser src/v1/seam/goat2/forge/PrLinkSubjects.browser.test.tsx` passed 7 tests. `pnpm -r typecheck` and `pnpm check:ratchets` passed before the final scope-key adjustment.
NOT RUN: Playwright demo screenshot, cargo fmt on final code (web-only slice), helper and Rust tests (no helper or Rust changes).

## Open Gaps
Verify screenshot in the integrated app; review scope routing for remote hosts.
