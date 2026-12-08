# Split service/systemd.rs into topic modules (PART_HOT W3)

## Goal
`crates/goat2-host-service/src/service/systemd.rs` (4,239 lines, one of the last production Rust files
over 4,000 lines) becomes a module root plus topic submodules, every production file under 1,000 lines,
with no behavior change, no public API change and the same tests under the same names.

## Baseline & Audit Evidence
- Baseline `c31eb00a89` (origin/goat2, includes #4536). Observed: 4,239 lines, of which lines 1-1916 are
  production and 1917-4239 are the Linux-only `mod tests`.
- Observed: `cargo test -p goat2-host-service -- --list` lists 473 tests, 60 under `service::systemd::tests::`.
- Observed: no ratchet, allowlist or spawn-guard entry names `service/systemd.rs` by path
  (`rg 'service/systemd' scripts crates`). The ratchet skips `tests.rs` and `*_tests.rs`
  (`isProductionRust` in `scripts/lib/ratchet-source.ts`).
- Observed: `review1_unit_mode_is_0644_even_with_zero_umask` re-runs the test binary with its full path
  `service::systemd::tests::...`, and `crates/goat2-host-service/src/lib.rs` documents that this path stays.

## Decisions
- `systemd.rs` stays the module root with the public surface: `ServiceCommand`, `parse_args`,
  `RunError`, `Output`, `ManagerRunner`, `ProcessRunner`, `dispatch`, plus re-exports of `update`
  (`pub`), `ManagerEnv`/`property_value`/`user_manager_env` (`pub(crate)`) and `bad_binary`
  (`pub(super)`), so every outside path (`config.rs`, `update.rs`, `launchd.rs`, `windows.rs`,
  `auto_update.rs`, `service.rs`) is unchanged.
- Submodules: `context.rs` (`Context` and the loaded-unit checks, 617 lines), `manager.rs` (unit
  grammar, systemd version floor, user manager env, service account, unit folder, 338), `update.rs`
  (update and rollback, 470), `unit_file.rs` (atomic unit replace/remove, 177), `execute.rs` (install,
  restart, uninstall, 161). Siblings share items through `pub(super)` and glob imports of the root.
- The test module moves whole into `systemd/tests.rs` (2,314 lines, outside the ratchet) so every test
  keeps its `service::systemd::tests::<name>` path; splitting it would rename tests and the re-exec path.
- `scripts/ratchets.json` is not changed (parallel split lanes land at the same time); the ratchet only
  shows the drop.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_r16_split_service_systemd` | r16 split lane | this split | tip in the lane report (2026-12-08) |

## Verification Proofs
On the branch, observed:
- Line-multiset comparison of the original file against the new files, ignoring indentation and the added
  visibility prefixes: the only differences are rustfmt rewraps, module wiring and `super::home()` becoming
  `super::super::home()` in `manager.rs` (the same function, one module deeper).
- `cargo fmt --check` -> ok.
- `cargo clippy -p goat2-host-service -p goat2-host --all-targets -- -D warnings` -> ok.
- `cargo test -p goat2-host-service -- --list` -> 473 tests, identical to the baseline list (`diff` empty).
- `cargo test -p goat2-host-service` -> 472 passed, 0 failed, 1 ignored (the pre-existing live fleet test).
- `pnpm run check:ratchets` -> `rust-file-lines-over-1000` 243 / 244 (244 / 244 on the baseline).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- NOT RUN: macOS and Windows builds (the moved code keeps its `cfg` gates; host changes get a post-merge
  run on the other OS per the review rules).

## Open Gaps
- None for the split. The PR waits for the coordinator to lift the release freeze.
