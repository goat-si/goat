# Parity, MCP Catalog, and ACP Mock Monolith Splits

## Goal
Decompose the final 4 remaining unclaimed non-host-core >1,000-line production Rust files across `goat2-parity`, `goat2-host-mcp-catalog`, and `goat2-engine-acp` into focused `<= 1,000`-line submodules without breaking any public APIs, JSON schemas, CLI/wire behavior, allowlist pins, or cross-crate contract tests, reducing `rust-file-lines-over-1000` by 4 (`113 -> 109 / 118`).

## Baseline & Audit Evidence
- Baseline (`origin/goat2`): `52ab93e2ca1a681db721e3935e989062940937d4` (2026-12-29).
- Observed baseline line counts (`wc -l`):
  - `crates/goat2-parity/src/part1_demo.rs`: 2,626 lines
  - `crates/goat2-parity/src/scenario.rs`: 1,647 lines
  - `crates/goat2-host-mcp-catalog/src/lib.rs`: 1,030 lines
  - `crates/goat2-engine-acp/src/bin/acp_mock_agent.rs`: 1,635 lines
- Observed baseline ratchets (`pnpm check:ratchets` on `52ab93e2ca1a`):
  - `rust-file-lines-over-1000`: `113 / 118`
  - `windows-visible-child`: `0 / 0`
- Critical cross-file pins identified during audit (inferred from reading code and verified by tests):
  1. `scripts/lib/ratchet-windows-spawns.ts:11` allowlists `crates/goat2-engine-acp/src/bin/acp_mock_agent.rs` by exact path. Both `std::process::Command::new` spawn sites (`stdio_goat_tools` and `GOAT_ACP_STDERR_HOLDER` in `main`) remain directly inside `acp_mock_agent.rs`.
  2. `crates/goat2-host/Cargo.toml:42` also compiles `../goat2-engine-acp/src/bin/acp_mock_agent.rs` as binary `goat2-host-acp-mock-agent`, and `crates/goat2-engine-acp/src/bin/mock_flavors/antigravity_fx.rs` imports `super::{Agent, env, flag}`. Using `#[path = "acp_mock_agent/<mod>.rs"]` from `acp_mock_agent.rs` keeps both package targets and `antigravity_fx` working with zero edits outside scope.
  3. `crates/goat2-host-skills/src/skills/builtin/phone_contract_tests.rs:130-156` reads `crates/goat2-host-mcp-catalog/src/lib.rs` directly as source text and parses `pub const SCREEN_TARGET_API`, `SCREEN_TARGET_API_CORE`, and `SCREEN_TARGET_API_PHONE`. Keeping the `SCREEN_TARGET_API*` constants in `lib.rs` preserves this cross-crate contract test without modifying `goat2-host-skills`.

