# Stacked members in one train

Owner decision, 2026-12-31. Stacked PRs are allowed and one train can land a whole stack.

## Problem

`Verify train constituents` in `.github/workflows/ci.yml` required every member to target the train base, so a stack
of N layers needed N trains, with a retarget and a full recheck between them.

## Decisions

- A member may target the branch of an earlier member. Members are read in manifest order and only accepted ones can
  be a parent, so missing, later and cyclic parents all fail in one check, and every chain ends at the train base.
- Only branches of this repository can be parents or stacked children. Two members on one branch are refused.
- The compare API must report the child as `ahead` of the parent's pinned head.
- The `pull_requests` field of a workflow run shows the PR's **current** base, not the base the run used. PR 8133 shows
  `goat2` on runs from before its retarget, and PR 8107 had no new run for 26 minutes after its retarget. So the
  latest run must also be newer than the last base change of the PR. This applies to every member and closes a gap
  that existed for ordinary trains.
- A force push of the base counts as a base change. Otherwise a parent could be moved back after its child was
  checked, and commits that neither PR was checked for would enter the train.
- The step reads that time through GraphQL and refuses an unreadable reply. The job keeps `contents`,
  `pull-requests` and `actions` read access, and the policy scripts still receive no token.
- A `ci:train` PR cannot be a member. Its checks do not cover later changes to its own members.
- `test-bloat-ratio` summed added test lines over the whole train, so members that each passed failed together. A dry
  run of 20 PRs had 0 findings each and 44 combined. The sum is skipped only after `verifyTrain` has proven that the
  tree equals the declared members. A single PR, stacked children included, keeps the 100-line rule against its own
  base, and every other rule still applies to the train.

## Proof

- Red first: on the old step the retarget case was accepted and the stacked train was refused.
- Removing any one of 17 guards from the step makes `scripts/ci-train-routing.test.ts` fail.
- The GraphQL call was run in Actions with the job's three read permissions, from a temporary branch.
- `scripts/ci-train-routing.test.ts` runs the step from the workflow file for seven accepted trains and every refusal.
- `scripts/check-discipline.test.ts` builds trains from a stack alone and mixed with an independent PR on a moved
  base, and checks the landed content, a missing member and an undeclared change.
- The step was run read-only against open PRs. It accepted 8081, 8082, 8132 and 8107, 8117 and 8119, 8134, and refused
  8082 before 8081 and 8082 alone.
