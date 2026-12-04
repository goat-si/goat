# Landing a branch

Procedure and READY format: `docs/operations/landing-speed.md`; merge rules: `docs/lanes/PART1.md` "Fast merge".

## Who lands it

| Change | Lands it |
|---|---|
| docs or TypeScript only | you: `scripts/lane-merge.sh goat2_<branch> "<what; review>"` after a light check |
| Rust touching `crates/goat2-host/`, `crates/goat2-contracts/`, root `Cargo.toml`, a new or bumped external crate in `Cargo.lock`, `.github/workflows/`, `scripts/lane-merge.sh`, `rust-toolchain.toml` or `crates/goat2-host-core/src/core/{actor,commands,mcp_ops}.rs` | the **host/contracts desk**; workflows and `lane-merge.sh` go as a train of one |
| any other Rust, Pen-only branches, a crate-local in-workspace path dependency | the **crates desk** |

A branch stacked on another goes to its parent's desk. Both desks push `goat2` with a plain push; a rejected push
means re-squash and re-gate. Never force-push `goat2`.

## READY

Send when review approved the exact head and the branch is pushed:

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

## Desk: one train

At most 6 branches, at most one contract-first slice, parents before children:
`scripts/lane-merge.sh --batch goat2_<a>@<sha> "<what a>" goat2_<b>@<sha> "<what b>"`. It squashes, gates the tip
once, and bisects by squash when red. A slice that makes a check stricter lands after the slice that makes every
machine pass it.

## Reviews and reports

- At most two review rounds. A P1 fixed after round 2 lands with
  `P1 <title>: fixed red-first, coordinator-verified, not re-reviewed` in the squash message. An open P1 never lands.
- Report only READY, LANDED (squash SHA), BLOCKED (the one thing needed) or done (a verdict per row).
