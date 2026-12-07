# Forge token diagnostics (GH-36)

Status: **in progress; not integrated**. Base: `26654285833b77a1ef9c7094b3bed32c1590e765` (`origin/goat2` fetched before branching). Reference: Orca `1ff2ea4ccf43f98b46b00b5da7a50f66c0c9da1e`, `src/main/github/accounts/auth-diagnose.ts:5-132`.

The existing GitHub status uses the pinned credential to verify the viewer; a separate authenticated REST `user` read can expose `X-OAuth-Scopes`. Private helper validation and `crates/goat2-host-forge/src/forge/protocol.rs` both use closed objects, so both must explicitly validate a bounded diagnostic before it can enter the public contract. Avoid treating an absent or malformed scope list as missing access, and do not classify unknown token formats as classic merely from the header.

A preliminary pure parser and test are present in `apps/forge-helper/src/drivers/github-token-diagnostics.ts` and `apps/forge-helper/test/github-token-diagnostics.test.ts`; these are not connected to the status probe and do not complete GH-36. The test initially failed because the module did not exist; after adding it, `node --test apps/forge-helper/test/github-token-diagnostics.test.ts` passed (1 test). This does not establish the requested fake-transport behavior.

`pnpm install --frozen-lockfile` passed after `scripts/disk-preflight.sh` passed (271 GB free); one-minute load was 7.33.

NOT RUN: fake-transport tests, host validation/handler tests, browser tests and screenshots, contracts bless/roundtrip, `pnpm -r typecheck`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`, `cargo fmt --check`, clippy, host cargo check, host-forge tests, fakeHost tests. No commit or push. Remaining: integrate and test the probe, bounded private and public contracts, handler and settings UI with nine translations, provenance and all requested gates.
