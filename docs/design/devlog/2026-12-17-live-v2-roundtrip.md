# Live v2 canonical fixtures

## Baseline

On `13d477256f2ee737dbd60fb0789084dcada2a2d2`, the reported failure from CI run
`49907192642` reproduced with `cargo test -p goat2-contracts --test roundtrip`.
At `crates/goat2-contracts/tests/roundtrip.rs:1004`, the test counted 393 fixture
roots for 398 registered types. The five types at `crates/goat2-contracts/src/codegen.rs:376-380`
had no entries in the fixture loader or the test's decode and schema matches.

## Change and proof

Branch `goat/b03c8740` at `3d44eff987335ab5c55f9bae852838c0a1bcf131` covers local
speech capabilities, the start request and response, typed input and session closure.
The same JSON now drives Rust round trips, schema validation and the generated
TypeScript checks in `packages/contracts-rs/test/fixtures.gen.ts`. Wire types and
schemas are unchanged.

- `cargo test -p goat2-contracts --test roundtrip` went from 48 passed and 1 failed to 49 passed.
- `cargo test -p goat2-contracts --all-targets` passed 895 tests with zero failures or ignored tests, including the generated artifact drift check.
- `cargo clippy -p goat2-contracts --all-targets -- -D warnings`, `cargo fmt --check` and `pnpm --filter @goat2/contracts-rs typecheck` passed.
- `pnpm check:ratchets` passed after installing the locked web compiler dependency.
- `git diff --check 13d477256f2e HEAD` passed and `node scripts/check-discipline.ts 13d477256f2e HEAD` reported zero findings.
