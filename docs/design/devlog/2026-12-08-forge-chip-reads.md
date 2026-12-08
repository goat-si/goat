# Forge chip reads

## Goal and baseline

Baseline `025fedd378bb5a1d07f8ce21e608b21ce6a609fb`. Thread chips initiated explicit forge refresh on mount and after runs settled; a closed details popover also mounted a hidden chip. Host `thread_pull_request` may contact the forge even without an explicit refresh. Host card projections already carry linked PR summaries and sync events.

## Change

The chip renders card projections and consumes card and PR events; a non-refresh snapshot is retained for clients without a card. The closed popover no longer mounts a background chip. The visible list and detail refresh buttons retain their explicit refresh. No host sync or helper policy was changed. Mobile's foreground checks hook targets the separate checks endpoint.

## Verification

Observed on this branch: counting regression initially failed with `[true, undefined]` for two chips. After the change, two card-backed chips issued zero thread reads across ten simulated minutes and responded to card and PR events. The closed popover browser test issued zero reads. `forgeUi.test.tsx` checks one forced read per explicit list or detail refresh. Focused chip, forge UI, fake-host PR unit and details/Pulls browser suites passed. `pnpm -r typecheck`, `pnpm check:ratchets`, and `python3 scripts/v1-lift.py --check` passed before the final focused test edits; see lane report for subsequent checks.

NOT RUN: Rust gates (no Rust changes); real GitHub point measurements; mobile simulator verification (no mobile changes).
