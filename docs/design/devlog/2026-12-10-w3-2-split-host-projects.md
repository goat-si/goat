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
| goat2_w3-2-split-host-projects | W3-2 lane | this split | PENDING_HEAD (2026-12-10), pushed, PR not opened |

## Verification Proofs
PENDING_PROOFS

## Open Gaps
- NOT RUN: macOS and Windows builds (only Linux here); full CI (`scripts/ci-full.sh`).
