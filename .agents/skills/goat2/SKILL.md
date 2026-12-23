---
name: goat2
description: "Develop GOAT 2 (Rust host + TypeScript/React UI on the goat2 branch of goat-si/goat): build and test at the right depth, prepare and land a pull request, lift behaviour from GOAT 1, cut a release, clean up disk, set up a build machine, and apply the GOAT 2 Recessed Precision design system and the 7 GOAT Design Philosophy principles PHIL-01..07 (one floating hero, default is silent, tactile monochrome, invariant silhouette, one control grammar per surface, optical rhythm, same soul with native geometry and data before lists; INV-01..10, 6 verified Light/Dark palettes, 0.5px retina hairlines, flush-dock double 14px BL curve + 8px Terminals tray, opaque-default overlays, zero AI-slop SVGs + 1.5px terminal/work-log geometric glyphs, 2-line description menus + full-bodied effort slider + :focus-visible rings, UX-STATE-01 Settings progressive disclosure, Unified 3D GOAT Bot + spherical eye math, Velvet Live Orbs + offscreen pause gate, 12px clamped floor + Korean >=600 typography, 720px Settings stack, Live WYSIWYG Memory, mobile 24pt/28dp + unified fixed native header + Native Animated, zero-flicker streaming). Use when editing, testing, reviewing, landing or releasing goat2 code, and before creating, changing or reviewing any UI in apps/web, apps/desktop, apps/mobile or Inline Visualize. Not for operating a running GOAT app."
metadata:
  short-description: "One routing skill for changing GOAT 2: build, PR, land, lift, release, cleanup, machines, design system."
---

# GOAT 2: develop, land, release, design

One skill for changing GOAT 2. It replaced `goat2-skill/` (skill `goat2-dev`) and `.agents/skills/goat2-design`
on 2026-12-09. The repository's `AGENTS.md` holds the binding rules (disk, caches, review, secrets, landing); this
skill puts them in task order and routes to one module per task. Where they differ, `AGENTS.md` wins.

Read only the module the task needs. A UI change always reads the design system module first; a change that adds a
capability runs the wiring check below before it claims done.

| Task | Use when | Start with | Module |
|---|---|---|---|
| **Build and test** | Any code change: pick the check depth, keep builds small, child-process tests | `cargo test -p <crate>`, `pnpm -r typecheck`, `pnpm check:ratchets` | [build and test](references/build-and-test.md) |
| **Pull request** | Opening or updating a PR: local review, discipline check, template, CI slices, screenshots | `node scripts/check-discipline.ts origin/goat2 HEAD` | [pull requests](references/pull-requests.md) |
| **Land** | Getting a PR or branch onto `goat2`: squash on green fast CI, READY, desk gate | `gh pr merge --squash --match-head-commit <head>` | [landing](references/landing.md) |
| **GOAT 1 lift** | Porting behaviour GOAT 1 already has | pinned GOAT 1 commit `916b5ccc1b2`, `docs/PROVENANCE.md`, `node apps/web/scripts/check-web-flat.mjs` | [GOAT 1 lifts](references/v1-lift.md) |
| **Release** | Cutting a Nightly or stable build | `node scripts/goat2-release.ts --check-only` | [release](references/release.md) |
| **Cleanup** | Freeing disk, removing a finished worktree, refreshing an old checkout | `scripts/sweep-lane.sh --list` or `--build-output`, `kache clean --dry-run` | [cleanup](references/cleanup.md) |
| **Machine setup** | A build machine lacks kache, Go or a toolchain | `scripts/dev-machine-check.sh` | [machine setup](references/machine-setup.md) |
| **UI design system** | Creating, changing or reviewing UI in `apps/web`, `apps/desktop`, `apps/mobile`, `packages/provider-icons`, `packages/bot-face`, `packages/goat2-client`, `packages/shared` or Inline Visualize (`crates/goat2-host-assets`) | root [DESIGN.md](../../../DESIGN.md) (§1.3 `PHIL-01..07` review questions first) and [MOTION.md](../../../docs/MOTION.md), then the module | [design system](references/design-system.md) |
| **Mobile native boundary** | Editing any `apps/mobile` header, tab, rail, layout, scroll container, sheet, keyboard flow, or native module (`apps/mobile/modules/*`) | answer the 5 ownership questions + obey `MNB-01`..`MNB-10` | [mobile native boundary](references/mobile-native-boundary.md) |
| **Mobile E2E** | Simulator or emulator proof for an `apps/mobile` change: isolated seeded GOAT Dev host, real pairing, target screen | `node scripts/mobile-paired-e2e.ts --platform ios --open-thread fix` | [test-goat-mobile](../test-goat-mobile/SKILL.md) |
| **Wiring check** | A new capability, flag or screen, before it is called done | the four layers below | this file |

## Start a change

1. Work in your own worktree of `goat2`, made from a fresh `origin/goat2` (never the shared merge checkout).
2. Run `scripts/disk-preflight.sh` before any heavy build; it refuses below 40 GB free.
3. Read GOAT 1 first: whatever GOAT 1 already does, lift it ([GOAT 1 lifts](references/v1-lift.md)).
4. Prove a fix red-first: a test that fails on the old code and passes with the fix.
5. **Mandatory mobile boundary check:** Before editing any `apps/mobile` header, tab, layout, scroll, sheet, keyboard, or native module, read [mobile-native-boundary.md](references/mobile-native-boundary.md), answer its 5 ownership questions, and obey `MNB-01`..`MNB-10`.

## House defaults

- Never print process command lines, environments or git remote URLs in tool output; each can hold a credential.
- Tests, probes and scripts that start a host or engine get a scratch data dir and a scrubbed environment
  (`AGENTS.md` "Self-hosting isolation"); never point them at a live `~/.goat2*` or quit the app running your thread.
- iOS/Android wave lanes finish with `rm -rf apps/mobile-ios/.build ~/.cache/goat2/derived/<lane>` right after final
  verification and push. Read-only review and audit subagents never run `swift build` or `swift test`.
- Report what ran: a `NOT RUN:` line for every check you skipped.
- Review by risk: full review for store/log, secrets, mesh/Pen, computer use, keyed MCP, process/sandbox and
  contracts; a light check for UI, tests and docs. At most two rounds; only P0/P1 block. Every review asks what
  GOAT 1 does here that the change does not.
- The default runtime mode stays `full-access` across every engine (`docs/DECISIONS.md`).

## Wiring check: four layers, zero unwired stubs

A capability counts only when every layer it needs is wired and proven (`AGENTS.md` "Domain features and completion"):

1. **Logic**: the behaviour lives in a pure-logic crate or module with its own tests.
2. **Host**: contracts carry it and the host handles it; every capability flag has a host-handler test.
3. **Client**: the UI or client reaches it through the host; no `Planned` stub or dead control on a shipped surface.
4. **App**: it works through the packaged app and a live host, and the three seam suites and `pnpm check:ratchets`
   stay green.

## Done means

The checks the change needs ran now on the exact head with zero failures (unrun ones on a `NOT RUN:` line); UI was
rendered and looked at against the design system; the wiring check holds; the PR or READY report names the head SHA.
