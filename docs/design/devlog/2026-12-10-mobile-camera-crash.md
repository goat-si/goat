# Mobile camera crash (TestFlight build 29947809)

## Goal

Opening a camera in GOAT 2 Mobile no longer closes the app, and any fatal JavaScript error leaves its
message and stack where the owner can copy it (Settings > Diagnostics).

## Baseline & Audit Evidence

Baseline `goat2` at `3bcc0f7e955` (the crashing build is `f75b908dc5f`; the four mobile fixes landed in
between, #5024, #5025, #5026 and #5029, touch no camera code).

- Reported (owner, 2026-12-10): opening the camera closes the app; two TestFlight crash reports from build
  29947809 on an iPhone 15 Pro Max running iOS 27.3 beta.
- Reported (coordinator, from both raw `.ips` files): `EXC_CRASH (SIGABRT)`, faulting thread on queue
  `com.meta.react.turbomodulemanager.queue`, last exception backtrace `objc_exception_throw` <-
  `ObjCTurboModule::performVoidMethodInvocation`. iOS 27.3 left no `exceptionReason`; `asi` holds only
  `abort() called`. Other threads at the time: the JS thread in expo-crypto `randomUUID`, an Expo async
  queue in expo-network `getNetworkStateAsync`.
- Inferred from RN 0.88 source: `performVoidMethodInvocation` rethrows an exception raised inside a void
  TurboModule method (`ReactCommon/react/nativemodule/core/platform/ios/ReactCommon/RCTTurboModule.mm:539-544`).
  Modules without their own method queue run on that shared serial queue (`RCTTurboModuleManager.mm:233`);
  `RCTExceptionsManager` declares none. Its `reportFatal` calls `RCTFatal`, which in release throws
  `RCTFatalException: Unhandled JS Exception: <message>` (`React/CoreModules/RCTExceptionsManager.mm:57-85`,
  `React/Base/RCTAssert.m:122-147`). Expo modules use ExpoModulesCore's own JSI path, so the stack is a
  fatal JavaScript error, not expo-image-picker or expo-camera native code.
- Inferred: unhandled promise rejections are reported as non-fatal
  (`Libraries/promiseRejectionTrackingOptions.js`), and the composer camera flow runs inside async
  functions whose failures reach `takeIn`'s dialog (`apps/mobile/src/features/goat-bot/GoatBotComposerAttachments.tsx`).
  The fatal error must therefore come from a synchronous throw in a native-to-JS callback the camera
  triggers (app state, keyboard, layout, memory warning, barcode event). It is not identified yet.
- Ruled out from source: missing Info.plist keys (a production `expo prebuild` writes
  `NSCameraUsageDescription` and `NSMicrophoneUsageDescription`; `NSPhotoLibraryUsageDescription` is
  absent by design), a Photos privacy kill (the camera result reads only `mediaInfo[.phAsset]`; the
  Photos fetch runs only with `exif: true`, and the composer passes `exif: false`), presenting onto a
  dismissing menu (Expo's `currentViewController()` skips controllers being dismissed), the iPhone
  orientation mask, the QR classifier (fuzzed with malformed escapes, huge and non-GOAT payloads, no throw)
  and the memory-warning eviction steps (no synchronous throw found).
- Inferred: expo-updates' ErrorRecovery logs fatal errors only in the launch window (Diagnostics showed
  "Startup crashes" only), so a later fatal error left no message on the device either.

## Decisions

- Keep the reason of every fatal JavaScript error on the device first, so the next occurrence names the
  failing line: `apps/mobile/src/features/diagnostics/fatal-error-log.ts` wraps the JS global error
  handler at startup, writes a redacted, bounded record synchronously (the app aborts right after) and
  hands the error to the handler it replaced; Settings > Diagnostics lists these records beside the
  expo-updates launch crashes. JS-only, so it ships with the next build without native changes.
- Do not guess a camera fix without the message: every candidate found by reading is speculative.
- Review round 1 (Codex gpt-6.1-terra xhigh on `7abed350ae6`, CHANGES REQUIRED, two P1): expo-file-system 58
  `File.write` is an AsyncFunction (`ios/FileSystemModule.swift:382-388`), so the record raced the abort;
  the recorder now uses `writeSync`. The redaction missed percent-encoded pairing links
  (`goat2://pair?pairingUrl=https%3A...%23token%3D...`); it now treats `=`, `&` and `#` at any encoding
  depth and masks a nested `pairingUrl` whole, and the screen redacts every row it shows or copies,
  expo-updates records included. P2s taken too: an unreadable log shows "Crash log unavailable" instead of
  "No crashes recorded"; the recorder installs from `apps/mobile/index.ts` before `App` loads; the log
  lives in the cache folder (not backed up) and expired records are pruned at startup; the replaced handler
  runs in a `finally`.
- Review round 2 (same reviewer on `ea7bbf8d35b`, CHANGES REQUIRED, one P1): hooking only `ErrorUtils` missed
  the renderer's fatal path: React Native 0.88 `src/private/renderer/errorhandling/ErrorHandlers.js:59-66`
  (`onUncaughtError`, a render or effect error no boundary caught) calls
  `ExceptionsManager.handleException(error, true)` directly. The recorder now wraps
  `ExceptionsManager.handleException` on React Native's default export object, which both paths look up
  at call time (`Libraries/Core/setUpErrorHandling.js:25` and the renderer), so each fatal error is
  recorded once. P2s taken: the startup prune leaves an unreadable log as it is; an unreadable expo-updates
  log is told apart from a build without one.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_mobile-camera-crash` | mobile camera crash lane | fatal error recorder + Diagnostics | red `440d4c7b603`, fix `7abed350ae6`, review rounds 1 and 2 on top (2026-12-10) |

## Verification Proofs

- Red first: `npx vitest run src/features/diagnostics/SettingsDiagnosticsRouteScreen.test.tsx` with the
  base screen source -> 2 failed ("Crash log unavailable" instead of the recorded error); with the fix ->
  passed. `npx vitest run src/features/diagnostics/` -> 4 files, 12 tests passed on `7abed350ae6`.
- Review round 1, red first on `24e6f6a5085`: the adapter test (expo-file-system mock with an async
  `write` and a synchronous `writeSync`) failed with nothing on disk when the replaced handler ran, and the
  encoded pairing link test failed with the token still present; both pass after the fixes.
- `pnpm --filter @goat/mobile typecheck`, `pnpm check:i18n`, `pnpm check:ratchets`,
  `python3 scripts/v1-lift.py --check` -> exit 0; `node scripts/check-discipline.ts 3bcc0f7e955 HEAD` -> 0 findings.
- NOT RUN: a live reproduction on a simulator. The Dev app built and installed, but this host could not
  tap the system "Open in GOAT 2 Dev?" prompt (Phone Use refused with `device_access_disabled`, desktop
  computer use with `computer_use_driver_missing`), so pairing and the composer were unreachable. The
  Simulator also has no camera.
- NOT RUN: the camera on a real iPhone (none attached to this host).

## Open Gaps

1. P0: the fatal JavaScript error itself. Next: ship this build to TestFlight, reproduce the camera crash,
   then copy Settings > Diagnostics > Copy crash report; the record names the message and the JS frames.
2. Fatal errors raised before `App.tsx` evaluates are still covered only by expo-updates in store and
   TestFlight builds.

