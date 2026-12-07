# Forge token diagnostics (GH-36)

Status: **in progress; not integrated**. Base: `26654285833b77a1ef9c7094b3bed32c1590e765` (`origin/goat2` fetched before branching). Reference: Orca `1ff2ea4ccf43f98b46b00b5da7a50f66c0c9da1e`, `src/main/github/accounts/auth-diagnose.ts:5-132`.

The existing GitHub status uses the pinned credential to verify the viewer; a separate authenticated REST `user` read can expose `X-OAuth-Scopes`. Private helper validation and `crates/goat2-host-forge/src/forge/protocol.rs` both use closed objects, so both must explicitly validate a bounded diagnostic before it can enter the public contract. Avoid treating an absent or malformed scope list as missing access, and do not classify unknown token formats as classic merely from the header.

A preliminary pure parser and test are present in `apps/forge-helper/src/drivers/github-token-diagnostics.ts` and `apps/forge-helper/test/github-token-diagnostics.test.ts`; these are not connected to the status probe and do not complete GH-36. The test initially failed because the module did not exist; after adding it, `node --test apps/forge-helper/test/github-token-diagnostics.test.ts` passed (1 test). This does not establish the requested fake-transport behavior.

`pnpm install --frozen-lockfile` passed after `scripts/disk-preflight.sh` passed (271 GB free); one-minute load was 7.33.

NOT RUN: fake-transport tests, host validation/handler tests, browser tests and screenshots, contracts bless/roundtrip, `pnpm -r typecheck`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`, `cargo fmt --check`, clippy, host cargo check, host-forge tests, fakeHost tests. No commit or push. Remaining: integrate and test the probe, bounded private and public contracts, handler and settings UI with nine translations, provenance and all requested gates.

## Integration in progress

Base remains `26654285833b77a1ef9c7094b3bed32c1590e765`; preliminary commit `5c601f3d06` was pushed. The helper now performs a pinned authenticated REST read, emits only kind and the fixed missing-scope set, and treats broad organization scopes as satisfying `read:org`. The private wire and Rust host validate the closed bounded object; the optional contract field is passed through and rendered in nine languages. The parser never returns header contents or credential material.

`GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` passed 6 tests. The fake-transport and private-wire command passed 21 tests; the Source Control browser file passed 3 tests. A Git services card screenshot was captured as `gh36-token-diagnostics.png` in lane scratch. An earlier browser invocation failed before running because its preflight path was relative to the web directory; the subsequent invocation used the root preflight and passed. The private-wire test briefly failed after adding the authenticated-only invariant because its test status was unknown; the fixture was corrected and the rerun passed.

NOT RUN: failing-first host and browser tests. Remaining requested gates and their results are recorded in the next update.

## Verification on implementation `39a687d0f5`

- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`: 6 passed; `cargo test -p goat2-contracts`: passed, including 44 roundtrip tests.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check` (0 problems), and `cargo fmt --check`: passed.
- `cargo clippy -p goat2-contracts -p goat2-host-forge --all-targets -- -D warnings` and `cargo clippy -p goat2-host --all-targets -- -D warnings`: passed.
- `cargo check -p goat2-host-core -p goat2-host --tests`: passed after the handler fixture update.
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-forge`: 411 passed. The focused `forge_providers_and_pull_request_get_reads_and_conflicts` host WebSocket handler test passed.
- `node --import ./packages/v1/shared/src/testing/gitEnv.setup.ts --import ./apps/forge-helper/test/support/v1Hooks.ts --test apps/forge-helper/test/v1/github-token-diagnostics.test.ts apps/forge-helper/test/github-token-diagnostics.test.ts apps/forge-helper/test/private-wire.test.ts`: 21 passed. `cd apps/web && pnpm exec vitest run --project unit src/host/fakeHost`: 29 passed; the focused GitHub account picker browser file: 3 passed.
- Post-implementation regression experiments: disabling the Settings line made the new browser test fail, and restoring it made 3 tests pass. Disabling the host conversion made the focused host handler test fail on its expected diagnostic; restoring it made the focused host test pass again. This is not a claim that those tests were run before implementation.
- Disk preflight passed before heavy commands; the lane `target/` was 11 GB, with zero `.dSYM` bundles. Screenshot: `gh36-token-diagnostics.png` in lane scratch.

NOT RUN: true failing-first executions of the host and browser tests (the red/green experiments above were performed after implementation); full workspace test suite and independent review.

## Review follow-up

Rebased onto `origin/goat2` `124cbe6f24979bf24c765397f1c2b49bdfd8d172`. The status probe captures only a bounded scope header from the same per-fiber authenticated viewer request, preserving its existing identity validation and 403 GraphQL fallback. Concurrent credentials have independent captures. The fake-transport assertion first failed with two `/user` requests and then passed with one; tests also cover concurrent status probes and the 403 fallback. Scope wording in all nine locales now describes scopes suggested for GOAT's GitHub features rather than an access verdict.

On the rebased working tree: `pnpm --filter @goat2/forge-helper test` passed both suites (190 and 254 tests); `pnpm -r typecheck`, `pnpm check:ratchets`, and `python3 scripts/v1-lift.py --check` passed. The web fakeHost suite passed 29 tests and the focused browser file passed 3; `gh36-token-diagnostics.png` in lane scratch was refreshed. Disk preflight and the load guard passed before the helper and browser suites. NOT RUN: Rust gates after this follow-up because it changes TypeScript and translations only; the previous Rust evidence above is for the pre-rebase implementation and is not evidence on the new base.
