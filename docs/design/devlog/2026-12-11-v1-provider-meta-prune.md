# 2026-12-11 V1 provider metadata extraction and dead provider package pruning

Status: D (built, checked, reviewed: 0 P0/P1; simulator evidence pending) · base `origin/goat2` bba00f340e · branch `goat2_v1-provider-meta-prune` · class C3 (crosses web, mobile,
`@goat2/client`, the v1 lift tool and the workspace manifest; no wire contract changes).

## Problem

The 12 `packages/v1/provider-*` packages and `packages/v1/effect-acp` (about 230k lines) stay in the workspace because web and
mobile read small, pure provider metadata (label, icon, cloud flag, environment fields) from their `client.ts` modules.

## Caller audit (bba00f340e)

| Caller | What it reads | Path |
|---|---|---|
| mobile | `label`, `icon`, `executionLocation` through `getProviderClient` | `apps/mobile/src/lib/providerClients.ts` (users: `components/ProviderIcon.tsx`, `features/usage/UsageLimitsPooled.tsx`) |
| web (lifted v1 files, verbatim) | client definitions incl. Effect `settingsSchema` (settings form), types, `ACP_LOCAL_PRESETS`, `isMiniMaxCode` | `apps/web/src/v1/components/settings/{providerDriverMeta.ts,ProviderSettingsForm.tsx,ProviderInstanceCard.tsx,AddProviderInstanceDialog.tsx}`, `components/chat/ProviderPackageIcon.tsx`, reached through `pkg:` lines in `scripts/v1-lift.d/providers.txt` and the generated alias maps |
| web (GOAT 2 code) | `ACP_LOCAL_PRESETS` by relative path | `apps/web/src/providers/catalogMeta.ts`, `ProviderGlyph.test.tsx` |
| `crates/goat2-parity/v1-runner` | `@goat/provider-core/server/*`, `@goat/provider-testing/*` | **not a GOAT 2 caller**: `run-v1.sh` copies the runner into a GOAT 1 checkout (`$root/apps/server/src/orchestration-v2/testkit/`) and runs it there; no GOAT 2 tsconfig, vitest config or CI job includes it |
| `apps/engine-helper` | none (one provenance comment in `src/engines/cursor/options.ts:55`, left untouched by brief) | |
| retained v1 packages (contracts, shared, client-runtime, source-control-*, pen-protocol) | none | |

So after web and mobile move, every provider package, `provider-core`, `provider-testing` and `effect-acp` has zero GOAT 2 callers.

## Plan

1. **`@goat2/client/provider-meta`** (`packages/goat2-client/src/provider-meta/`, export `./provider-meta`): pure types
   (`ProviderIcon`, `ProviderIconGradient`, `ProviderEnvironmentField`, `ProviderClientMeta` with a plain-string
   `driverKind`), a generic `makeProviderClientRegistry`, one metadata constant per v1 client (values copied from
   GOAT 1 916b5ccc1b2 minus `settingsSchema`), `ACP_LOCAL_PRESETS`, `isMiniMaxCode`. Imports only its own files
   (ratchet `goat2-client-impure-imports` stays 0).
2. **Mobile**: `providerClients.ts` builds its registry from `@goat2/client/provider-meta`; the 10 `@goat/provider-*`
   dependencies leave `apps/mobile/package.json`.
3. **Web**: the lifted v1 files stay byte-identical. `providers.txt` swaps the `pkg:@goat/provider-*` and provider
   `settings.ts` lift lines for `bridge:` lines; each bridged module gets a seam module under
   `apps/web/src/v1/seam/packages/provider-*/src/` that composes the `@goat2/client` metadata with the web-only Effect
   settings schema (copied from GOAT 1 into the seam, the web being its only user). `scripts/v1-lift.py` writes mirrored
   re-exports only for package bridges a relative import reaches (the alias map already covers `@goat/...` specs), so
   `apps/web/src/v1/packages/` is not recreated. `catalogMeta.ts` and its test import `ACP_LOCAL_PRESETS` from
   `@goat2/client/provider-meta`. Generated files are rewritten by `python3 scripts/v1-lift.py`.
