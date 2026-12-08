# Landing

Rules: `AGENTS.md` "Landing and review (owner 2026-12-07)" and "Landing speed"; procedure and desk detail:
`docs/operations/landing-speed.md`, `docs/lanes/PART1.md` "Fast merge" and "Merge v4". `AGENTS.md` wins.

## A PR (default)

Squash-merge each PR as soon as fast CI is green on its exact head:
`gh pr merge --squash --match-head-commit <head>`. No batch train branches. Merge only with the authority to merge;
a lane without it reports READY instead. Never force-push `goat2`.

## A lane that cannot open PRs

Push the branch and send READY with branch, head, title and body; the coordinator opens and lands it:

```text
READY goat2_<branch> @ <full sha>
what: <one line; becomes the squash message>
review: <reviewer> APPROVE @ <sha>   (or: light check / none, docs-only)
depends on: <goat2_<other>@<sha> | none>
touches: <crates> | ts | docs | manifests | contracts
local gate: <command> -> <result> on <host> at goat2 <sha>
waivers: <test names | none>
risk: <one line | none>
```

## Coordinator gate and desks

The 2026-12-07 rule replaced the 2026-12-04 batch trains: do not run `scripts/lane-merge.sh --batch` trains or build
train branches. `scripts/lane-merge.sh` is a landing tool, not a check: without `--precheck` it squashes the branch,
pushes `goat2` and force-with-lease replants the lane branch. Never run it on a PR branch (PR branches are never
force-pushed); a PR lands only through the exact-head squash merge above. Only a coordinator with landing authority
runs it. To check a branch before READY, run the checks from [build and test](build-and-test.md).

When READY branches go to a landing desk, route them by what they touch:

| Change | Desk |
|---|---|
| Rust touching `crates/goat2-host/`, `crates/goat2-contracts/`, root `Cargo.toml`, a new or bumped external crate in `Cargo.lock`, `.github/workflows/`, `scripts/lane-merge.sh`, `rust-toolchain.toml` or `crates/goat2-host-core/src/core/{actor,commands,mcp_ops}.rs` | host/contracts desk |
| any other Rust, Pen-only branches, a crate-local in-workspace path dependency | crates desk |
| a branch stacked on another | its parent's desk |

Desks push `goat2` with a plain push; a rejected push means re-squash and re-gate, never a force-push. A slice that
makes a check stricter lands after the slice that makes every machine pass it.

## Reports

- A P1 fixed after review round 2 lands with `P1 <title>: fixed red-first, coordinator-verified, not re-reviewed` in
  the squash message. An open P1 never lands.
- Report only READY, LANDED (squash SHA), BLOCKED (the one thing needed) or done (a verdict per row).
- During a merge wave the coordinator dispatches full CI on the `goat2` tip from time to time
  (`scripts/ci-full.sh <sha>`), never per PR.
