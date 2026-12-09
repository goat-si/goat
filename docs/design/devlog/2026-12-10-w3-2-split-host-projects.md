# PART_HOT W3-2: split goat2-host-projects clone, service and repository_identity

## Goal
Bring every non-test file over 1,000 lines in `crates/goat2-host-projects/src` under 1,000 lines as
private submodules, with no behavior change, every public and crate item at its old path, the same
tracing targets and the same test names.

## Baseline & Audit Evidence
Baseline `origin/goat2` f521c5a696 (the lane started from 9a7c49acb2; the rebase was clean and no
commit in between touched this crate). Observed non-test files over 1,000 lines:
`projects/clone.rs` 3,027, `projects/service.rs` 1,664, `projects/repository_identity.rs` 1,137.
Test files over 1,000 lines (`clone_tests.rs`, `clone_policy_tests.rs`, `tests.rs`) are out of scope
and unchanged. Observed: `scripts/lib/spawn-guard-allowlist.ts` named `projects/clone.rs` (cap 2);
no other script, `include_str!` or `#[path]` names the three files.

## Decisions
- `clone/`: `mod.rs` (env scrub, `CloneError`, `CloneEffect`, `CloneOptions`, re-exports),
  `progress.rs`, `remote_url.rs` (named so it does not shadow the `url` crate), `destination.rs`
  (destination checks and the claim registry), `spawn.rs` (pinned-folder spawn), `process.rs`
  (settling and supervising one git attempt), `execute.rs` (admit and execute). The inline test
  modules became `redaction_tests.rs`, `env_and_stall_tests.rs` and `spawn_tests.rs`, declared from
  `clone/mod.rs`, so their test paths are unchanged.
- `service/`: `mod.rs` plus `commit.rs`, `create.rs` and `lifecycle.rs`, each an `impl Projects` block.
- `repository_identity/`: `mod.rs`, `remote.rs` (remote URL parsing and identity building),
  `checkout_tests.rs`.
- Items that were private and now cross files are `pub(super)` (same reach). `admit_clone` and
  `clone_repository` are `pub(in crate::projects)`, re-exported `pub(super)` under `cfg(test)`
  (only tests import them). `super::` paths in moved code became `crate::projects::`.
- Moved `tracing::warn!` calls carry `target: "goat2_host_projects::projects::clone"` or
  `"...::service"`, so `GOAT2_LOG` filtering is unchanged.
- `spawn-guard-allowlist.ts`: the key follows the code to `clone/spawn.rs` (same cap). `scripts/ratchets.json`
  untouched.
- Seven moved test sleeps (bounded start polls, ETXTBSY retry backoff, tick pacing) are now in
  `*_tests.rs` paths that `check-discipline.ts` inspects; each has a `discipline-allow` comment with its reason.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_w3-2-split-host-projects | W3-2 lane | this split | ae8d0e87c4 code, tip carries this entry (2026-12-10), pushed, PR not opened |

## Verification Proofs
On ae8d0e87c4 (observed): `cargo test -p goat2-host-projects` 132 passed, 0 failed, 1 ignored (the
same ignored child helper as on the baseline); `cargo test -p goat2-host-projects -- --list` gives the
same 133 test names as f521c5a696; `cargo clippy -p goat2-host-projects --tests -- -D warnings` clean;
`cargo check --workspace --all-targets --locked` clean; `cargo fmt --all --check` clean;
`pnpm check:ratchets` pass (unlocked-spawns-and-pipes 0 / 0); `python3 scripts/v1-lift.py --check` 0
problems; `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings. A line-level comparison against
the three original files showed only imports, module declarations, file headers, visibility, path and
log-target edits. The commit after ae8d0e87c4 changes only this entry.
Review (reported, Codex gpt-6.1-terra xhigh): C-Gate PASS on d9281b97cd (same code as ae8d0e87c4), no
P0/P1/P2/P3; it read the macOS and Windows paths without compiling them.

## Open Gaps
- NOT RUN: macOS and Windows builds (only Linux here); full CI (`scripts/ci-full.sh`).