## Decisions
1. **`goat2-host-mcp-catalog` split**: Keep `SCREEN_TARGET_API*`, `CATALOG_DIR`, `ALWAYS_LOAD_META_KEYS`, and crate-root re-exports in `crates/goat2-host-mcp-catalog/src/lib.rs` (811 lines with its inline unit tests); move `registry()`, `listed_contract_schema()`, `inline_schema_defs()`, `CatalogIndex`, and lookup/message helpers into `src/registry.rs` (229 lines). The unit tests stay inline in `lib.rs`, so the split adds no test file.
2. **`acp_mock_agent` split**: Keep `Agent`, `env`, `flag`, `MCP_SERVERS`, `stdio_goat_tools`, and `main` (including `GOAT_ACP_STDERR_HOLDER`) in `crates/goat2-engine-acp/src/bin/acp_mock_agent.rs` (627 lines) to honor the exact-path `ratchet-windows-spawns.ts` allowlist; extract `cli.rs` (52L), `grok.rs` (224L), `handlers.rs` (347L), `prompt.rs` (349L), and `script.rs` (100L) under `src/bin/acp_mock_agent/`. Deduplicated inline `agent_message_chunk` JSON builders via `Agent::text_chunk`/`Agent::user_chunk`, file append logic via `append_line`, and stdout/stderr flood loops via `flood_stream` (note: `flood_stream` stops on the first stderr write error, matching stdout; pre-existing `say` helper in out-of-scope `mock_flavors/antigravity_fx.rs` was left untouched).
3. **`goat2-parity/src/scenario.rs` split**: Thin facade `src/scenario.rs` (13L) re-exporting all 25 public items from `src/scenario/types.rs` (312L), `src/scenario/step.rs` (732L), and `src/scenario/validate.rs` (682L). Replaced complex tuple return types in `validate.rs` with internal `StreamCounts` and `ValidatedSteps` structs (avoiding `#[allow(clippy::type_complexity)]`).
4. **`goat2-parity/src/part1_demo.rs` split**: Thin facade `src/part1_demo.rs` (509 lines with its inline unit tests) delegating to `src/part1_demo/{atime.rs (107L), criteria_startup.rs (599L), criteria_storage.rs (269L), criteria_wake.rs (345L), fixtures.rs (255L), host.rs (574L), workdir.rs (79L)}`. Deduplicated `ClientFrame::StartThread` construction via `start_thread_frame` and `store_open` `"fields"` extraction via `store_open_fields`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/parity-catalog-mock-monolith-splits` | parity-catalog-mock-splits lane | Split 4 >1,000L monoliths (`part1_demo.rs`, `scenario.rs`, `goat2-host-mcp-catalog/src/lib.rs`, `acp_mock_agent.rs`) | `bcb7050369` (code split, 2026-12-29); devlog follow-up commit follows |

## Refresh onto `4ce5e85045a` (2026-12-31)
- Forward merge of `origin/goat2` at `4ce5e85045a`, no conflicts. Upstream had not edited the four split files, and the merged tree differs from that commit only in this PR's files.
- `src/part1_demo/tests.rs` and `src/lib_tests.rs` moved back inline. All 102 `goat2-parity` and 39 `goat2-host-mcp-catalog` source test names match the base.
- Module headers that only restated their file name were removed. Submodule line counts in Decisions predate this and are a few lines high.
- Totals against `4ce5e85045a`: `test-files-total` 7795 -> 7795, `test-lines-total` 2717231 -> 2717227, `comment-lines-total` 372227 -> 372227, `rust-file-lines-over-1000` 13 -> 9.
- Test results for the merged head are in the PR description. The proofs below are for `bcb7050369`.

## Cross-Model C4 Pre-PR Review
- Reviewer: independent `codex` / `anthropic/claude-opus-5-6` (`reasoningEffort: high`, `runtimeMode: full-access`) reviewing `bcb7050369b7` vs `52ab93e2ca1a`.
- Verdict: **`APPROVE`** (**P0: 0, P1: 0, P2: 1, P3: 4**).
- P2 addressed: ran all remaining ACP and host registry integration suites exercising the extracted mock submodules (`grok`, `mcp_over_acp`, `probe_status`, `probe_instance`, `acp_auth`, and `goat2-host --test acp_registry`) and recorded exact results below.
- P3 notes:
  1. `flood_stream` in `acp_mock_agent.rs` now breaks on stderr write errors (matching stdout); noted in PR body.
  2. Zero-duplicate replacement claim scoped strictly to the 4 target files (out-of-scope `mock_flavors/antigravity_fx.rs` retains its pre-existing `say` helper).
  3. Devlog updated with commit SHA, discipline result, and full test matrix.
  4. Out-of-scope pointer `docs/lanes/mem/goat2-seams.md:7` (still referencing `registry()`/`entry()` in `lib.rs` instead of `registry.rs`) deferred to a follow-up docs PR.

## Verification Proofs
All Rust code checks ran fresh on `bcb7050369` (0 Rust diff after `bcb7050369`); formatting, discipline, layer, and ratchet checks re-verified on the final HEAD:
- `scripts/disk-preflight.sh` -> exit 0 (592 GB free, `dev-machine-check: ok`).
- `cargo fmt --all -- --check` -> exit 0.
- `cargo clippy --locked --all-targets -p goat2-parity -p goat2-host-mcp-catalog -p goat2-engine-acp -- -D warnings` -> exit 0 (0 warnings).
- `cargo build --locked -p goat2-engine-acp --bin goat2-acp-mock-agent` -> exit 0.
- `cargo check --locked -p goat2-host --bin goat2-host-acp-mock-agent` -> exit 0.
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-parity -p goat2-host-mcp-catalog` -> exit 0 (45 passed in `goat2-host-mcp-catalog`; 241 passed, 1 pre-existing ignored in `goat2-parity`, 0 failed).
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-engine-acp --bin goat2-acp-mock-agent` -> exit 0 (binary target name in `Cargo.toml` is `goat2-acp-mock-agent`; 0 unit tests in binary).
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-engine-acp --test session_modes` -> exit 0 (7 passed, 0 failed).
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-engine-acp --test engine -- --skip timeout_kills_grandchild_process_group` -> exit 0 (86 passed, 0 failed).
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-engine-acp --test registry_agents` -> exit 0 (24 passed, 0 failed).
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-engine-acp --test acp_auth --test grok --test mcp_over_acp --test probe_instance --test probe_status` -> exit 0 (`acp_auth` 8, `grok` 28, `mcp_over_acp` 3, `probe_instance` 13, `probe_status` 29 = 81 passed, 0 failed).
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host --test acp_registry` -> 36 passed, 2 failed under the sandboxed `TMPDIR` (`project_invalid: A sensitive workspace root requires an exact host acknowledgement`); re-ran those 2 tests with `TMPDIR=/tmp RUST_TEST_THREADS=4 cargo test --locked -p goat2-host --test acp_registry list_acp_registry_sessions` -> exit 0 (2 passed, 0 failed; 38/38 total).
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-skills phone_contract_tests` -> exit 0 (3 passed, 0 failed).
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-skills skill_claim_tests` -> exit 0 (4 passed, 0 failed).
- `python3 scripts/check-layers.py --manifests` -> exit 0 (`ok, 80 crates, 0 without a layer, 0 layer violations`).
- `pnpm check:ratchets` -> exit 0 (`rust-file-lines-over-1000: 109 / 118` [-4 from 113], `windows-visible-child: 0 / 0`, `mcp-catalog-codegen: in sync`).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit 0 (`discipline: 0 finding(s)`).
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
- `NOT RUN:` `timeout_kills_grandchild_process_group` in `goat2-engine-acp --test engine` (skipped per lane instructions for macOS hang avoidance); full workspace `cargo test --workspace`.

## Open Gaps
- Stage 1 Batch/Train PR opened against `goat2` (not merged directly per policy); awaiting coordinator batch merge.
- Optional follow-up (outside this PR's write scope): update `docs/lanes/mem/goat2-seams.md:7` to note `registry()`/`entry()` moved from `crates/goat2-host-mcp-catalog/src/lib.rs` to `src/registry.rs` (re-exported at crate root).
