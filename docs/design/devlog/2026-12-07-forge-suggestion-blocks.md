# Forge suggestion blocks

## Goal
Render GitHub review suggestion fences as suggested replacements without write actions.

## Baseline & Audit Evidence
Observed `dea308cda07115228b662e6b3319f64496c2c32a`: review-thread suggestion fences rendered as generic code blocks. The timeline wire review-thread shape has no diff hunk or original content.

## Decisions
Render suggested lines with diff tokens and a localized label in review threads only. This first half does not load file contents; locating original lines from an already-loaded Code tab remains open.

## Active Branches/SHAs
`goat2_forge_gh11_suggestion_blocks` based on `dea308cda07115228b662e6b3319f64496c2c32a`.

## Verification Proofs
The browser regression initially failed with two generic suggestion code blocks. Observed `pnpm exec vitest run --project browser src/v1/seam/goat2/forge/PrSuggestions.browser.test.tsx src/v1/seam/goat2/forge/Timeline.browser.test.tsx`: 6 passed; `pnpm check:ratchets`, `cargo fmt --check`, and web `pnpm exec tsc -p tsconfig.v1.json` passed. The full `pnpm -r typecheck` failed on optional props; those were fixed and the focused TypeScript check passed.
NOT RUN: full workspace typecheck after the fix; demo-host screenshot; known-original-line screen case; helper and Rust tests (no helper or Rust changes).

## Open Gaps
Read already available original lines when possible and render the before side; verify original lines and screenshot in the integrated app.
