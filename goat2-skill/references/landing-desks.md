# Landing desks

Rules: goat2 AGENTS.md "Review rules" and "Landing speed". Train procedure, READY block
and bisect: landing-speed.md (goat2 repo `docs/operations/landing-speed.md`) sections 2-6. This page is the checklist.

## Lane: where to send READY

1. Docs-only or TS-only: land it yourself with `scripts/lane-merge.sh` after its light check (landing-speed.md
   section 2). Report `LANDED <sha>`.
2. Rust or Pen: list your changed paths (`git diff --name-only origin/goat2...HEAD`).
   - Any path under `crates/goat2-host/`, `crates/goat2-contracts/` (or regenerated `packages/contracts-rs/`),
     `.github/workflows/`, `scripts/lane-merge.sh`, `rust-toolchain.toml`,
     `crates/goat2-host-core/src/core/{actor,commands,mcp_ops}.rs`, the root `Cargo.toml`, or a `Cargo.lock` change
     that adds, removes or bumps an external package: **Desk A (mac-studio)**. Workflows and `lane-merge.sh` go as a
     train of one.
   - Everything else, including Pen-only (`pen/`) branches, `goat2-host-*` and other crates, crate-local
     `Cargo.toml` edits and the one `Cargo.lock` line an in-workspace path dependency adds: **Desk B (macmini)**.
   - Both: Desk A. A stacked branch goes to the desk that takes its parent, in the same or a later train.
3. Send the READY block (landing-speed.md section 3) to that desk's thread with `thread.send`, then end.
4. If the desk hands the branch back (conflict, red squash): fix, push, send a new READY. If you cannot continue, report
   `BLOCKED <reason and what you need>`.

## Bot-owned files

A separate bot coordinator runs these paths with its own hosts: `apps/web/src/bot-home/`, `apps/web/src/settings/bot/`,
`apps/mobile/src/features/goat-bot/`, `crates/goat2-control/`, `crates/goat2-host-core/src/bot/`,
`crates/goat2-host-channels/`, `crates/goat2-host-core/src/scheduled_tasks/`. A lane that needs to change one of
them sends the bot coordinator the file list and the hunk first and rebases on its landings.

## Desk: one train

1. Take the waiting READYs for your paths, at most 6. At most one contract-first slice per train; order as in
   landing-speed.md section 4.2. A slice that makes a check stricter (for example `dev-machine-check.sh` refusing a
   missing kache wrapper) lands only after the slice that makes the fleet pass it, or every preflight on the fleet
   starts failing.
2. Taking a branch from the other desk's queue: tell that desk first.
3. Run `scripts/disk-preflight.sh`, then
   `scripts/lane-merge.sh --batch goat2_<a>@<sha> "<what a>" goat2_<b>@<sha> "<what b>" ...`.
   It squashes, gates once, fetches, rebases, re-gates only when the new commits share paths, manifests or contracts
   with the train, and pushes plain (the push is the lock). Never force-push.
4. Manual fallback only: `git fetch -q origin goat2` right before the push, then
   `git diff --name-only <BASE>..origin/goat2`. If a listed path is in a crate the train touches, a manifest or contracts,
   re-gate on the new base; otherwise rebase and push. A rejected push means re-squash and re-gate.
5. Tell each lane its squash SHA. Do not wait for CI before the next train.

## Go for the Pen gates

`crates/goat2-host/tests/seam_contracts.rs` runs `go test ./internal/cli` inside `pen/`, and `lane-merge.sh` runs the
Pen gate when `pen/` changes. `pen/go.mod` pins the Go version (1.26.0 at `cd129e0b25`). Installing Go is the owner's
job (goat2 AGENTS.md section 9). If a gate shell does not find `go` on a host that has it (macmini: `/usr/local/go`), prefix
that one command with `PATH=/usr/local/go/bin:$PATH`; never edit profiles and never skip `seam_contracts` there.

## Squash message lines

- Round-2 P1, fixed red-first on the same branch:
  `P1 <short title>: fixed red-first, coordinator-verified, not re-reviewed (<git diff --stat summary>)`.
  An open P1 never lands.
- Go waiver, only on a gate host without Go and only when the train touches neither `pen/` nor
  `crates/goat2-mesh/`:
  `waived on <host>: goat2-host seam_contracts::configured_entitlement_room_is_compared_to_signed_room (no Go)`.

## Reports

| Report | When | Example |
|---|---|---|
| READY | review approved the exact head, branch pushed | landing-speed.md section 3 block |
| LANDED | your squash is on `origin/goat2` | `LANDED goat2_<lane> @ <squash sha>` |
| BLOCKED | you cannot continue without someone else | `BLOCKED goat2_<lane>: <reason>; needs <the one decision or fact>` |
| done | a lane with nothing to land ends | `done goat2_<lane>` plus a per-row verdict table |

No progress or waiting messages, and no repeated READY for an unchanged head. A question for a coordinator on another
machine goes through `origin.report` with `needs_input`, or `thread.send` to its thread. `decision.request` stays on
its own machine (`decision.answer` has no host).
