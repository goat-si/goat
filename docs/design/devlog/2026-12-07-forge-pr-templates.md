# PR template selection

## Goal
Offer committed PR templates from the selected base tree when creating a pull request.

## Work in progress
The branch factors GitHub template discovery into a bounded list of committed regular blobs,
preserving automatic template selection. The create dialog has a capability-gated picker, and
passes the selected path for generated content or the seeded body for manual content. The host
endpoint, wire capability and actual generated-content integration remain to be implemented;
the picker is exercised with a mock port and is not yet available against a live host. The choices
test has not yet been run failing-first.

## Verification
`pnpm exec vitest run --project browser src/v1/seam/goat2/forge/PrTemplatePicker.browser.test.tsx`
passed three tests with a mock forge port. The first run failed because the test used the wrong
accessible label; it did not establish a failing-first product regression.
`pnpm --filter @goat2/web typecheck` passed for the picker worktree.

NOT RUN: Cargo tests and checks; the machine's load exceeded the lane's limit of 16 during the
work. NOT RUN: helper, host handler, live-host tests, screenshot, ratchets and clippy.
