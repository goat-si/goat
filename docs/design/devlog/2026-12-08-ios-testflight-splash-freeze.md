# 2026-12-08 iOS TestFlight splash freeze

Status: fixed on branch `goat2_fix_ios_testflight_splash_freeze`; waiting for the coordinator to merge and cut a TestFlight build.

## Symptom

TestFlight 29945313 (goat2 `f22031220ddb`) stayed on the black splash screen with the bull logo (iPhone 15 Pro Max, iOS 27.3).

## Root cause (reproduced)

A Release simulator build of `c31eb00a894` (`node scripts/mobile-testflight.ts --simulator`, iOS 27.0 simulator) froze the same way. Device log:
`[runtime not ready]: TypeError: undefined cannot be used as a constructor.`
An unminified copy of the same bundle, with the Metro module guard logging `e.stack`, placed the throw at
`apps/mobile/src/i18n/safeGT.ts:9` `new Intl.PluralRules("en")` (added by #4433), which runs at import time.
Hermes on iOS has no `Intl.PluralRules`, so the bundle stopped before React mounted, and nothing called
`SplashScreen.hide()`. This does not depend on the device or on iOS 27.3.

After that fix, the unsigned simulator build hit a second launch crash. Unsigned builds get Keychain error `-34018`, which sends
startup into `isIosSimulatorAsync` (`apps/mobile/src/persistence/simulator-keychain-fallback.ts`, #4458). Its `import("react-native")`
reads every react-native export, and the PushNotificationIOS getter throws (`new NativeEventEmitter()` requires a non-null argument).
Signed phones do not take this path.

## Fix

- `safeGT.ts`: an English cardinal rule that rounds like Intl (values in `[0.9995, 1.0005)` give "one"), with no Intl.PluralRules.
- `safeGT.hermes.test.ts`: loads safeGT with `Intl.PluralRules` removed, compares the rule with real Intl, and scans mobile source for
  Intl APIs Hermes lacks (PluralRules, ListFormat, RelativeTimeFormat, Segmenter, DurationFormat).
- `simulator-keychain-fallback.ts`: detects the simulator from expo-device only (`isDevice === false`, osName iOS/iPadOS), with a test.

## Audit of other Intl uses in the bundle

- GT's ICU formatter (`@generaltranslation/icu`) checks for `Intl.PluralRules` before using it and throws inside gt-i18n's try/catch: GT plural strings fall back, and the app keeps running.
- `packages/v1/client-runtime/src/scheduledTasks/scheduleLabel.ts:38` `Intl.ListFormat` runs only with labels; mobile never passes them.
- `Intl.Segmenter` (provider-core, server) is not in the mobile bundle.

## Verification

- Red first: both new test files failed on base (`Intl.PluralRules is not a constructor`; simulator detection returned false).
- `pnpm --filter @goat2/mobile test` 816 files, 7908 passed, 1 skipped; mobile `tsc --noEmit` clean; `pnpm run check:ratchets` pass; `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- Release simulator build (Hermes bytecode `main.jsbundle`) launched to Home (Bots tab, pairing card) with no JS errors and no crash report.
- Terra (gpt-6.1-terra xhigh) review: PASS, no P0/P1; P2 plural rounding fixed in a follow-up commit.

NOT RUN: physical-device launch, TestFlight processing, Android Release build.
