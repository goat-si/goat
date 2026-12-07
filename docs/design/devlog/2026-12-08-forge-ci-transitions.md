# Forge GH-30: CI watch transitions

Base: `9670363a95833968952bdd32eeac5ebe9db8d703`.

The watch now tracks newly failed checks independently of the settled required-check gate. Failure notices preserve the required/advisory/unknown distinction. The persisted cursor records the last complete set of failures and workflow approval count, with defaults for older records; incomplete reads retain the prior baseline. Approval metadata uses the existing forge capability read and leaves unavailable values unknown. Existing merge-queue and rebase wakes remain intact.

Failing first: `cargo test -p goat2-host-core --lib pr_watch::tests::newly_failed_checks` failed both added behavioral tests on the baseline (failure severity absent and advisory/unknown checks omitted). The new cursor and approval tests also failed to compile before the fields existed. After implementation the watch suite passed 21 tests before the additional incomplete-read and migration cases were strengthened.

The initial integration tip declared 56 platform-independent mesh capabilities but contained 58; a temporary local count correction unblocked testing. Upstream fixed the declaration as a slice in `d2b4ac46cf`.

`RUST_TEST_THREADS=4 cargo test -p goat2-host-core --lib pr_watch` passed 22 tests after adding the incomplete-read and migration cases.

On tree `be7c31c15af7a9e100c7cf81fab19b1a1b4e42b2`: `cargo clippy -p goat2-host-core --all-targets -- -D warnings`, `cargo check -p goat2-host-core -p goat2-host --tests`, `RUST_TEST_THREADS=4 cargo test -p goat2-host-core --lib pr_watch` (22 passed), `RUST_TEST_THREADS=4 cargo test -p goat2-host --test forge_wiring` (68 passed), `pnpm -r typecheck`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`, `cargo fmt --check`, and `pnpm exec vitest run --project unit src/host/fakeHost` (29 passed) succeeded.

NOT RUN: Contracts blessing and roundtrip (no contracts changed); screenshot (no UI changed).

## Approval read frequency

The capability read is now keyed to the last successful head and complete check-state signature, including pending updates. Unchanged polls reuse the known value, and an unavailable read leaves the signature unconfirmed for a later retry. A counted fake verifies stable polls, head and check changes, unknown values, and failed-read retry; it failed to compile before the new selector and passed with the implementation. `RUST_TEST_THREADS=4 cargo test -p goat2-host-core --lib pr_watch` passed 23 tests and host-core Clippy passed. The follow-up `cargo check -p goat2-host --tests` also passed.
