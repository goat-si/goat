# ACP Deduplication: Shared Guarded Child Spawn, Bounded Line Reader, and Sign-in Inspector Fix

## Goal
Extract shared bounded async line-reading primitives into `goat2-engine-api::process`, extract shared guarded child-process spawn and Grok slot resolution into `crates/goat2-engine-acp/src/probe_support/exec.rs`, delegate duplicate probe helpers in `probe_antigravity.rs` and `grok_probe_diag.rs`, shrink `probe_support.rs` below 900 lines (clearing the 1,000-line Rust file ratchet) and `grok_sign_in.rs`, and close the missing `strip_inspector_args` defense-in-depth gap in `grok_sign_in.rs` (C4 security class).

## Baseline & Audit Evidence
- Baseline commit: `4667088624a150dd9dbab2fc67f70f62e4787a85` (`origin/goat2`, 2026-12-29).
- Observed line counts (`wc -l`, before -> after):
  - `crates/goat2-engine-api/src/process.rs`: 716L -> 897L
  - `crates/goat2-engine-acp/src/probe_support.rs`: 1,243L -> 667L (clears `rust-file-lines-over-1000` ratchet)
  - `crates/goat2-engine-acp/src/probe_support/exec.rs`: new -> 756L
  - `crates/goat2-engine-acp/src/probe_grok.rs`: 925L -> 885L
  - `crates/goat2-engine-acp/src/probe_antigravity.rs`: 974L -> 971L
  - `crates/goat2-engine-acp/src/agents/grok_sign_in.rs`: 989L -> 866L
  - `crates/goat2-engine-acp/src/agents/grok_probe_diag.rs`: 480L -> 477L
  - `crates/goat2-engine-acp/src/agents/antigravity_sign_in.rs`: 594L -> 534L
  - `crates/goat2-host/tests/vault_fence_starts.rs`: 469L -> 467L (updated Vault fence spawn inventory for consolidated `probe_support/exec.rs`)
- Audit findings (inferred from reading code at `4667088624a150dd9dbab2fc67f70f62e4787a85`):
  1. **Duplicate bounded async line reader & drain:**
     - `crates/goat2-engine-acp/src/agents/antigravity_sign_in.rs:68-127,532-535` defined `CappedLine`, `read_capped_line`, and inline 4 KiB EOF drain. `crates/goat2-engine-acp/src/agents/antigravity_sign_in/tests.rs` calls `read_capped_line(&mut reader, ...)` expecting `CappedLine::{Line, TooLong, Eof}` and requires `TooLong` to return immediately on a no-newline flood without waiting for `\n`.
     - `crates/goat2-engine-acp/src/agents/grok_sign_in.rs:435-513` defined a second `read_capped_line` (`Option<String>`) + `truncate_utf8_bytes` + inline 4 KiB EOF drain in `drain_login_stream`.
  2. **Duplicate guarded child spawn & missing `strip_inspector_args` hardening in `grok_sign_in.rs` (C4):**
     - `crates/goat2-engine-acp/src/probe_support.rs:305-445` (`spawn_and_collect`, `collect_command`) and `crates/goat2-engine-acp/src/probe_grok.rs:297-345` (`acp_initialize_only`) duplicated `resolve_launch`, `strip_inspector_args`, `NoConsoleWindow`, `env_clear().envs`, `remove_inspector_node_options`, `vault_fence::refuse_unasked`, `#[cfg(unix)] process_group(0)`, `ProcessTree::spawn`, and `GroupGuard`.
     - `crates/goat2-engine-acp/src/agents/grok_sign_in.rs:515-555` duplicated the spawn sequence while omitting `strip_inspector_args` (production currently passes the fixed `"login"` arg and already removed inspector `NODE_OPTIONS`, so routing through `prepare_child_command` closes the defense-in-depth gap for argv inspector flags, proven red-first via injected Node args).
     - `crates/goat2-engine-acp/src/probe_grok.rs:666-678` and `crates/goat2-engine-acp/src/agents/grok_sign_in.rs:290-302` duplicated active `GrokAuthSlot` lookup from `GROK_SLOT_NAMESPACE_ENV`.
  3. **Duplicate probe helpers:**
     - `crates/goat2-engine-acp/src/probe_antigravity.rs:57-83` duplicated `AntigravityAuthMethod::label` and `AntigravityAuthConfig::issue` from `agents/antigravity_auth.rs`.
     - `crates/goat2-engine-acp/src/agents/grok_probe_diag.rs:109-126` (`parse_semver_tuple`) duplicated semver extraction already provided by `probe_support::parse_generic_cli_version`.

