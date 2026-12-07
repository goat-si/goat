# GitHub review dismissal

## Goal
Let repository writers dismiss a submitted approval or request for changes from the timeline with a required reason.

## Baseline and decisions
Stacked on `0ac432a79b` (comment deletion), itself based on `dea308cda07115228b662e6b3319f64496c2c32a`. Dismissal is a new appended PR action with optional, closed wire fields. GitHub capability and fresh writer permissions gate admission. The helper reuses the v1 PR subject check, verifies the review state and PR again, and sends one pinned GraphQL mutation. Reasons contain 1–1024 UTF-16 code units and must not be whitespace only.

## Verification
The helper request test failed first because `dismiss-review` was unsupported; the host handler test failed first with invalid input; the browser test failed first because the dismissal control did not exist. The new helper tests cover scope, state, reason limits, and no replay on a lost response; the fake HTTP GraphQL transport test covers the dismissal mutation. The browser verifies that confirmation stays disabled until a reason is entered.

Observed: `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` passed 6 tests; `cargo clippy -p goat2-host-forge -p goat2-contracts --all-targets -- -D warnings`, `cargo fmt --check`, `pnpm -r typecheck`, and `pnpm check:ratchets` passed. The touched helper tests passed 19 tests plus one fake transport test; the browser suite passed 12 tests, including exact dispatch assertions for both comment types. Demo Playwright screenshot `gh10-dismiss-review.png` was captured with ResizeObserver warnings in the browser log. The dev target has zero `.dSYM` bundles.

`cargo test -p goat2-host-forge -p goat2-contracts` passed, including 323 host-forge tests and the contracts suites.

## Comment-delete review fix merge
Merged `b3b38e4f06` from the comment-delete branch. The combined fake transport test validates
all six emitted GraphQL documents, including review scope and dismissal, against the checked-in
GitHub schema. The combined helper tests passed (19 plus the schema and transport test).

## Integration base update
Merged comment-delete tip `66cdf44bc586078f59d83e098309874ed69b69bb`, which includes
`origin/goat2` at `b2456a140dbf795bd76be19c178782620aff1e30`. The dismissal strings now live
in the split language catalogs, and demo capabilities retain deletion, dismissal and viewed-file
support together. The v1 timeline adaptation hash was updated for the combined UI.
The comment-delete tip `5c433959f054ba5765b14da866dbd90a6318dc98`, updated with the fetched
integration snapshot `a0578f259286a0fbae35e77e1156ae8d457e6805`, was then merged here
without rebasing.
The next fetched integration tip `999b1986ac63c8ab3b6ae7eeade42b67607bc2db` was merged
into comment-delete tip `4098049a1a3fe406d6980ddcb2b46f2577922f33`, then merged here;
the added changes affect the shared client and mobile, not the contracts generator.

No external code was copied, so no provenance row was added.

NOT RUN: a mutation against a live GitHub repository; independent review (the lead handles review).
