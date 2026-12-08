# GOAT 2 skill: one modular routing skill

## Goal
Agents working on GOAT 2 load one skill, `.agents/skills/goat2/`, whose `SKILL.md` routes each task (build and
test, pull requests, landing, GOAT 1 lifts, release, cleanup, machine setup, UI design system, wiring check) to one
reference module. The two older copies, `goat2-skill/` (skill `goat2-dev`) and `.agents/skills/goat2-design/`,
are gone and no repository link points at them.

## Baseline & Audit Evidence
Baseline `origin/goat2` at `324369849ad`. Observed by reading the tree at that commit:

- `goat2-skill/` lived outside every workspace skill root the host scans (`crates/goat2-host-skills/src/skills/mod.rs`
  `WORKSPACE_SKILL_REL_DIRS`), so only `.agents/skills/goat2-design` was discovered as a workspace skill.
- The design rules were written twice, in `.agents/skills/goat2-design/SKILL.md` and
  `goat2-skill/references/08_design_system.md`.
- Path references: `AGENTS.md`, `CONTRIBUTING.md`, `DESIGN.md`, `docs/DESIGN.md`,
  `docs/design/ux-bug-audit-plan.md`, `apps/web/README.md` and the `RUST_FREE` pattern in `scripts/lane-merge.sh`.
  Every other `goat2-design` mention names the private PRD repository and was left alone.
- No crate reads `.agents/skills/` of the repository at build time (`include_str!` search over `crates/`).

## Decisions
- One skill named `goat2` in the discovered root, modelled on the cxc dev-design hub: a routing table, house
  defaults, a four-layer wiring check and "Done means"; one module per task.
- `design-system.md` merges both design checklists (union of their rules); `DESIGN.md` stays the canonical spec.
- `pull-requests.md` and `landing.md` follow the newer `AGENTS.md` rules (owner 2026-12-07 squash on green fast
  CI, owner 2026-12-08 mobile simulator screenshot); desk trains stay documented for the coordinator's gate.
- `RUST_FREE` lists `\.agents/skills/` in place of `goat2-skill/`, so a skill-only change keeps a Rust gate pass.
- `apps/web/README.md` gets its one link updated: it is a document pointing at the skill path, and leaving it would
  leave a dead link.
- Review round 1 (Codex gpt-6.1-terra xhigh, 2026-12-09): FAIL on one P1, `landing.md` still taught batch trains
  against the 2026-12-07 rule; fixed, and the desk routing it listed as dropped (host-core actor/commands/mcp_ops,
  stacked branches, plain push with re-squash) was restored. Round 2: that P1 resolved; new P1, `landing.md` called
  `scripts/lane-merge.sh` a local gate although it pushes `goat2` and force-with-lease replants the lane branch
  (`scripts/lane-merge.sh` `push_goat2` and the replant step). Fixed after round 2: the module now names it a
  landing tool that is never run on a PR branch. Coordinator-verified, not re-reviewed (two-round cap).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_unify_modular_routing_skill` | skill unification lane | skills, docs links, `RUST_FREE` | see PR (2026-12-09) |

## Verification Proofs
Observed 2026-12-09 on the branch:

- Relative Markdown links in the new skill and every edited document resolve: 48 checked, 0 broken.
- `rg 'goat2-skill|skills/goat2-design|0N_<old module>.md'` finds only the history sentence in the new `SKILL.md`
  and two unrelated name matches.
- `bash -n scripts/lane-merge.sh` passes.
- `pnpm check:ratchets` fails with the same three orphan exports in `apps/web/src/bot-home/botChatTabs.ts` on the
  branch and on the untouched baseline `324369849ad`; the branch adds no ratchet finding.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.

NOT RUN: Rust and TypeScript builds and tests (no code changed).

## Open Gaps
- The baseline ratchet failure belongs to the bot chat tabs change and is fixed there, outside this lane.
