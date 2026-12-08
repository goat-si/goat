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

## Fake host card projection (PR #4592)

Rebased on `2e2edab9d3`. The demo host kept linked PRs only in its own map, so with chips rendering from cards the demo chip lost links that the real host projects onto the thread card. `link_thread_pull_request` and `unlink_thread_pull_request` in the fake host now set the card's `pullRequests` and send `card_changed`, like the host. The new fake-host test failed first (card changed without `pullRequests`) and passes now. `GitHeader.browser.test.tsx` seeds the linked PR on the `t-billing` card, as the other details tests already do.

Verification on this head: `pnpm -r typecheck`, `pnpm check:ratchets`: pass; `vitest --project unit src/host/fakeHost src/v1/seam/goat2/forge`: 219 passed; `vitest --project browser src/v1/seam/goat2/forge src/v1/seam/goat2/details`: 335 passed after the GitHeader seeding. Full browser project: 10 failures in 7 files under full-suite load; rerun alone, 6 of the 7 files pass, and the remaining `ProvidersMode.drag.browser.test.tsx` failure also fails on unchanged `origin/goat2` `2e2edab9d3`.

## Remote chip tests after the landing (follow-up)

Full CI on `origin/goat2` `6c49e20b8fe3` (`Web & Desktop`, `Test web`) failed 3 tests in `details/remoteVersionControl.test.tsx` and `remote/RemoteSurfaceNotice.test.tsx`. They still expected a `thread_pull_request` poll from the chip and seeded remote cards without `pullRequests`. Not a product regression: the owner host projects linked PRs onto the card it serves (`crates/goat2-host-core/src/core/card_overlay.rs`, `host_publish.rs`), `serve_card` leaves a relayed card (`machine` set) as its owner served it, and the chip reads it through `findThreadCard`. The tests now seed the owner's projection on the remote card, assert the chip renders it with zero `thread_pull_request` frames, and assert the on-demand `pull_request_get` from the checks popover carries `threadId` and `machine`.

Verification: both files failed 3 of 17 before the edit on `6c49e20b8fe3` and pass 17 of 17 after; `vitest --project unit src/v1/seam/goat2/{details,remote,forge}`: 248 passed; `pnpm --filter @goat2/web typecheck` and `pnpm check:ratchets`: pass.

NOT RUN: full `Test web` project locally (CI runs it); browser project (no browser test changed).
