---
name: goat2-dev
description: "Develop GOAT 2 (Rust host + TypeScript/React UI on the goat2 branch of goat-si/goat): build and test a change at the right depth, keep builds small, lift behaviour from GOAT 1, land a branch (self-land or landing desk), and cut a release. Use when editing, testing, reviewing, landing or releasing goat2 code. Not for operating a running GOAT app."
---

# Developing GOAT 2

This skill covers **changing** GOAT 2. The repository's `AGENTS.md` holds the binding rules (disk, caches,
review, secrets); `docs/lanes/PART1.md` and `docs/operations/landing-speed.md` hold the merge procedure. This skill
puts them in task order and links the detail. Where they differ, `AGENTS.md` wins.

## Start a change

1. Work in your own worktree of `goat2`, made from a fresh `origin/goat2` (never the shared merge checkout).
2. Run `scripts/disk-preflight.sh` before any heavy build; it refuses below 40 GB free.
3. For any UI change (`apps/web`, `apps/desktop`, `apps/mobile`), read root [`DESIGN.md`](../DESIGN.md) and [design system](references/08_design_system.md) first.
4. Read GOAT 1 first: whatever GOAT 1 already does, lift it ([GOAT 1 lifts](references/03_v1_lift.md)).
5. Prove a fix red-first: a test that fails on the old code and passes with the fix.

## Pick the task

| Task | Start | Detail |
|---|---|---|
| Build and test a change at the right depth | `cargo test -p <crate>`, `pnpm -r typecheck`, `pnpm check:ratchets` | [build and test](references/01_build_and_test.md) |
| Prepare a pull request | PR template, focused checks and UI evidence | [pull requests](references/09_pull_requests.md) |
| Land a branch | docs/TS: `scripts/lane-merge.sh`; Rust: READY to a landing desk | [landing](references/02_landing.md) |
| Port GOAT 1 behaviour | pinned GOAT 1 commit, `docs/PROVENANCE.md`, `scripts/v1-lift.d/` | [GOAT 1 lifts](references/03_v1_lift.md) |
| Cut a Nightly or stable release | `node scripts/goat2-release.ts --check-only` | [release](references/04_release.md) |
| Free disk, refresh an old checkout | `scripts/sweep-lane.sh --list`, `kache clean --dry-run` | [cleanup](references/05_cleanup.md) |
| Set up a build machine (kache, Go) | `scripts/dev-machine-check.sh` | [machine setup](references/06_machine_setup.md) |
| Build or review UI surfaces | Root [`DESIGN.md`](../DESIGN.md), `pnpm check:ratchets` | [design system](references/08_design_system.md) |

## Always

- Never print process command lines, environments or git remote URLs in tool output; each can hold a credential.
- Report what ran: a `NOT RUN:` line for every check you skipped.
- Review by risk: full review for store/log, secrets, mesh/Pen, computer use, keyed MCP, process/sandbox and
  contracts; a light check for UI, tests and docs. At most two rounds; only P0/P1 block.
