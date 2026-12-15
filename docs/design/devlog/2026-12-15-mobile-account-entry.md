# Mobile Account entry

## Goal and plan

Investigate the reported intermittent error on entering the account profile. Reproduce it
before changing production code. This C2 slice covers the shared iOS and Android screen
lifecycle only. Preserve the controls, host API, sign-in and deletion flows.

## Baseline and audit

- Observed at `ad8c76bf4a9e` on `goat2_botopen1215_settings`. Under
  `apps/mobile/src/features/`, `settings/SettingsRouteScreen.tsx:155` and
  `workspace/AccountMenuPopover.tsx:265` open `SettingsAccount`.
  `settings/goat-settings-screens.ts:58` links it to `settings/account`.
  In `apps/mobile/src/i18n/translations/{en,ko}.json:4341`, key
  `edaebeea1915f9c1` maps Account to 계정. No literal 내 정보 was found.
- Observed in GOAT 1 at `916b5ccc1b2`, `apps/mobile/src/features/settings/SettingsRouteScreen.tsx:137`
  opened SettingsAuth. It has no corresponding paired-host account status effect to lift.
- Inferred from `apps/mobile/src/state/environments.ts:39` and
  `apps/mobile/src/features/settings/SettingsAccountRouteScreen.tsx:134` on the baseline.
  A presentation refresh can retrigger a focused request. Older requests can still
  write shared status or local loading and error state after focus or target changes.

## Verification plan

Register a mounted SettingsAccountRouteScreen test in the mobile React project. Use synthetic
Pen responses, Korean catalog text, changing presentations and targets, delayed account
switches, blur, back and reopen. Assert current errors and retry remain actionable.
Limit any fix to demonstrated failures. Run focused tests with both compiler platform
settings, mobile typecheck, changed-line checks and a separate Grok review before push.

NOT RUN: Native builds and paired device checks belong to the coordinating lane.

## Audit and reproduction

- Grok flagged the missing protection for requests already underway, including updates after
  account actions, and the duplicate sessions request on warm mount. Added tests for these
  cases, equivalent Korean translators, a disconnected machine reconnecting and session
  replies after an identity switch. The coordinator approved the one test registration.
- Observed before production changes with `pnpm --filter @goat/mobile test SettingsAccountRouteScreen.mounted`.
  Nine failures and one passing reconnect control. A second projected environment object
  caused two reads. An older error replaced a new machine's loading state or appeared after
  refocus. Old success replaced the reopened identity and restored the profile after
  successful sign-out or unbind. A fresh Korean translator retriggered a read.
  Warm reopen listed sessions twice and late session errors outlived the account or focus.
  All nine failures also reproduced at test commit `90128b19f7` with the Android Babel caller platform.
- Plan amendment. Invalidate status reads on focus cleanup and confirmed actions, check
  ownership before writing cache, error or loading state, and preserve genuine reconnection.
  Bound session loads on warm reopen and isolate prior session results from subsequent loads.

## Decisions and verification

At `1ead8ded82` on `goat2_botopen1215_settings`, in `apps/mobile/src/features/settings/`:

- `SettingsAccountRouteScreen.tsx:133-172` tracks each status read by reference.
  Blurring, leaving, switching targets and confirming an account action invalidate old
  reads. A fresh presentation or translator with the same effective inputs no longer
  triggers a read. The first patch put connectivity only in the callback dependencies.
  Observed in emitted Babel output that the compiler dropped it, and the reconnect
  test failed. Capturing the connection state in each read restored that refresh.
- `ActiveWebSessionsSection.tsx:89-134` applies only the newest session reply. The
  screen scopes the section to the machine and account and lets it load on mount
  without a second request. Current errors still show the existing retry control.
  Requests already on the wire may finish. No host, identity, authorization or
  transport contract changed.

Observed checks on the implementation:

- `pnpm --filter @goat/mobile test src/features/settings/ src/features/cloud/ AccountMenuPopover src/i18n/ --maxWorkers=4`
  passed 649 tests in 89 files, including 11 mounted Account cases.
- Android comparison used a scratch copy of `apps/mobile/vite.config.ts` with its
  original source and Babel resolution and Metro caller platform set to Android.
  `vp test run --config node_modules/.cache/account-entry/vite.android.config.ts --project react SettingsAccountRouteScreen.mounted`
  from `apps/mobile` passed 11 tests. Both runs mounted the screen and its session
  and device sections with React DOM, native view and navigation mocks, the Korean
  catalog, real status parsing and shared cache, and simulated Pen responses.
- `pnpm --filter @goat/mobile typecheck`, `pnpm lint:oxlint` on the four changed
  TypeScript files, `pnpm check:i18n`, `pnpm check:ratchets` and
  `node scripts/check-discipline.ts ad8c76bf4a9e HEAD` exited zero.
- `pnpm --filter @goat/mobile test reactCompilerCoverage` passed all 2,043 tests.

NOT RUN: Whole mobile package and hosted CI. This lane selected the affected suites.
The reproduced symptom is a stale error or account on entry. Whether the original
report also involved a native exception remains unverified.

## Review follow-up

- Grok round one flagged a P1 in the mounted web-session section. An in-flight
  list could undo the visible result of a single or bulk revoke on refocus.
  With production code at `85d11395a1`, four added mounted tests failed and
  eleven passed with `pnpm --filter @goat/mobile test SettingsAccountRouteScreen.mounted`.
  A stale list restored removed rows or cleared the pending notice in the UI.
  The test did not contact a real host or change any real session.
- At `568c3a6f9c`, `apps/mobile/src/features/settings/ActiveWebSessionsSection.tsx:161`
  retires prior list requests and ends their loading state when either revoke returns
  successfully, including a queued revoke. A rejected revoke retains its error path.
  `SettingsAccountRouteScreen.mounted.test.tsx:331` exercises the four combinations.
- Observed `pnpm --filter @goat/mobile test SettingsAccountRouteScreen.mounted ActiveWebSessionsSection`
  pass 16 tests. The same two suites passed 16 tests with the Android compiler settings.
  Mobile typecheck, changed-file lint, i18n, discipline and diff whitespace checks passed.
- Grok round two reviewed `85d11395a1..568c3a6f9c` and passed the fix with no further
  P0 or P1 findings. On `568c3a6f9c`,
  `pnpm --filter @goat/mobile test src/features/settings/ src/features/cloud/ AccountMenuPopover src/i18n/ reactCompilerCoverage --maxWorkers=4`
  passed 2,696 tests in 90 files.
  The final `pnpm check:ratchets` also exited zero.