## Decisions
- **Bounded line reader contract (`crates/goat2-engine-api/src/process.rs`):** Export `CappedLine { Line(String), TooLong, Eof }`, `read_capped_line`, `discard_until_newline`, and `drain_to_eof`. On `CappedLine::TooLong`, `read_capped_line` always leaves the stream positioned within the oversized line (never consuming its terminating `\n`). `antigravity_sign_in` aborts immediately on `TooLong`, while `grok_sign_in::drain_login_stream` calls `discard_until_newline` on `TooLong` and skips the oversized (>4,096-byte) line rather than forwarding a truncated prefix, avoiding truncated-URL display or line-splitting poisoning while still parsing subsequent lines.
- **`GuardedChild` drop order (`crates/goat2-engine-acp/src/probe_support/exec.rs`):** Declare fields in order `group: GroupGuard`, `tree: ProcessTree`, `child: tokio::process::Child` so cancellation/drop signals `-pgid` before `child` is dropped/reaped, preventing pgid reuse races.
- **Module wiring & re-exports:** `probe_support.rs` declares `#[path = "probe_support/exec.rs"] pub(crate) mod exec;` and re-exports all existing `pub` / `pub(crate)` probe execution symbols so out-of-scope callers remain untouched.
- **Semver parsing unification (`crates/goat2-engine-acp/src/agents/grok_probe_diag.rs`):** `parse_semver_tuple` delegates directly to `probe_support::parse_generic_cli_version`, matching `probe_grok_binary_drift`'s version extraction (supports prerelease/build suffixes and rejects dotted quads, underscore/hyphen-prefixed tokens such as `node_1.2.3`/`grok-2.0.6`, and uppercase `V2.0.1`).
- **Vault fence inventory update (`crates/goat2-host/tests/vault_fence_starts.rs`):** Replaced the 3 consolidated `Command::new` entries (`grok_sign_in.rs`, `probe_grok.rs`, `probe_support.rs`) with `("goat2-engine-acp/src/probe_support/exec.rs", 1, Asks)` (flagged by Round 1 C4 review as P1).

## Review Rounds
- **Round 1 (`codex` / `anthropic/claude-opus-5-6` `high`, on `af38c95e`):** Verdict `CHANGES REQUIRED (0 P0, 1 P1, 1 P2, 4 P3)`.
  - Fixed P1 (`crates/goat2-host/tests/vault_fence_starts.rs`): updated `STARTS` table for consolidated `probe_support/exec.rs` and verified directly.
  - Fixed P2 (`grok_sign_in.rs::tests::grok_login_spawn_drops_inspector_argv_for_node`): raised timeout from 3s to 30s to prevent loaded-machine flakes.
  - Addressed P3 #1–#3 (added prerelease/rejection unit tests in `grok_probe_diag.rs`, documented `drain_login_stream` oversized-line drop decision and accurate `strip_inspector_args` hardening scope, fixed exact `wc -l` numbers).
  - Deferred P3 #4 (`crates/goat2-engine-acp/provenance/probes.md` and `final-review-engine.md` path notes are outside this lane's disjoint write scope).