4. **Delete** `packages/v1/{effect-acp,provider-acp,provider-acp-registry,provider-claude-cloud,provider-core,provider-cursor,provider-devin-cloud,provider-fx,provider-grok,provider-muse,provider-opencode,provider-pi,provider-testing}`,
   refresh `pnpm-lock.yaml`, drop the dead per-package branches in `packages/v1/vite.config.ts`, make
   `scripts/test-v1-lift.sh` tolerate no provider packages, and update docs that describe the GOAT 2 tree
   (`docs/PROVENANCE.md`, `CREDITS.md`, `docs/structure/00_map.md`, parity citations that named the deleted GOAT 2 path).

## Verification floor

`pnpm --filter @goat2/client test`, `pnpm --filter @goat2/desktop test`, the web and mobile tests touching provider
metadata, `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:parity`, `pnpm check:i18n`,
`python3 scripts/v1-lift.py --check`, `scripts/test-v1-lift.sh`, `node scripts/check-discipline.ts origin/goat2 HEAD`,
and a one-off equality check of every new metadata constant against the GOAT 1 client definition (minus `settingsSchema`).
Review: Codex `gpt-6.1-terra` (high) until 0 P0/P1.

## Build and check (2026-12-11)

- Added pure provider metadata, an isolated generic registry, local ACP presets and MiniMax recognition in
  `packages/goat2-client/src/provider-meta/`; mobile uses it and web composes it with branded drivers and the
  annotated v1 settings schemas under `apps/web/src/v1/seam/packages/`. Deleted the 13 provider/effect-acp packages.
- The lift resolves alias-only package bridges without a mirror and retains mirrors for relative imports; a package
  manifest identifies a live workspace package even if pnpm left a directory behind. Regenerated the web and
  forge-helper alias maps. Updated provenance, attribution, tree map, and parity references to v1.
- Before deletion, a scratch Node equality check against the existing packages reported:
  `PASS: 11 provider definitions, ACP presets, and MiniMax behavior match`.
- `pnpm --filter @goat2/client test`: 120 files, 1225 tests passed.
- `pnpm -r typecheck`: passed, including forge-helper and mobile.
- `pnpm --filter @goat2/web test src/providers src/v1/components/settings src/v1/seam/goat2/provider`:
  34 files, 229 tests passed.
- `pnpm --filter @goat/mobile test src/components/ProviderIcon src/features/usage src/hermesRuntimeSafety.test.ts src/dependency-graph.test.ts`:
  11 files, 53 tests passed.
- `pnpm --filter @goat2/desktop test`: failed: 1453 passed, 2 failed, 6 skipped. The failures were
  `ElectronProtocol.test.ts` and the `ScreenTabOps.test.ts` golden end-to-end (`refused` vs `ok`).
- `pnpm check:parity`: 0 findings. `pnpm check:i18n`: 0 problems. `python3 scripts/v1-lift.py --check`:
  1550 lifted, 242 bridges, 69 externals, 0 problems. `cargo fmt --check`: passed.
- First `pnpm check:ratchets` failed its TS orphan ceiling after deletion. Four newly exposed orphan exports are in
  `apps/engine-helper/src/engines/opencode2/` and `apps/web/src/bot-home/botChatTestHarness.tsx`; the brief excludes
  editing engine-helper. A seam's unused `DEVIN_MODELS` export was removed before the rerun.
- Lockfile review: deleted importers/dependencies, with pnpm recalculating Vite+ peer contexts for remaining packages.
- NOT RUN: simulator evidence (lead owns it). Independent review and final exact-head gates remain for the lead.
- Follow-up `node --test apps/desktop/src/electron/ElectronProtocol.test.ts apps/desktop/src/screen/ScreenTabOps.test.ts`:
  9 passed, 0 failed, 0 skipped; the full desktop suite above remains a failed run.
