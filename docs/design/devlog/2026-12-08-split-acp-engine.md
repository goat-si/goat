# Split goat2-engine-acp engine.rs into topic modules (R6-SPLIT-ACP-ENGINE)

## Goal
Split `crates/goat2-engine-acp/src/engine.rs` (4567 lines, the second longest production Rust file) into cohesive
submodules under `crates/goat2-engine-acp/src/engine/` with zero behavior change, every resulting file under
1000 lines, and lock the gain into the `rust-file-lines-over-1000` ratchet (PART_HOT W3).

## Baseline & Audit Evidence
- Baseline `origin/goat2` `ce998517d2` (observed): `engine.rs` 4567 lines, of which a 315-line and a 1091-line
  `#[cfg(test)]` module; `engine/` already held the `shared_*` and `factory_*` submodules from earlier slices.
- Observed: `node scripts/check-ratchets.ts` on the baseline reports `rust-file-lines-over-1000` 244 / 244.
- Observed: no script or ratchet allowlist names `engine-acp/src/engine.rs` by path (only design docs cite it
  with line numbers, which describe the module `engine` and are left as provenance); no `super::` path outside
  the test modules; no raw strings in the tests, so dedenting them changes no literal.
- Observed: `cargo test -p goat2-engine-acp -- --list` lists 861 tests before.

## Decisions
- Lines were moved verbatim by original item range with their doc comments and attributes. Layout:
  `engine.rs` (module docs, imports, constants and aliases, every struct whose private fields siblings share:
  `ActiveTurn`, `State`, `Shared`, `IdlePlan`, `HandshakeFailure`, ...), `factory.rs` (builder impl and the
  `EngineFactory` impl), `turn.rs` (`ActiveTurn`, `HeldWake`, `State` impls, token usage merge), `support.rs`
  (events, URL sign-in waits, frame reading, ids, elicitation helpers), `idle.rs` (idle settlement plan, plan
  mode), `session.rs` and `session_engine.rs` (`AcpSession` inherent and `EngineSession` impls), `launch.rs`
  (tool fallback hint, skill read roots, `launch_for`, start and handshake failures, replay filters, sign-in
  links), `signin.rs` (`SigninPending`).
- Struct definitions stay in `engine.rs` where siblings read private fields, so no field visibility changed.
  Items that were private to `engine` and moved are `pub(super)` (reach: `engine` and its descendants, the
  old file boundary) and glob imported into `engine`; `prompt_id_of` and `GOAT_ACP_TOOL_FALLBACK` keep `pub`,
  `read_frame`, `launch_for`, `StartFailure`, `AUTH_REQUIRED_PREFIX` keep `pub(crate)` through re-exports.
- Tests: the two modules keep their names (`engine::external_mcp_redaction_tests`, `engine::protocol_v2_tests`)
  so every test path is unchanged; the three fixtures `test_shared`, `registry_shared`, `active_turn` moved to
  `engine/test_support.rs` to keep `protocol_v2_tests.rs` under 1000 lines.
- Ratchet `rust-file-lines-over-1000` lowered 244 -> 243, the measured count after the split.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_r6_split_acp_engine` | r6 split-acp-engine lane | engine.rs module split | see origin report (2026-12-08) |

## Verification Proofs
Observed on Linux x86_64 (lidge), code commit `e506cde071`:
- File sizes after: `engine.rs` 639, largest new module `session_engine.rs` 663, `protocol_v2_tests.rs` 959.
- `cargo test -p goat2-engine-acp -- --list`: 861 tests, sorted list identical to the baseline list.
- `cargo test -p goat2-engine-acp` -> exit 0, every binary `ok`, 0 failed (lib unit tests 569 passed).
- `cargo clippy -p goat2-engine-acp -p goat2-host --all-targets -- -D warnings` -> exit 0; `cargo fmt --check` -> exit 0.
- `node scripts/check-ratchets.ts` -> `rust-file-lines-over-1000` 243 (was 244); `node scripts/check-discipline.ts
  origin/goat2 HEAD` -> 0 findings.
- Line-multiset comparison of the original file against the new tree (trimmed, `pub(super) ` normalized):
  residual is the two inline test `mod ... {` wrappers with their braces, `mod`/`use` lines, module docs and rustfmt line wraps.
- `cargo rustdoc -p goat2-engine-acp --lib -- --document-private-items`: two `private_intra_doc_links` warnings in
  `engine/` (`start_inner_gated`, `start_turn_with`); both items were private before the split as well.

NOT RUN: macOS and Windows builds (the moved code has no platform `cfg` of its own); `cargo test --workspace`.

Independent review (Codex gpt-6.1-terra, xhigh) of b88b0b0de9: PASS, no P0/P1; its two P3s (a test file line count, a trailing blank line in this entry) are fixed.
