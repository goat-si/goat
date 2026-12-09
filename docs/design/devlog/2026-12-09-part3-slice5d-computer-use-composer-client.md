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

## Merge of origin/goat2 (2026-12-09, after #4718 and the slice 4/5 wave)

- Dropped the web copy of `isUnsupportedCommandError` from `apps/web/src/host/composerCatalogRpc.ts`: slice 3 (#4718) moved it to
  `@goat2/client` `commandAnswer.ts` and `apps/web/src/host/client/settings.ts` imports it from there.
- Index conflict: kept both blocks (computer use exports, then slice 4F's `connectionLifecycle` exports).
- `origin/goat2` @ `43455fc962` itself failed `@goat2/client` and `@goat2/web` typecheck and every web test that loads
  `@goat2/client` (Rolldown: `Duplicated export 'commandValueAnswer'`): #4718 and #4726 each export a `commandValueAnswer`
  (`commandAnswer.ts` `<T>(result, key, fallback)`, `workspaceCommands.ts` `<K extends keyof CommandValue>`), and `ThreadTarget`
  came from both `forgeCommands.ts` and `threadCommands.ts`. The index now exports `commandValueAnswer` from `commandAnswer.ts` only
  (what `settings.ts` calls) and `ThreadTarget` from `threadCommands.ts` only (same shape). No consumer took the dropped ones
  through the index; their modules and tests still import them directly.
- Re-verified on the merge: client tests 435/435; typecheck client, web, client-runtime exit 0; web vitest (the targeted files
  above plus `src/host/client`) 24 files, 208 tests; ratchets exit 0 (impure 0/0); v1-lift 0 problems.
