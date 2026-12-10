# Mobile artifacts

## Goal
Provide mobile artifact browsing, version pinning, and honest offline reads.

## Baseline and plan
Baseline: `ae4ef4568cd21b12695ec6ff2c5a3b2f96b2a08f`. The artifact store already provides pin and unpin; `ArtifactRecord` does not include version pin state, so grouping requires detail reads. Implement an additive frame and host route, the client-runtime seam, then mobile screens and immutable-version cache. Verify protocol, host, phone authorization, client, i18n, and mobile boundaries; the lead owns simulator evidence.

## Verification
Observed: `scripts/disk-preflight.sh` passed, 327 GB free. The new fixture made `cargo test -p goat2-contracts --test roundtrip` fail on the baseline (43 passed, 2 failed: unknown command and inventory). `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` passed 6 tests. The new client test failed before implementation with missing registered methods; `pnpm --filter @goat/client-runtime test src/goat2/session.test.ts` passed 26 tests afterwards. `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, `python3 scripts/v1-lift.py --check`, and `cargo fmt --all -- --check` passed. `pnpm --filter @goat/mobile test src/reactCompilerCoverage.test.ts` passed 1749 tests.

## Open gaps
Mobile screens, navigation, translations and offline cache are not implemented. Host integration and Clippy are running; security-sensitive contract and phone-policy changes require independent review. NOT RUN: mobile feature tests, simulator evidence.
