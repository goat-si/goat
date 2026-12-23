# Disk hygiene: loop state and mobile build output

## Goal
A finished worktree is reclaimed even when an agent loop left its state behind, and SwiftPM and Gradle output no longer
piles up in idle worktrees.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `b21d0672ec5` (2026-12-23).

- Reported (disk cleanup thread, 2026-12-23): untracked `.codexclaw/` and `devlog/` kept merged worktrees dirty, so
  `worktreeOnMerge` and `scripts/sweep-lane.sh` refused them. SwiftPM `.build` took 3-5 GiB in each iOS worktree.
- Observed: `scripts/sweep-lane.sh:91` refused any untracked file, and `:117` piped `lsof` into `grep -q` under
  `pipefail`, which can turn a match into "nothing is running". No command removed build output on its own.

## Decisions
- (owner) No shared SwiftPM `--scratch-path`: lock contention and output mixed between branches.
- (owner) `shutdown all` is gone from the guidance. One live QA simulator is never erased or shut down automatically.
- (lane) `--build-output` covers every GOAT-managed worktree of this repository, not only `goat2_*` lanes, because it
  keeps the worktree and removes only ignored files. Idle means unlocked, no process inside, no change for two hours.
- (lane) Loop state that contains a nested repository or worktree, or a staged file, still counts as work.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `chore/disk-hygiene-sweep` | Disk hygiene lane | Ignore rules, guidance, sweep script | see the PR (2026-12-23) |

## Verification Proofs
- `bash scripts/test-sweep-lane.sh <baseline script>`: 28 checks fail. With the new script all 103 pass.
- NOT RUN: a real reclaim, `simctl erase`, `simctl shutdown` and `scripts/device-real-e2e.sh` on a simulator.

## Open Gaps
- Whole-worktree removal still refuses worktrees of a bare repository. `--build-output` accepts them.
