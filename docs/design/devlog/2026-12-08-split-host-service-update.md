# Split goat2-host-service update.rs (PART_HOT W3, R21)

## Goal
Split `crates/goat2-host-service/src/update.rs` (3,931 lines at `c31eb00a89`) into topic submodules so no
production file in it is over 1,000 lines, with zero behavior change, zero public API change and an unchanged
test list. `service/systemd.rs` is out of scope (split in parallel, R16).

## Baseline & Audit Evidence
- Baseline `origin/goat2` `c31eb00a89` (observed): `update.rs` 3,931 lines; 36 `#[test]` in it;
  `cargo test -p goat2-host-service -- --list` 473 entries; `rust-file-lines-over-1000` 244/244.
- No script, ratchet or allowlist names `update.rs` by path (observed, `rg` over `scripts/`); one code comment
  in `crates/goat2-host-service/src/service/auto_update.rs` did and now names `update/run.rs`.
- Callers use `crate::update::…` / `goat2_host_service::update::…` (inferred from reading code), so every
  item stays reachable at the same path.

## Decisions
- Contiguous line ranges moved verbatim: `update/stage.rs` (staging, checksums, unpacking), `update/publish.rs`
  (publish a version, launcher switching), `update/signature.rs` (Ed25519 key/signature checks),
  `update/release.rs` (curl hops, download, `stage_and_publish`), `update/run.rs` (`run`, deadlines, go file,
  unmanaged restart). `update.rs` keeps `Options` and `validate_release_base_url`.
- Each submodule `use super::*;`; formerly private items are `pub(super)`; `update.rs` re-exports with
  `pub use <mod>::*;` so nothing widens beyond the `update` subtree.
- Test modules moved as files (`update/tests.rs`, `update/unmanaged_tests.rs`) under the same module names, so
  test paths are unchanged; the nested `pq_stage_tests`/`release_tests` now resolve without `#[path]`.

## Branches & Commits
- `goat2_r21_split_service_update`, first commit `f434b04ea4` (on `c31eb00a89`).

## Verification
Observed on `f434b04ea4`:
- `cargo fmt --check`: ok.
- `cargo clippy -p goat2-host-service -p goat2-host --all-targets -- -D warnings`: ok.
- `cargo test -p goat2-host-service`: 472 passed, 1 ignored, 0 failed; `-- --list` identical to baseline (473).
- `pnpm run check:ratchets`: ok, `rust-file-lines-over-1000` 243/244 (ceiling left unchanged on purpose).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Whitespace-insensitive comparison of old vs moved code: only rustfmt reflow (wrapped signatures after
  `pub(super)`, rejoined lines in tests).

NOT RUN: Windows/macOS builds of the cfg-gated launcher code (moved unchanged; Linux CI covers the rest).

## Open
- PR to `goat2` waits for the coordinator to lift the release freeze.

## Review
- Codex gpt-6.1-terra xhigh on `f434b04ea4` (reported by the reviewer): PASS, no P0/P1/P2. P3: `std::any::type_name` of
  `Stage`/`StagedRelease` now names the submodule; no code in the workspace reads it (observed, `rg type_name`), fix forward not needed.
