# Split goat2-host-core cua/desk.rs into topic modules (R9-SPLIT-CUA-DESK)

## Goal
Split `crates/goat2-host-core/src/cua/desk.rs` (4350 lines; about 1545 production lines plus a 2800-line
`#[cfg(test)] mod tests`) into cohesive submodules under `crates/goat2-host-core/src/cua/desk/` with zero
behavior change, every production file under 1000 lines (PART_HOT W3 continuation).

## Baseline & Audit Evidence
- Baseline `origin/goat2` `8051f3b8a5` (observed): `desk.rs` 4350 lines; tests also `include!` the sibling
  `desk_mention_tests.rs` (519 lines).
- Observed: `cargo test -p goat2-host-core --lib -- --list` lists 1386 tests (31 in `cua::desk::tests`).
- Observed: no script or check reads the file by path; `docs/parity/computer-use-engine.md` names it as the place
  approvals open (updated to `cua/desk/`).

## Decisions
- Lines moved verbatim by original line range; doc comments and attributes travel with their item. Layout:
  `desk.rs` (module docs, `DeskAuditState`, `HostDesk`, `DeskEvents` selector, `DeskError`, re-exports),
  `attach.rs` (attach, audit, revoke and emergency stop on `HostDesk`), `ids.rs` (request ids, attempts, the app
  each request names), `log_reads.rs` (always-allowed, person-started and mentioned apps, request state),
  `open.rs` (opening requests), `approval.rs` (`impl ApprovalDesk for HostDesk`).
- Tests: `desk/tests.rs` keeps the helpers and `include!`s topic chunks (`view`, `audit`, `revoke_e2e`,
  `request_log`, `full_access`, `person_run`, `mention` `_tests.rs`), so it stays one `mod tests` and every
  test keeps its `cua::desk::tests::*` path. `desk_mention_tests.rs` moved to `desk/mention_tests.rs`.
- Public functions stay at `crate::cua::desk::*` through `pub use`. Items private to the old file and reached
  across siblings are `pub(super)` (reach: `desk` and its descendants, the old file boundary); `super::` paths to
  other `cua` modules became `crate::cua::` (same items).
- The moved test sleeps, wall-clock checks and two `too_many_arguments` allows carry
  `discipline-allow: <rule> moved unchanged from cua/desk.rs` markers (the W3 precedent).
- `rust-file-lines-over-1000` ceiling left at 244 (parallel R6/R7/R8 splits land around the same time).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_r9_split_cua_desk` | r9 split-cua-desk lane | cua/desk.rs module split | code head `ddee010766` (2026-12-08), not landed (release freeze) |

## Verification Proofs
Observed on code head `ddee010766` (macOS arm64):
- `cargo test -p goat2-host-core --lib -- --list` before and after: identical (1386 tests, same names).
- `cargo test -p goat2-host-core` (two full runs): 1382 passed, 1 failed, 3 ignored each; all 31 `cua::desk::tests`
  passed both times. The failure was a different untouched timing test each run
  (`channels::slack_runtime::tests::shutdown_during_the_restart_delay_never_starts_the_bridge_again`, then
  `scheduled_tasks::cadence_tests::ticker_loop_backs_off_on_claim_error_and_empty_due_claim_and_wakes_on_notify_or_shutdown`),
  each 5/5 green alone; the Mac ran other lanes' builds (load about 7).
- `cargo clippy -p goat2-host-core -p goat2-host --all-targets -- -D warnings` -> exit 0; `cargo fmt --check` -> exit 0.
- `cargo rustdoc -p goat2-host-core --lib -- --document-private-items` -> exit 0, no warning in `src/cua/desk`.
- `pnpm run check:ratchets` -> exit 0, `rust-file-lines-over-1000` 243 / 244.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- Line-multiset comparison of the original files against the new tree (whitespace, `pub(super) ` and the
  `crate::cua::` rewrite normalized): residual is only `use`/`mod`/`include!` lines, headers and two rustfmt rewraps.
- Independent review (Codex gpt-6.1-terra, xhigh): APPROVE, no P0/P1; its one P3 (parity doc path) is fixed.

NOT RUN: Windows and Linux builds; `cargo test --workspace`; load flake proofs of the two unrelated timing tests.

## Open Gaps
- P3 (pre-existing, unrelated): the two timing tests above can fail under parallel build load.
