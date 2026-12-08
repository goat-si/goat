# Forge chip reads

## Goal and baseline

Baseline `025fedd378bb5a1d07f8ce21e608b21ce6a609fb`. Thread chips initiated explicit forge refresh on mount and after runs settled; a closed details popover also mounted a hidden chip. Host `thread_pull_request` may contact the forge even without an explicit refresh. Host card projections already carry linked PR summaries and sync events.

## Change

The chip renders card projections and consumes card and PR events; a non-refresh snapshot is retained for clients without a card. The closed popover no longer mounts a background chip. The visible list and detail refresh buttons retain their explicit refresh. No host sync or helper policy was changed. Mobile's foreground checks hook targets the separate checks endpoint.

## Verification

Observed on this branch: counting regression initially failed with `[true, undefined]` for two chips. After the change, two card-backed chips issued zero thread reads across ten simulated minutes and responded to card and PR events. The closed popover browser test issued zero reads. `forgeUi.test.tsx` checks one forced read per explicit list or detail refresh. Focused chip, forge UI, fake-host PR unit and details/Pulls browser suites passed. `pnpm -r typecheck`, `pnpm check:ratchets`, and `python3 scripts/v1-lift.py --check` passed before the final focused test edits; see lane report for subsequent checks.

NOT RUN: Rust gates (no Rust changes); real GitHub point measurements; mobile simulator verification (no mobile changes).

## Round 2: detail watches

The two-chip regression failed before the fix: after 600,000 ms, expected 0 active subscriptions, received 2 (`V1ThreadPrChip.test.tsx`, 1 failed). Gate the watch on the checks popover and use the card event for the closed chip. A connected client awaiting a card does not issue a discovery read. Right-panel tab icons use cached observations instead of initiating detail watches. Detail panels retain live watches.

Rebased on `19c4e67153`. The counting regression observes 0 watches and reads for two closed card-backed chips over 600,000 ms, 1 watch while checks are open, and 0 after Escape; card updates render without reads. Browser coverage checks the same watch lifetime. The closed chip uses the card's checks state even after viewing newer detail. Explicit refresh remains covered by `forgeUi.test.tsx`.

Verification: focused unit suite 84 passed; focused details, Code and PR browser suites 165 passed; `python3 scripts/v1-lift.py --check` passed; `pnpm check:ratchets` passed. See lane report for typecheck result.

NOT RUN: real GitHub point measurements and mobile simulator (no mobile changes).
