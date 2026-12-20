# Native iOS provider account follow-ups

Base: `origin/goat2_native_ios_trunk` at `57b4a7e21b`. Reference: `origin/goat2` at `5f774cf45e`, `apps/mobile/src/features/settings/SettingsProviderAccountsRouteScreen.tsx:63-64,106-113,235-236,279,304-317,420-423`, and `CodexHomeRouteStatus.tsx:407-411`.

- Page accessibility: red `swift test --filter SettingsProviderPageAccessibilityTests`, 1 test failed because the page did not use `SettingsProviderErrorLine`. Replaced the plain error text while retaining retry.
- Account retry: red `swift test --filter SettingsProviderAuthRetryTests`, 1 test failed because the account had no retry that restarted its subscription. A first attempt failed to compile the fixture because `logout` was missing; the fixture was corrected before the behavioral red run. Added an account-local retry generation.
- Environment loads: red `swift test --filter SettingsProviderIndependentLoadsTests`, 2 tests failed, 3 issues: a held request blocked another environment, and a failed reload removed its previous data and subsequent watcher updates. Loads now publish independently and retain the last good snapshot on error.
- Draft race: red `swift test --filter SettingsProviderDraftRaceTests`, 2 tests failed, 2 issues: the input was enabled during a command and an older response erased the newer draft. Fields are disabled and successful commands clear only the draft they submitted.
- Final validation at code head `96f71054f7`: `swift build --build-tests -Xswiftc -warnings-as-errors` passed; `swift test --filter 'SettingsProvider|NativeDesignGate'` passed 86 Swift Testing tests and 7 XCTest tests with one UIKit snapshot skipped. `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD` reported 0 findings. The following documentation-only commit records this proof.

NOT RUN: simulator, xcodebuild, PR, push (outside the assigned scope).
