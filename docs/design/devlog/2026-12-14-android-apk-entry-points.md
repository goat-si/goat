# Android APK update entry points on Home and About

## Baseline

Issue #6007 reported that Android Beta .1 could see no way to start the .2 install. On
`b3d33bb14542356b2b77fa301fa1bcc489dc5e2b`, `apps/mobile/src/features/home/HomeRouteScreen.tsx:141-144`
starts the launch and foreground checks. The APK check runs independently of Expo OTA
(`apps/mobile/src/features/updates/app-updates.ts:482-504`). Neither that route nor
`apps/mobile/src/features/settings/SettingsAboutRouteScreen.tsx:155-186` mounts the controls
defined in `apps/mobile/src/features/updates/AndroidApkUpdateCard.tsx:83,253`.
The existing updates, About, startup, freeze, color and catalog checks passed 105 tests
across 8 files on that baseline.

## Decisions

Keep the existing beta destination and Expo check. GOAT 1 at `916b5ccc1b2` also opens an
external beta destination in `apps/mobile/src/features/settings/SettingsAboutRouteScreen.tsx:155`
and starts the app check in `apps/mobile/src/features/home/HomeRouteScreen.tsx:128`.
The GOAT 2 APK row owns its own manual check, including when Expo OTA is off. Both
controls use the same updater so dismissing one release on Home leaves it available in
About. No native or release changes. Already installed builds need an external upgrade
to a build containing these controls.

## RED

`pnpm --filter @goat/mobile test --maxWorkers=6 src/features/home/HomeRouteScreen.apk.test.tsx`
on the unchanged production baseline exited 1. Six failures covered three Home branches
where a completed launch check produced no banner, the absent dismiss button and two
About cases with no APK controls. The iOS, flag-off and missing-module cases passed.
The same run with `src/startupModuleGraph.test.ts` added had 6 failures and 51 passes.
The tests use real compiled routes, controller and views with native and release doubles.

## GREEN

At test commit `b34331e78c`, wiring the controls alone fixed visibility but the React
Profiler still counted three extra commits during a current-to-current check. The Home
banner now selects a stable null snapshot for hidden states and delegates actions to the
same controller. About keeps the full snapshot for its manual Check button. Local null
Suspense boundaries keep the card and native progress view out of initial imports.
The focused route, existing About and startup checks passed 66/66. The broader run
exposed a missing Expo Constants double in the bot persistence harness. Supplying the
flag-off config there preserved every assertion and the two focused files passed 20/20.

## Layer check

At `22f52965af` the wider mobile run passed 2,971 tests across 120 files, but
`python3 scripts/check-frontend-layers.py` reported two increased deep-import counts.
Moved the unmodified Android build predicate to `apps/mobile/src/lib/androidSelfUpdate.ts`
and kept the native module's export. Both routes now lazy-load the controls through
`apps/mobile/src/features/updates/index.ts`. The layer check reported zero new or
increased violations and no allowlist changes. The focused Home, About, updates and
startup run passed 102 tests, including exclusion of the native bridge on both platforms.

NOT RUN: Android emulator installation from Beta .1 to .2. The published .1 lacks the fix.
NOT RUN: Release Hermes iOS simulator verification and screenshot upload are assigned
to the coordinator on the pushed head.
