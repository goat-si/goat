# Wave D: Rust hygiene burndown set 2 (split files over 1000 lines, production unwrap/expect)

## Goal
In eight crates (`goat2-contracts`, `goat2-host-peer`, `goat2-host-mcp`, `goat2-host-assets`,
`goat2-host-terminal`, `goat2-mesh`, `goat2-phone`, `goat2-host-skills`): split the 12 largest production Rust
files over 1000 lines into cohesive modules under 750 lines each with no behavior change, and remove production
`.unwrap()` / `.expect(` calls, fixing the ones external input can reach.

## Baseline & Audit Evidence
- Baseline `origin/goat2` `bba00f340e6` (observed). Counts use the ratchet's own `isProductionRust` and
  `rustProductionMask` (`scripts/lib/ratchet-source.ts`), so `#[cfg(test)]` items and test files do not count.
- Observed before: 19 production files over 1000 lines in the eight crates; 62 `.unwrap()` + 168 `.expect(` = 230
  production calls. 47 of the unwraps are in `crates/goat2-host-terminal/src/terminal/fake_core.rs`, which only builds
  under `cfg(any(test, feature = "test-support"))` (`terminal/mod.rs`), so it is test support and was left alone.
- Observed after: 7 files over 1000 lines (the 7 smallest of the 19, not in this wave's 12); 47 unwrap (all in
  `fake_core.rs`) + 22 expect. Repo-wide ratchet `rust-file-lines-over-1000` 118 / 136.

## Decisions
- Splits keep the parent file and add Rust 2018 submodules beside it; moved public items are re-exported from the
  parent, so every `crate::...` and `goat2_*::...` path resolves as before. Inline test modules moved verbatim into
  `tests.rs` / `*_tests.rs` files; no assertion or expected value changed.
- `call_pipeline.rs`: 55 `serde_json::from_value(args.clone()).expect("decoded")` after validation became a typed
  decode helper that returns the stage's existing invalid response; a new test drives a malformed
  `workspace.read` argument through it (it panicked before).
- Lock poisoning in `goat2-host-terminal` and `goat2-host-assets` recovers the guard
  (`PoisonError::into_inner`); serialization errors there propagate instead of panicking.
- `goat2-mesh` `live_heads_hash`: the head length saturates at `u32::MAX` instead of panicking. Every head that fits a
  mesh frame hashes byte-identically, so the wire hash is unchanged.
- Kept (22, each an invariant fixed at build time, where a fallback would hide a programming error and any break
  fails every test that touches it): 12 constant regex literals (`skills_mcp.rs` 5, `html_render/scan.rs` 3,
  `tool_output.rs` 2, `artifact_snapshot/published.rs` 1, `files/search.rs` 1); 6 lookups of `surface.call` /
  `surface.describe` in the registry compiled into the binary (`describe.rs` 2, `remote_mcp_policy.rs` 2,
  `server_handler.rs` 2); 2 `serde_json::Value` pretty-prints in the contracts code generator
  (`codegen/fixtures.rs`, `codegen/schemas.rs`); the literal `SecretHandle::new("iphone.passcode")` in
  `goat2-phone` `guards/vault.rs`; `serde_json::to_vec` of a plain `LiveHead` struct in `live_heads.rs`.
- Path-based checks follow the moved code: `scripts/lib/unwired-seams.ts` reads the production files under the phone
  `adapter/` and `engine/` folders (with a test), and the `phone-wire-rules` parity domain in
  `scripts/surface-parity.json` also watches `machine/host.rs`. The commit carries a `Parity-Waiver` because no
  wire rule changed.
- `scripts/ratchets.json` is not lowered here (out of this lane's boundary); `node scripts/check-ratchets.ts --lower`
  can lock the gain later.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_wave-d-rust-hygiene-2` | Wave D lead | integration of five sub-lanes | see PR (2026-12-11) |

## Verification Proofs
Observed on code head `e3ea40a5f26` (macOS arm64, 1-minute load below the core count for each cargo run):
- `cargo fmt --check` for the eight crates -> exit 0.
- `cargo clippy -p <eight crates> --all-targets -- -D warnings` -> exit 0.
- `RUST_TEST_THREADS=4 cargo test -p <eight crates>` -> exit 0; 157 test binaries, 1733 passed, 0 failed, 3 ignored
  (all three ignored on the base already with a reason: real FSEvents delivery, herdr-core binaries).
  `generated_artifacts_are_current` (`crates/goat2-contracts/tests/generated.rs`) passed: the split code generator
  writes byte-identical TypeScript and fixtures.
- `cargo check --workspace --all-targets` -> exit 0 (every dependent of the moved items still compiles).
- `pnpm check:ratchets` -> exit 0; `rust-file-lines-over-1000` 118 / 136, MCP catalog in sync, unwired seams
  phone-command-wiring 0 / 0.
- `node scripts/check-surface-parity.ts` -> 0 findings (phone-wire-rules waived by the commit trailer).
- `node --test scripts/lib/unwired-seams.test.ts` -> 11 passed, 0 failed.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings; `git diff --check origin/goat2` -> clean.
- Independent review: Codex `gpt-6.1-terra` (high), round 1 on `e3ea40a5f26` -> no P0/P1.
- NOT RUN: goat2-host-device tests (not touched; not run on this machine by owner rule); the 3 ignored tests above;
  full CI `lane=full` (batch-only by policy); post-merge run on Linux/Windows.
