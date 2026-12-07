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
