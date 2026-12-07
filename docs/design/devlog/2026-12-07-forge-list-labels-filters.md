# Forge list labels and filters

## Goal
Carry bounded labels in pull request list rows and apply author and draft filters before pagination.

## Baseline & audit evidence
Baseline `999b1986ac63c8ab3b6ae7eeade42b67607bc2db`. The helper summary mapper omitted listing labels; the web requested them separately. Cursor scope did not include author or draft.

## Active branch
`goat2_forge_gh17_list_labels` at `e48eb5ea21`, pushed. `goat2_forge_gh20_list_filters` is stacked on it.

## Verification proofs
- `node --test apps/forge-helper/test/summary-labels.test.ts`: failed before the mapper change; passed after it.
- `node --test apps/forge-helper/test/list-cursor.test.ts`: the new author/draft cursor test failed before implementation.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`: 6 passed.
- `cargo clippy -p goat2-host-forge --all-targets -- -D warnings`: passed.
- `pnpm --filter @goat2/forge-helper typecheck`: passed.
- `cargo test -p goat2-host-forge`: 373 passed.
- `cargo test -p goat2-host --test forge_wiring`: 66 passed.
- `pnpm -r typecheck` and `pnpm check:ratchets`: passed before the latest schema and demo fixture edits.
- `node --import ./test/support/v1Hooks.ts --test test/v1/github.test.ts` from `apps/forge-helper`: 40 passed, including fake transport label propagation. The new fake transport test was not run before the implementation.
- `pnpm exec vitest run --project browser src/v1/seam/goat2/forge/PullsScreen.browser.test.tsx` from `apps/web`: 1 passed; the new assertions were not run before the implementation.
- Playwright demo screenshot: 1 passed, shows labels in the list and the opened detail.
- Filter cursor regression failed before its change; `node --test apps/forge-helper/test/list-cursor.test.ts` now passes 3 tests. Server rejects cursor reuse under a changed author or draft and rejects invalid logins.
- Fake GitHub transport proves `author:"alice"` and `draft:false` qualifiers. Its initial run after implementation failed because the test expected an unquoted author; the corrected test passed.
- Browser Pulls test passed with author and draft omitted for a host without the capability and propagated to a capable host. The new filter assertions were not run before implementation.
- `cargo clippy -p goat2-host-forge -p goat2-host-ports -p goat2-host-ws --all-targets -- -D warnings` passed.
- `cargo test -p goat2-host --test forge_wiring p1_5_host_status_forge_switch_and_preflight_readiness` passed with capability advertisement.
- The filter screenshot was captured through Playwright in the demo host.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `cargo test -p goat2-host-forge -p goat2-contracts`, and the `c52c_closed_frames` contract test passed on the filter changes. The initial workspace typecheck found a test-only optional property mismatch; it was fixed and the gate passed.
- The targeted host list wiring test passed with both filters reaching the backend.
- A full host wiring run reported 65 passed and one `vcs_live_status_capability_subdir_edits_cli_git_and_auto_fetch_interval` timeout. That test passed when rerun alone, and the full suite then passed all 66 tests.
- `cargo clippy -p goat2-contracts -p goat2-host-forge -p goat2-host-ports -p goat2-host-ws --all-targets -- -D warnings` passed.
- `cargo test -p goat2-host-ports -p goat2-host-ws` passed (95 ports and 245 WebSocket tests).

## Open gaps
NOT RUN: failing-first host and browser assertions; full seam suites.

Reviewer risk: GitHub applies the new search qualifiers; other forge drivers do not yet apply these fields server-side, so their existing client-side filtering still only covers loaded rows.

## Label review follow-up
Azure list labels may have no color. The fake Azure list regression failed with an empty list before the fix and passed with a null color afterwards; helper and host validation preserve null while still rejecting malformed colors. `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` passed 6 tests before the integration merge.

On the integration merge, `cargo test -p goat2-contracts --test generated` found the newly merged `PullRequestActionMcpResult` schema stale because it embeds the changed summary. Regeneration and the required-nullable label schema test passed; the schema rejects malformed colors. `pnpm check:ratchets` reported `rust-file-lines-over-1000` 251 / 250; comparing all changed Rust file line counts to the integration base showed no threshold crossings, and the ratchet configuration was unchanged.

## Peer filter compatibility review follow-up
The local status is not evidence for a peer. The forge port strips author and draft from peer-targeted list requests, and strips them for an unsupported local host. A peer regression failed before the fix, then `pnpm exec vitest run src/v1/seam/goat2/forge/forgePort.test.ts` passed 21 tests, including a supported local request.
