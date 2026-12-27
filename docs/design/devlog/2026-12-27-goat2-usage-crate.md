# goat2-usage: provider usage types and parsers as a shared leaf crate (F-03)

## Goal
\x60crates/goat2-usage\x60 holds the usage types and the pure usage parsers, so GOAT 2 and OpenCodex can use the same
code. Nothing changes for a person or on the wire.

## Baseline & Audit Evidence
Baseline \x600635d14af2\x60 (2026-12-27). Observed by reading that commit:

- Two parser files were pure already: Codex (\x60crates/goat2-engine-codex/src/usage.rs\x60) and Muse
  (\x60crates/goat2-engine-sdk/src/muse/usage.rs\x60).
- \x60crates/goat2-engine-api/src/time.rs\x60 read the clock in three functions.
- \x60crates/goat2-engine-claude/src/usage.rs\x60 read the bundled model catalog and Claude's settings files.
- \x60usage_grok.rs\x60 and \x60usage_antigravity.rs\x60 in \x60crates/goat2-engine-acp/src\x60 mixed parsing with the billing request
  and the \x60agy\x60 process.
- \x60crates/goat2-contracts/src/usage.rs\x60 derived ts-rs and schemars traits on every type. Rust's orphan rule stops
  goat2-contracts from implementing them for types of another crate.

## Decisions
- **serde and serde_json only, no optional dependencies** (coordinator, 2026-12-27). OpenCodex imports the folder into a
  workspace without ts-rs and schemars.
- **One definition per type.** The schema attributes stay on the types behind \x60goat2_contract_schema\x60, a cfg that only
  the build script of goat2-contracts sets. \x60goat2_contracts::usage_schema\x60 compiles the same file with it. The runtime
  types are the re-exported ones.
- **The provider instance id is a type parameter** (\x60I\x60, default \x60String\x60). goat2-contracts and the Claude engine name
  the \x60ProviderInstanceId\x60 form with a type alias, so no caller changed.
- **Claude's catalog text and settings reader are parameters.** The engine keeps functions with the old signatures.
- **Two parts of the contract file stay in goat2-contracts**: \x60usage_account_identity\x60 needs SHA-256, and the machine
  reports of the ledger hold a \x60MachineRef\x60.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| \x60refactor/extract-goat2-usage-leaf-crate\x60 | F-03 | the crate, the re-exports, docs | open (2026-12-27) |

## Verification Proofs
Run on Linux with rustc 1.95.0, in CI mode without kache. The seven packages are goat2-usage, goat2-contracts,
goat2-engine-api, goat2-engine-claude, goat2-engine-codex, goat2-engine-acp and goat2-engine-sdk.

| Check | Result |
|---|---|
| \x60cargo test --locked\x60 on the six existing packages at the baseline | 4426 passed, 0 failed, 13 ignored |
| \x60cargo test --locked\x60 on the seven packages | 4428 passed, 0 failed, 13 ignored. The two new tests cover the catalog and reader parameters. |
| \x60GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated\x60 | all 2502 files under \x60packages/contracts-rs\x60 (generated TypeScript, schemas, fixtures) keep their SHA-256 |
| \x60cargo check -p goat2-usage --target wasm32-wasip1 --locked\x60 | passes |
| \x60cargo tree -p goat2-usage\x60 | serde and serde_json with their own dependencies, no tokio, no reqwest |
| \x60cargo test -p goat2-usage --locked\x60 with serde_json defaults, \x60float_roundtrip\x60, \x60preserve_order\x60 | 22 passed each time |
| \x60cargo clippy --locked --all-targets\x60 on the seven packages, \x60-D warnings\x60 | passes |
| \x60cargo check --locked --workspace --all-targets\x60 | passes |
| \x60python3 scripts/check-layers.py --manifests\x60, \x60pnpm check:ratchets\x60 | 0 violations, no ceiling raised, \x60crates/goat2-host-core\x60 untouched |

- NOT RUN: tests of the host crates (compiled only), macOS and Windows builds, the web, desktop, iOS and Android suites.

## Open Gaps
- Behaviour changes to the parsers belong to F-04.
- The OpenCodex side of the import is not part of this branch.
