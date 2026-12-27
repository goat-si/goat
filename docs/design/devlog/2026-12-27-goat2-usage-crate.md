# goat2-usage: provider usage types and parsers as a shared leaf crate (F-03)

## Goal
`crates/goat2-usage` holds the usage types and the pure usage parsers, so GOAT 2 and OpenCodex can use the same
code. Nothing changes for a person or on the wire.

## Baseline & Audit Evidence
Baseline `0635d14af2` (2026-12-27). Observed by reading that commit:

- Two parser files were pure already: Codex (`crates/goat2-engine-codex/src/usage.rs`) and Muse
  (`crates/goat2-engine-sdk/src/muse/usage.rs`).
- `crates/goat2-engine-api/src/time.rs` read the clock in three functions.
- `crates/goat2-engine-claude/src/usage.rs` read the bundled model catalog and Claude's settings files.
- `usage_grok.rs` and `usage_antigravity.rs` in `crates/goat2-engine-acp/src` mixed parsing with the billing request
  and the `agy` process.
- `crates/goat2-contracts/src/usage.rs` derived ts-rs and schemars traits on every type. Rust's orphan rule stops
  goat2-contracts from implementing them for types of another crate.

## Decisions
- **serde and serde_json only, no optional dependencies** (coordinator, 2026-12-27). OpenCodex imports the folder into a
  workspace without ts-rs and schemars.
- **One definition per type.** The schema attributes stay on the types behind `goat2_contract_schema`, a cfg that only
  the build script of goat2-contracts sets. `goat2_contracts::usage_schema` compiles the same file with it. The runtime
  types are the re-exported ones.
- **The provider instance id is a type parameter** (`I`, default `String`). goat2-contracts and the Claude engine name
  the `ProviderInstanceId` form with a type alias, so no caller changed.
- **Claude's catalog text and settings reader are parameters.** The engine keeps functions with the old signatures.
- **Two parts of the contract file stay in goat2-contracts**: `usage_account_identity` needs SHA-256, and the machine
  reports of the ledger hold a `MachineRef`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `refactor/extract-goat2-usage-leaf-crate` | F-03 | the crate, the re-exports, docs | open (2026-12-27) |

## Verification Proofs
Run on Linux with rustc 1.95.0, in CI mode without kache. The seven packages are goat2-usage, goat2-contracts,
goat2-engine-api, goat2-engine-claude, goat2-engine-codex, goat2-engine-acp and goat2-engine-sdk.

| Check | Result |
|---|---|
| `cargo test --locked` on the six existing packages at the baseline | 4426 passed, 0 failed, 13 ignored |
| `cargo test --locked` on the seven packages | 4428 passed, 0 failed, 13 ignored. The two new tests cover the catalog and reader parameters. |
| `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` | all 2502 files under `packages/contracts-rs` (generated TypeScript, schemas, fixtures) keep their SHA-256 |
| `cargo check -p goat2-usage --target wasm32-wasip1 --locked` | passes |
| `cargo tree -p goat2-usage` | serde and serde_json with their own dependencies, no tokio, no reqwest |
| `cargo test -p goat2-usage --locked` with serde_json defaults, `float_roundtrip`, `preserve_order` | 22 passed each time |
| `cargo clippy --locked --all-targets` on the seven packages, `-D warnings` | passes |
| `cargo check --locked --workspace --all-targets` | passes |
| `cargo test --locked -p goat2-host-engines --lib -- usage` | 133 passed |
| `python3 scripts/check-layers.py --manifests`, `pnpm check:ratchets` | 0 violations, no ceiling raised, `crates/goat2-host-core` untouched |

- NOT RUN: the other tests of the host crates (compiled only), macOS and Windows builds, the web, desktop, iOS and Android suites.

## Review
Independent read-only review (`gpt-6.1-terra`, xhigh), one round at `50e1fe86b3`: no P0 or P1. One P2 (escaped backticks in this file) and
one P3 (the provenance row of the Claude files left out the type parameter) are fixed in the commit after it.

## Open Gaps
- Behaviour changes to the parsers belong to F-04.
- The OpenCodex side of the import is not part of this branch.