- **Round 2 (`codex` / `anthropic/claude-opus-5-6` `high`, on `e63dab4f`):** Verdict **`PASS (0 P0, 0 P1)`**. Confirmed P1 (`vault_fence_starts.rs`: 129 files, 129 entries, 0 mismatches), P2 (30s timeout), and P3 #1–#3 resolved; no third round needed.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/acp-dedup-probe-exec-and-signin` | ACP dedup lane | `goat2-engine-api::process`, `probe_support` + `exec.rs`, `probe_grok`, `probe_antigravity`, `grok_sign_in`, `grok_probe_diag`, `antigravity_sign_in`, `goat2-host/tests/vault_fence_starts.rs` | `e63dab4f` (R2 PASS, 2026-12-29) |

## Verification Proofs
- **Red-first regression (`grok_sign_in` missing `strip_inspector_args`):**
  - Before fix: `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-engine-acp --lib agents::grok_sign_in::tests::grok_login_spawn_drops_inspector_argv_for_node -- --exact --nocapture` -> **FAILED** (0 passed, 1 failed in 3.08s: timed out because `--inspect-brk=127.0.0.1:0` was not stripped).
  - After fix: same command -> **PASSED** (1 passed, 0 failed in 0.12s).
- **Full crate test suites (on `af38c95e`) + targeted re-run after R1 fixes:**
  - `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4 cargo test --locked -p goat2-engine-api -p goat2-engine-acp` -> **PASSED** (0 failed across all unit and integration test binaries: `goat2-engine-acp` lib 969 passed + integration tests incl. `no_inspector` & `no_fork`; `goat2-engine-api` lib 307 passed + integration tests).
  - After R1 fixes: `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4 cargo test --locked -p goat2-engine-acp --lib -- agents::grok_sign_in agents::grok_probe_diag` -> **PASSED** (10 passed, 0 failed in 0.53s).
- **Vault fence start inventory (`crates/goat2-host/tests/vault_fence_starts.rs`):**
  - Direct `rustc --edition=2024 --test crates/goat2-host/tests/vault_fence_starts.rs` (linked against `target/debug/deps/libregex-*.rlib` and stub `goat2_host_testkit`) -> **PASSED** (`test every_program_start_has_a_reason ... ok`, 1 passed, 0 failed in 5.04s).
  - Independent Python replay of `STARTS` against `crates/*/src/**/*.rs` -> **PASSED** (129 files checked, 0 errors).
- **Static & hygiene gates:**
  - `CARGO_BUILD_JOBS=2 cargo clippy --locked --all-targets -p goat2-engine-api -p goat2-engine-acp -- -D warnings` -> **PASSED** (0 warnings, re-run after R1 fixes).
  - `cargo fmt --all -- --check` -> **PASSED**.
  - `pnpm check:ratchets` -> **PASSED** (`rust-file-lines-over-1000`: 115 / 118 LOWERABLE).
  - `python3 scripts/check-layers.py --manifests` -> **PASSED** (80 crates, 0 without a layer, 0 layer violations).
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> **PASSED** (0 findings).
  - `.dSYM` count: `0`.
  - Replacement check (`rg`): 0 remaining local copies of `read_capped_line`, `CappedLine`, `truncate_utf8_bytes`, or duplicate `GROK_SLOT_NAMESPACE_ENV` slot parsing in `crates/goat2-engine-acp/src/`.
- `NOT RUN:` `cargo test --locked -p goat2-host --test vault_fence_starts` via full `goat2-host` link (this cloud VM lacks `libssl-dev` needed by `openssl-sys` in Layer-8 `goat2-host`; the exact `vault_fence_starts.rs` test binary was compiled and passed directly via `rustc --test`), Windows/macOS cross-OS builds (covered by PR Fast CI / coordinator train), full `cargo test --workspace`.

## Open Gaps
- Stage 1 Batch/Train landing via coordinator (`ci:train`, do not direct-merge).
- Follow-up (P3, out of scope): update path comments in `crates/goat2-engine-acp/provenance/probes.md` and `final-review-engine.md` if desired.
