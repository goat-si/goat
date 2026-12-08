# v1 packages mirror cleanup, phase 2: contracts and shared (lane REFACTOR-V1-MIRROR-PHASE2-CONTRACTS-SHARED)

## Goal
Phase 1 (`goat2_refactor_v1_mirror_phase1`, PR #4475) made the web use the `provider-*` and `source-control-*`
workspace packages in place. Phase 2 does the same for `contracts` and `shared`: the web lift, the Vite/Vitest
resolver, TypeScript and the forge helper use `packages/v1/{contracts,shared}/src` directly, and the copies under
`apps/web/src/v1/packages/{contracts,shared}` are deleted. Both the web and the phone must keep their behavior.

## Baseline & Audit Evidence
Base: `goat2_refactor_v1_mirror_phase1` at `e9b1e65843` (Phase 1, unlanded; this branch stacks on it).

Observed, `diff -rq apps/web/src/v1/packages/<pkg> packages/v1/<pkg>` and each drifted file hashed against GOAT 1
`916b5ccc1b2` (the lift's `V1_REF`):

| File | Mirror vs GOAT 1 | packages/v1 vs GOAT 1 | Resolution |
|---|---|---|---|
| contracts `ipc.ts` | adapted (browser idle close, responsiveness, downloads) | = GOAT 1 | web edit ported to packages/v1 (TypeScript interface members only; no packages/v1 or mobile implementer), hash unchanged |
| contracts `pullRequest.ts` | adapted (#4372 original review lines) | = GOAT 1 | ported (3 optional schema fields), hash unchanged |
| contracts `environment.ts`, `botProfile.ts`, `channelGateway.ts`, `usage.ts`, `agentSurface/envelope.ts`, `git.ts`, `orchestrationV2.ts` | = GOAT 1 | GOAT 2 edits (bots, usage days, PR checkout, phone cards) | web takes them; all additive optional schema fields or new exports; `adapted:` records in `scripts/v1-lift.d/contracts.txt` |
| shared `keybindings.ts` | adapted (P6-K default set) | GOAT 1 + one rule | web version into packages/v1: no phone, client-runtime or contracts code reads `DEFAULT_KEYBINDINGS` (only `packages/v1/shared` tests, which pass) |
| shared `pullRequestAnchor.ts` | adapted (`@noble/hashes/*.js` subpaths) | = GOAT 1 | web version into packages/v1: `.js` subpaths exist in both noble 1.8.0 (packages/v1/shared) and 2.4.0 (web) |
| shared `goatConnect.ts` | adapted (status "Tailscale only") | adapted (f425d22b09: "Unavailable", Tailscale install guide) | packages/v1 version: the web shows neither string (only the phone renders the status); the web's test needs no "Coming soon", which still holds |
| shared `projectSettings.ts`, `usageMerge.ts` | = GOAT 1 | GOAT 2 edits (967deac896, 1db2bfc686) | web takes them (new function; usage merge honors the optional `periodModels`); `adapted:` records in new `scripts/v1-lift.d/v1_packages.txt` |
| shared `themePalettes.ts` | adapted (default `codeBackground` #f7f7f8 / #0a0a0b, DESIGN.md `--surface-code-well`) | = GOAT 1 (#f9f9f9 / #101010, read by mobile `mobileTheme.ts` and its generated uniwind themes) | kept apart: the only web-only seam (below). DESIGN.md 10.2 freezes `apps/mobile` until its Phase 2 pass with simulator before/after |
| shared `htmlRender.test.ts` | GOAT 2 test of the web copy (not in the lift set) | GOAT 2 test, superset | deleted with the mirror: the web now bundles `packages/v1/shared/src/htmlRender.ts`, whose own test covers inline images and remote-image refusal |

Consumers moved (read from code, `rg 'packages/(contracts|shared)/src'` outside the mirror): 45 web files (seams, voice,
providers, desktop update check, two v1-tree tests), 9 forge helper sources, `apps/desktop/src/shell/editorParity.test.ts`,
`apps/web/tsconfig.json` (`@goat/contracts/legacyT3Names`), the forge helper's `v1Aliases.ts`, `check-v1.ts`,
manifest (374 references) and `tsconfig.v1.json`, `scripts/lib/os-side-effect-allowlist.ts` (2 entries; the scanner reads
`apps/` and `crates/` only), `scripts/lane-merge.sh`'s lift gate trigger.

Version split found: `packages/v1/shared` resolves `@noble/hashes` 1.8.0, the web 2.4.0. Every other external the
mirror imported resolves to the same version from both places (effect 4.1.3, unified, remark/rehype, micromark, ...).

## Decisions
- `scripts/v1-lift.py`: `WORKSPACE_PKG_RE` adds `contracts` and `shared`; their lifted files are checked in place.
- New lift line `bridge:<v1 path>`: the module is never lifted (not even auto-lifted or named by `pkg:`) and is answered
  from `apps/web/src/v1/seam/<path>`. For a workspace package the lift cannot write a re-export into packages/v1, so it
  generates `apps/web/src/v1/workspace-bridges.json` (packages/v1 file -> seam module); this replaces Phase 1's
  "bridge into a workspace package" error. Used once: `bridge:packages/shared/src/themePalettes.ts`.
- `seam/packages/shared/src/themePalettes.ts` (18 lines) re-exports packages/v1's module and overrides only
  `GOAT_LIGHT_THEME_COLORS` / `GOAT_DARK_THEME_COLORS.codeBackground`.
- `apps/web/vite-plugin-v1.ts`, for importers inside an in-place package: bare npm imports resolve from apps/web, as the
  copies' did (keeps noble 2.4.0); relative imports that land on a `workspace-bridges.json` file get the seam module
  (packages/v1/shared's `htmlRender.ts` -> `./themePalettes.ts` keeps the desktop default Visualize theme).
  TypeScript keeps following packages/v1 for those relative imports; the types are identical.
- `visualizeSecurity.test.ts`'s byte-identity check of the two `htmlRender.ts` copies became an assertion that the alias
  map sends `@goat/shared/htmlRender` to the one packages/v1 file.
- Forge helper: references move to `packages/v1/{contracts,shared}`; the 7 contracts files whose bytes changed carry an
  `adaptation` note (all reached through the `@goat/contracts` barrel, or unchanged exports for `git.ts`).
- Ratchet ceilings are not lowered here (4 lowerable, `node scripts/check-ratchets.ts`), to keep `scripts/ratchets.json`
  out of a stacked refactor.

## Deleted
`apps/web/src/v1/packages/contracts`: 360 files, 65,063 lines. `apps/web/src/v1/packages/shared`: 118 files, 24,857 lines.
Total 478 files, 89,920 lines; added back: the 18-line themePalettes seam and a 4-line generated `workspace-bridges.json`.
Commit `77062bda6b`: 546 files changed, 899 insertions, 90,709 deletions.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_refactor_v1_mirror_phase1` | lane REFACTOR-V1-MIRROR-PHASE1 | provider/source-control mirrors | `e9b1e65843` (PR #4475, held until after the `20261208.1` cut) |
| `goat2_refactor_v1_mirror_phase2` | lane REFACTOR-V1-MIRROR-PHASE2-CONTRACTS-SHARED | contracts/shared mirrors | see PR (stacked on Phase 1; rebase target `goat2` after #4475 lands) |

## Verification Proofs
On `goat2_refactor_v1_mirror_phase2`, base `e9b1e65843`, Linux (cc-05):
- `python3 scripts/v1-lift.py --check` -> `1441 lifted, 226 bridges, 56 externals, 0 problems` (base 1443/225: themePalettes
  became a bridge, and `oklabMix.ts`, which only themePalettes imports, left the lift set).
- `bash scripts/test-v1-lift.sh` -> `test-v1-lift: ok`, with a contracts drift case and new case 7 (bridge map listed,
  missing seam fails both modes, nothing written in packages/v1, `workspace-bridges.json` checked as a generated file).
- Production module graph (`vite build` with a probe plugin listing `getModuleIds()`): base 8060 modules, branch 7753.
  Base held 472 mirror modules plus 308 duplicates of them from packages/v1: `packages/usage-model` (`drivers.ts`,
  `limits.ts`, `v1Bridge.ts`) imports `@goat/contracts` and `@goat/shared` through the workspace (importers probe). Branch: the same 472 modules, now from
  packages/v1, plus the seam; no other difference. `@noble/hashes` modules identical (5 from 2.4.0, 11 from 1.8.0 via
  `@noble/curves`) in both.
- `packages/v1/contracts` `pnpm exec vp test run` -> 155 files, 1106 passed. `packages/v1/shared` -> 214 files passed
  (1 skipped), 2771 passed / 5 skipped. `packages/v1/client-runtime` -> 5092 passed.
- `apps/web` `pnpm run typecheck` -> exit 0; `vite build` -> exit 0.
- `apps/web` `pnpm exec vitest run --project unit` -> 793 files, 5436 passed, 1 failed, 1 skipped. The failure,
  `src/host/remoteThreadOps.test.ts` "routes to the owner exactly the frames ..." (`memory_search` frame), fails the same
  way on the base `e9b1e65843` (1 failed | 20 passed for that file), so it predates this change.
- `pnpm --filter @goat/mobile typecheck` -> exit 0.
- `apps/forge-helper` `pnpm run typecheck` -> exit 0; `pnpm run test` -> 211 passed, 278 passed / 1 skipped.
- `node apps/forge-helper/scripts/check-v1.ts` -> the 3 vendored GitHub drifts Phase 1 recorded, nothing else.
- `pnpm check:ratchets` -> exit 0; `node scripts/check-discipline.ts` -> 0 findings; `pnpm check:i18n` -> 0 problems.
- Independent review (Codex gpt-6.1-terra, xhigh, round 1 on `a009cbd548`): APPROVE, no P0/P1; two P2 (Open Gaps 5-6)
  and one P3 (`docs/PROVENANCE.md` mirror paths, fixed: 8 paths and the themePalettes row).

NOT RUN: mobile test suite and simulator (no mobile file or phone-read value changes: the phone's palettes,
goatConnect text and keybinding consumers are unchanged), browser and e2e suites, Windows path handling of the plugin.

## Open Gaps
Phase 3 readiness, `client-runtime` (162 mirror files, 46 differ, observed on `e08a369e15` in phase 1):
1. P2: its 18 mirrored seam re-exports can now become `bridge:` lines answered through `workspace-bridges.json`, the
   mechanism this phase adds, instead of re-export files inside the package.
2. P2: 16 web-only edits (12 `adapted:` device/work-log/providerSkills files, 4 device tests) need porting into
   packages/v1 (phone parity check per file) or a `bridge:`; 11 packages/v1-only edits come along as `adapted:` records;
   `device/stream.ts` is edited on both sides; 2 mirror-only tests move or go.
3. P3: GOAT 2 code imports two client-runtime mirror files directly (`providers/view.ts`, `providers/ModelChip.tsx`,
   `threads/contextWindowCatalog.ts`), and `scripts/lib/os-side-effect-allowlist.ts` lists 2 of its paths.
4. P3 (outside this lane, unchanged): the forge helper's 3 vendored GitHub server files drift from its manifest.
5. P2 (review r1): a bridged module's packages/v1 file is no longer hash-checked by the lift, yet the themePalettes seam
   re-exports it (and `oklabMix.ts` behind it); a packages/v1 edit there changes the web without a lift failure. Fix
   forward: check `bridge:` workspace files in place against GOAT 1 (or an `adapted:` record) too.
6. P2 (review r1): `vite-plugin-v1.ts` routes to the seam only relative imports from inside the in-place packages; an
   absolute import, or a relative one from other web code, reaches the packages/v1 file, and a redirect drops an import
   query. No current importer does either (all use the alias or the package-relative path). Fix forward: cover or
   reject those forms, with a resolver test.
