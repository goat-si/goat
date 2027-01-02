# Landing

Rules: `AGENTS.md` "Review and landing"; procedure: [landing speed](../../../../docs/operations/landing-speed.md), which
supersedes older lane, desk and local push instructions. Where this page differs, landing speed wins.

## A feature PR (default)

A ready PR needs `PR Fast Gate` and `Repo Ratchets & Bloat Gate` green on its exact head, plus UI evidence when it
applies. It then waits for the coordinator's `ci:train` PR, TypeScript-only PRs included. Send the coordinator READY
with PR number, branch, head, dependencies, review, local results and risk:

```text
READY #<pr> goat2_<branch> @ <full sha>
what: <one line; becomes the squash message>
review: <reviewer> APPROVE @ <sha>   (or: light check / none, docs-only)
depends on: <#<pr>@<sha> | none>
local: <command> -> <result> on <host>
NOT RUN: <check and reason | none>
risk: <one line | none>
```

A lane that cannot open PRs pushes its branch (or hands over a verified bundle) and adds the PR title and body; the
coordinator opens it.

## Direct squash-merge

Only docs-only changes, urgent hotfixes and CI repairs, after every required check passed on the exact head, and only
with the authority to merge: `gh pr merge <pr> --squash --match-head-commit <sha>`.

## Never

- Never rebase or force-push a PR branch, a stacked child or a train; never force-push `goat2`. On a conflict, merge the
  current base into the branch once, resolve and push.
- Never run `scripts/lane-merge.sh` as a check or to land a PR: without `--precheck` it pushes `goat2` itself and
  force-with-lease replants the lane branch. To check a branch, run the checks from [build and test](build-and-test.md).

## Reports

- A P1 fixed after review round 2 lands with `P1 <title>: fixed red-first, coordinator-verified, not re-reviewed` in
  the squash message. An open P1 never lands.
- A slice that makes a check stricter lands after the slice that makes every machine pass it.
- Report only READY, LANDED (squash SHA), BLOCKED (the one thing needed) or done (a verdict per row).
- Full CI on the `goat2` tip (`scripts/ci-full.sh <sha>`) is for a release or a red base, never per PR.
