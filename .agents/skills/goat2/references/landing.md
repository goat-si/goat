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

## Desk gate with `scripts/lane-merge.sh`

When the coordinator gates branches locally, `scripts/lane-merge.sh goat2_<branch> "<what; review>"` lands one docs
or TypeScript branch, and `scripts/lane-merge.sh --batch goat2_<a>@<sha> "<what a>" goat2_<b>@<sha> "<what b>"`
squashes up to 6 branches (parents before children, at most one contract-first slice), gates the tip once and
bisects by squash when red. Rust touching `crates/goat2-host/`, `crates/goat2-contracts/`, root `Cargo.toml`, a new or
bumped external crate, `.github/workflows/`, `scripts/lane-merge.sh` or `rust-toolchain.toml` goes through the
host/contracts desk; other Rust and Pen-only branches go through the crates desk. A slice that makes a check stricter
lands after the slice that makes every machine pass it.

## Reports

- A P1 fixed after review round 2 lands with `P1 <title>: fixed red-first, coordinator-verified, not re-reviewed` in
  the squash message. An open P1 never lands.
- Report only READY, LANDED (squash SHA), BLOCKED (the one thing needed) or done (a verdict per row).
- During a merge wave the coordinator dispatches full CI on the `goat2` tip from time to time
  (`scripts/ci-full.sh <sha>`), never per PR.
