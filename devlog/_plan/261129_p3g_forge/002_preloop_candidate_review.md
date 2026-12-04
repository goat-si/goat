# 002 — Pre-loop candidate reconciliation

Two bounded Terra implementation tasks wrote candidate code before the owner installed cxc. This
code is uncommitted and is not loop evidence until the wp1 PABCD cycle reviews, integrates and
re-tests it. No other lane's files were assigned.

## Candidate shape

- `apps/forge-helper/` implements protocol v1 `initialize(driver=fake)`, `pr.get` and `shutdown`.
  It has LF-only bounded framing, fixed public errors, concurrent requests, drain/timeout shutdown,
  a stateful seeded fake and spawned-process tests. Non-fake initialization explicitly returns
  `unavailable`; it does not silently fall back to fake.
- `crates/goat2-host/src/forge/mod.rs` implements a read-only backend trait, unique surface handles,
  per-PR open counts, 60 s/10 min successful detail caching, failure non-caching, bounded eviction,
  shared in-flight reads and cancellation when the last relevant surface closes.
- `docs/FORGE_LIVE_CHECKS.md` lists the credentialed S12 and security checks for the owner relay.

## Main-verified observations

- `node --test test/*.test.ts` from `apps/forge-helper`: 9 passed, 0 failed, 0 skipped.
- `cargo test -p goat2-host --lib forge::tests`: 12 passed, 0 failed, 258 filtered out.
- `./node_modules/.bin/tsc -p tsconfig.json` from `apps/forge-helper`: exit 0.
- Disk preflight passed with kache 2.4.0. No `.dSYM` was produced by the focused Rust test.

## Review concerns to resolve or explicitly defer

1. The two sides are not yet connected by the Rust helper process client; the current tests prove
   each side, not a vertical call. wp1 must add that transport and an actual stdio round trip.
2. Credential identity is not yet a cache/flight key. No real credential path may ship until this
   is fixed and covered by concurrent/different-account tests.
3. The fake helper accepts seed data through protocol for tests. Production configuration must not
   allow an untrusted UI or model caller to select fake or inject records.
4. Third-party console output is diverted to stderr. The real adapter must drop/sanitize it at the
   host boundary and use fixed protocol errors; a canary test must include failing process output.
5. The helper's current public TypeScript validation is intentionally small. Real driver results
   require runtime validation at the untrusted process boundary before entering Rust contracts.
6. `010_phase1.md` was an empty cxc scaffold at roadmap entry. It and every later decade doc must
   reach diff-level precision before the independent A audit.

The helper's v1 fake reference is explicitly non-stateful:
`source-control-testing/src/fakeSourceControlDriver.ts:26-93` returns empty/default failures and
does not persist writes. The new stateful fake is therefore new GOAT 2 test infrastructure, not a
claim of verbatim parity with that file.
