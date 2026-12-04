---
name: goatv2
description: "Operating rules for building GOAT 2 (Rust host + TypeScript UI rewrite of GOAT): lifting from GOAT v1, dispatching lanes across the fleet, landing desks and trains, fleet hosts and kache, disk cleanup, Nightly/TestFlight releases, answering lane questions as design owner, and keeping the private PRD site and Paper boards in sync. Use for any GOAT 2 / goat2 / lane / desk / train / fleet / release / goat2-design PRD / GOAT 2 Paper work. Triggers: goat2, GOAT 2, goatv2, 레인, 데스크, 트레인, 착륙, 배포, 나이틀리, 릴리스, kache, 디스크, 정리, Part 1, goat2-design, PRD 업데이트, 봇 홈 Paper."
---

# GOAT 2

One skill for GOAT 2 work. This folder is the source: `goat2-skill/` on the `goat2` branch of `goat-si/goat`
(the owner's `~/.codex/skills/goatv2` links to it). Edit it there, in one docs-only commit.

**Rule above everything: lift from GOAT v1 first, from its actual source code.** Whatever can be carried over from
v1 (`~/Developer/goat` `origin/dev`: components, types, algorithms, copy, icons, tokens, tests) is carried over; new
code only where v1 has nothing usable or a written GOAT 2 decision differs. Read v1 at a pinned commit
(`~/Developer/goat_v1_ref`, detached at `916b5ccc1b2`), cite `file:line @ <sha>`, record every lift in
`docs/PROVENANCE.md` and its hash in `scripts/v1-lift.d/`.

Pick the reference for the job:

| Job | Read |
|---|---|
| Where code, PRD, Paper, Dev app and decisions live; fixed stack choices | [where-things-live](references/where-things-live.md) |
| Launch or steer a lane, write a lane brief, pick a model and host, coordinator rules | [dispatch](references/dispatch.md) |
| Send READY, run Desk A / Desk B, build a train, round-2 P1s, Go waiver, bot-owned files, report formats | [landing-desks](references/landing-desks.md) |
| Which host does what; OS, disk, Go, kache state; kache on the cloud VMs | [fleet-hosts](references/fleet-hosts.md) |
| Free disk on a host; refresh a long-lived checkout before ops scripts | [cleanup](references/cleanup.md) |
| Nightly, stable or TestFlight release | [release-checklist](references/release-checklist.md) |
| Answer a lane question as design owner; PRD edits and deploy; Paper boards | [design-owner](references/design-owner.md) |

Always:

- Lanes start from `origin/goat2` in a GOAT-managed worktree, run under cxc-loop, prove fixes red-first, and report only
  READY, LANDED (squash SHA), BLOCKED (the one thing needed) or done (per-row verdict table).
- Review by risk, at most two rounds; only P0/P1 block; a round-2 P1 fix is coordinator-verified, not re-reviewed.
- Never print process command lines, environments or git remote URLs (`git remote -v`). If one leaks, say where,
  never the value, so the owner can rotate it.
- No heavy builds, load proofs or flake proofs on the owner's daily Mac.
- A Nightly is one fixed SHA; other lanes keep landing while it is cut.
- Every lane brief names this skill (`goat2-skill/SKILL.md`) and the repo's `AGENTS.md`.
