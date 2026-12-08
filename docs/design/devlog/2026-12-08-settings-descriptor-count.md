# Settings descriptor count

## Goal and baseline

On baseline `e08674f316a31bd660443ec23e7af7f6024b95b2`, restore the descriptor parity test after adding the pull request watch policy.

Observed: `cargo test -p goat2-host-core --lib setting_descriptors_match_all_host_settings_fields_with_zero_drift` failed with 41 descriptors versus the expected 40.

At the baseline, `crates/goat2-contracts/src/settings.rs:397` defines the policy as a non-optional field serialized by default. The populated fixture needs no additional override. `crates/goat2-host-core/src/control/tests.rs:1866` and `:1935` contain the stale counts.

## Decision

Update the descriptor and person-only counts to 41 and 23. Preserve the exact key-set and writability assertions.

## Verification

Observed on the fix:

- `cargo test -p goat2-host-core --lib control::tests`: 24 passed, including the previously failing test.
- `cargo test -p goat2-host-ports --lib control::settings`: exit 0, but matched zero tests (108 filtered out).
- `cargo test -p goat2-host-ports --lib`: 108 passed.
- `cargo clippy -p goat2-host-core -p goat2-host-ports --tests --no-deps -- -D warnings`: passed.
- `cargo fmt --all --check`: passed.

NOT RUN: cross-platform CI; this test-only change is handed off for PR gating.