- Final `pnpm check:ratchets`: failed, `ts-orphan-exports-and-stubs` 302 / 300; the four newly exposed exports listed above remain. The check stopped before reporting the client purity ratchet.
- `scripts/test-v1-lift.sh`: `test-v1-lift: ok`, including alias-only and relative package bridge regression.
- `cargo test -p goat2-parity scenario`: failed because the unrelated goat2 runner test requires a built
  `goat2-host` binary. `cargo test -p goat2-parity --test scenarios`: 8 passed, 0 failed, 0 ignored.
- Direct `measureClientCoreRatchets`: `goat2-client-impure-imports: 0/0`.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings on implementation head `cf5f48a77c`.

## Lead check and review (2026-12-11)

- Orphan ceiling: the audit matches exports by name. `malformedModel`, `deniesSubagents`, `sameRules` (in
  `apps/engine-helper/src/engines/opencode2/`, outside this change's edit scope) and `emitAssistant`
  (`apps/web/src/bot-home/botChatTestHarness.tsx`) were only used by tests before this change too; deleted provider code
  shared their names (`provider-cursor/src/server/turnProjection.ts` defines its own `emitAssistant`). They are recorded by
  hand in `scripts/unwired-seams-baseline.json` beside their already-listed siblings; `--update-baseline` dropped
  `hostProviderPort.ts#UNSERVED` and `#getProviderLifecycleCapability`, which no longer exist at base `bba00f340e`.
  Net 300 -> 302 records gaps that already existed; no code gained an unused export.
- The leftover `packages/v1/<deleted>/node_modules` folders were removed from the worktree before the lead runs, so the
  checks below see what a clean checkout sees.
- Review round 1 (Codex `gpt-6.1-terra`, high) on `87b783ccf7`: P0/P1 none. Both P3 items fixed forward: the dead
  `settings.ts` / `omoSettings.ts` bridge lines left `scripts/v1-lift.d/providers.txt` (only ACP registry settings is
  imported by a lifted file), and `docs/PROVENANCE.md` no longer describes the deleted Cursor/Muse tests as excluded.
  The seam Devin Cloud settings omits GOAT 1's `DEVIN_MODELS` list, a separate export no web file imports; the schema is
  identical.
- Fresh lead runs on the final tree:
  - `pnpm -r typecheck`: exit 0.
  - `pnpm --filter @goat2/client test`: 120 files, 1225 tests passed.
  - `pnpm --filter @goat2/desktop test`: 1462 tests, 1456 passed, 0 failed, 6 skipped (the two failures above did not recur).
  - web `vitest run src/providers` plus the seam provider port, provider command, settings and fleet tests: 36 files, 260 passed.
  - mobile `vp test run` hermesRuntimeSafety, dependency-graph, usage, GoatBotModelPill, SubagentRow provider,
    UsageLimitRecoveryCard and colorClassCoverage: 8 files, 37 passed.
  - `pnpm check:ratchets`: exit 0 (`ts-orphan-exports-and-stubs` 302 / 302, `goat2-client-impure-imports` 0 / 0).
  - `pnpm check:parity`: 0 findings. `pnpm check:i18n`: 0 problems. `python3 scripts/v1-lift.py --check`: 0 problems.
    `scripts/test-v1-lift.sh`: ok. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- After merging `origin/goat2` 97315b2ae3 (only the generated `docs/v1-lift-inventory.md` conflicted; regenerated by
  `python3 scripts/v1-lift.py`), every run above was repeated on merge `671d20043a` with the same results, except
  `@goat2/client` at 122 files, 1239 tests (upstream added tests) and `v1-lift` at 1548 lifted, 244 bridges, 0 problems.
- NOT RUN here: the iOS simulator evidence (this build machine has no Xcode); it runs on a Mac with Xcode against the
  pushed head and is attached to the PR with `scripts/pr-evidence-upload.sh`.

## Result

Deleted 13 packages: `effect-acp`, `provider-acp`, `provider-acp-registry`, `provider-claude-cloud`, `provider-core`,
`provider-cursor`, `provider-devin-cloud`, `provider-fx`, `provider-grok`, `provider-muse`, `provider-opencode`,
`provider-pi`, `provider-testing` (839 tracked files, 225,174 lines at base).
