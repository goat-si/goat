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

### Merge with goat2, 2026-12-27

- Merged `origin/goat2` `0ce2afeb5d`. None of this change was on goat2 yet.
- goat2 retired the React Native app (#7118), so `scripts/mobile-dev-client.ts` and
  `docs/operations/mobile-testflight-goat2.md` stay deleted, and `.agents/skills/test-goat-mobile/SKILL.md` keeps
  goat2's native build section. Both sweep scripts are unchanged by the merge.
- `bash scripts/test-sweep-lane.sh` also passes on Linux, with goat2's sweep script failing the new checks.

### Review fixes, 2026-12-27

An independent review of the merge found four gaps in this change. The sweep fixes have checks in
`scripts/test-sweep-lane.sh` that failed before them.

- `--build-output` refuses a build folder that contains a git repository, such as a dependency checkout with edits.
  A bare repository counts too, there and in the root loop state folders.
- It trusts the `lsof` list only when this script is in it.
- It repeats the folder and process checks before each of the three folders, so a process that starts during a removal
  keeps the rest.
- `scripts/device-real-e2e.sh` shuts a simulator down only when its own `simctl boot` succeeded. Before, a failed
  device list counted as "not booted". Any boot error other than an already booted simulator stops the run.

## Open Gaps
- `lsof` without root does not show another user's processes. The two idle hours are the only guard against those.
- Whole-worktree removal still refuses worktrees of a bare repository. `--build-output` accepts them.
