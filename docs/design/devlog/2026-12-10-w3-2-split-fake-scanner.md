# PART_HOT W3-2: split engine/fake.rs and usage_ledger/scanner.rs

## Goal
Bring the two largest non-ACP files in `goat2-host-engines` under 1,000 lines each as private
submodules, with no behavior change and every public and crate item at its old path.

## Baseline & Audit Evidence
Baseline `origin/goat2` 1872e30532 (the lane started from 7aa38282fb; the rebase onto 1872e30532 was
clean). Observed: `crates/goat2-host-engines/src/engine/fake.rs` 2,395 lines and
`crates/goat2-host-engines/src/providers/usage_ledger/scanner.rs` 2,100 lines. Observed:
`scripts/lib/ratchets.ts` exempted the exact path `engine/fake.rs` from the raw engine-cwd ratchet
as a test fixture. No other script, `include_str!` or `#[path]` names either file; older lane
docs and `docs/PROVENANCE.md` mention them as dated records.

## Decisions
- fake: `fake/mod.rs` keeps the types, shared state, reply helpers and hold guards;
  `control.rs` (`impl FakeEngine`), `factory.rs` (`impl EngineFactory`), `session.rs`
  (`impl EngineSession`). `super::` paths in moved code became `crate::engine::`.
- scanner: `mod.rs` (shared types, `scan_all*`), `discover.rs`, `read.rs`, `parse.rs`.
  Functions called across the new files are `pub(super)`; `extract_file_identity` is
  `pub(in crate::providers::usage_ledger)` re-exported `pub(super)`; public field readers are
  re-exported at `scanner::`.
- ratchets.ts: the fake fixture exemption matches the `engine/fake/` prefix (same meaning).
  `scripts/ratchets.json` untouched.
- Doc links that depended on imports the split made unused are written with full paths.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_w3-2-split-fake-scanner | W3-2 lane | this split, PR #4981 | c37ada43d4 (2026-12-10), open |

## Verification Proofs
On c37ada43d4 (observed): `cargo test -p goat2-host-engines` 147 + 1 passed, 0 failed;
`cargo clippy -p goat2-host-engines --tests -- -D warnings` clean; `cargo fmt --all --check` clean;
`pnpm check:ratchets` pass; `python3 scripts/v1-lift.py --check` 0 problems;
`node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings; rustdoc with broken intra-doc
links denied reports none in the split files. On 2a339ef268 (doc comments changed since):
`cargo check --workspace --all-targets --locked` clean. A line-level comparison of non-import lines
against `origin/goat2` showed only the path and visibility edits above.
Reviews (reported, Codex gpt-6.1-terra xhigh): A-Gate PASS and C-Gate PASS, no P0/P1, on 047c81167c.
NOT RUN: full CI (`scripts/ci-full.sh`), other-OS run.

## Open Gaps
- Pre-existing broken doc links in `usage_ledger/fleet.rs` and `usage_ledger/ledger_db_import.rs`
  (outside this lane's scope).
