# Part 3 step 3 slice 5D: computer use view model, permissions and composer catalog codecs in @goat2/client

Base: `origin/goat2` @ `a19890a0fb`. Branch: `goat2_part3_slice5d_cua_composer_notify_client`.

## What moved

- `packages/goat2-client/src/computerUseViewModel.ts`: Settings > Computer use readiness, health, summaries, tips,
  Windows/Linux checklists, reveal path checks, the permission guide target and cursor settings. Labels go through a
  caller-supplied `ComputerUseTranslate` over the closed `ComputerUseTextKey` union; the web shim binds `webT`, so
  web's typecheck proves each key is in its catalog. The view model's own helper source union is exported as
  `ComputerUseHelperSourceKind` (the contract type keeps the name `ComputerUseHelperSource`); the web shim re-exports it
  under the old name.
- `packages/goat2-client/src/computerUsePermissions.ts`: the `computer_use_permissions` reply field check and
  `HostCapabilityFeed`. The malformed-reply report is a required callback (the package has no `console`); the web shim
  passes `console.error` with the same arguments as before.
- `packages/goat2-client/src/composerCatalogRpc.ts`: `$` skill and `@` Computer Use target codecs plus fake-host defaults.
  The catalog shapes are copied from `apps/web/src/composer/composerCatalogTypes.ts` (outside this slice); the web shim
  fails to compile if the two drift (`ComposerCatalogTypesMatch`).
- `apps/web/src/host/{computerUseViewModel,computerUsePermissions,composerCatalogRpc}.ts` are re-export shims with the
  web-only glue (catalog binding, console report).

## Decisions

- `botNotifyDedup.ts` left alone: sibling slice 5B moves it (coordinator message, 2026-12-09).
- `isUnsupportedCommandError` stays in the web composer shim: slice 3 (`goat2_part3_step3_slice3_client_projection`)
  moves it into `@goat2/client` `commandAnswer.ts` and deletes it from this file. Whichever lands second drops the web copy
  and keeps slice 3's import in `apps/web/src/host/client/settings.ts`.
- The fake skill round trip does not carry `shadowed`: `GlobalSkillEntry` has no such field, the parser derives it from
  `alsoIn`. Recorded in the test name.

## Verification

- Failing first: with the three client modules removed the three new test files fail to load; restored, 24 tests pass.
- `pnpm --filter @goat2/client test`: 39 files, 268 tests passed.
- `pnpm --filter @goat2/client typecheck`, `pnpm --filter @goat2/web typecheck`, `pnpm --filter @goat/client-runtime typecheck`: exit 0.
- Web vitest (computer use view model/apps/fake host, Permissions and Computer use settings pages, cursor card, skill
  ranking, composer catalog feeds, unified mentions, context records, forge port): 12 files, 129 tests passed.
- `pnpm check:ratchets`: exit 0, `goat2-client-impure-imports 0/0`.
- `python3 scripts/v1-lift.py --check`: 0 problems.
