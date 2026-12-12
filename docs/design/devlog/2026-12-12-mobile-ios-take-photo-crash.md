# iOS Take Photo crash: native camera presenter (TestFlight builds 29947809, 29950872)

## Goal

Tapping composer + > Take Photo on iOS opens the camera and returns a photo (or a clear refusal) without the
app closing, and no failure on the Take Photo path can reach React Native's fatal error handler.

## Baseline & Audit Evidence

Baseline `origin/goat2` at `47a447e99c1`. Follows [2026-12-10-mobile-camera-crash.md](./2026-12-10-mobile-camera-crash.md).

- Reported (owner, 2026-12-12): build 29950872 on iPhone16,2 / iOS 27.3 closes on + > Take Photo; same stack as
  build 29947809 (2026-12-10).
- Observed (both 2026-12-10 `.ips`, build 29947809): faulting thread on `com.meta.react.turbomodulemanager.queue`;
  last exception backtrace `objc_exception_throw` <- `ObjCTurboModule::performVoidMethodInvocation`; `asi` only
  `abort() called` (no exception reason); main thread idle in its run loop in both. In 12:08:59 the JS thread is inside
  `ReactInstance::callFunctionOnModule` (a native device event) calling expo-crypto `randomUUID`; in 11:43:53 it is
  idle. Void TurboModule calls are dispatched asynchronously, so the JS frame at abort is not the raise site.
- Inferred (RN 0.88 source; both A-gate reviewers agree nothing fits better): the void call is `RCTExceptionsManager`
  `reportException` with `isFatal` (`React/CoreModules/RCTExceptionsManager.mm:105-158`), whose `RCTFatal` throws
  in release (`React/Base/RCTAssert.m:147`); it declares no method queue, so it runs on the shared TurboModule queue.
  That is a JavaScript error no handler caught. The stack cannot rule out another legacy module's void method throwing.
- Observed: `launchCameraAsync` runs on `DispatchQueue.main` as an Expo JSI async function
  (`expo-image-picker/ios/ImagePickerModule.swift:52-63`), so a picker exception would fault on the main thread.
- Observed (`expo-image-picker/ios/ImagePickerOptions.swift:123-128`): `presentationStyle` `.automatic` stays
  `.automatic` on iOS 13+. Inferred: UIKit shows the camera picker full screen, which takes the presenting React
  Native surface out of the window until the camera closes; the library picker (a sheet) does not, and Photo Library
  does not crash. Not proven to be the trigger.
- Inferred candidates for the fatal JS error, none confirmed: app code reacting to the surface leaving and rejoining the
  window (trait change -> `appearanceChanged` / `didUpdateDimensions`, screen blur, keyboard hide), or a render or
  effect error after the shot. Build 29950872 carries the fatal error recorder (#5037), so Settings > Diagnostics on
  the owner's phone names it; that record decides whether this fix covers the cause.
- Observed (JS callers): `ComposerAttachmentButton` `void`ed the action promises and a synchronous throw in an action
  escaped the native menu callback; `onCaptureDraftPhoto` had no `try/catch` around `captureComposerPhoto`/`append`.
  Unhandled rejections are not fatal in RN 0.88 (`promiseRejectionTrackingOptions.js`); a synchronous throw is.

## Plan (P)

| Layer | Change |
|---|---|
| Native core | `apps/mobile/modules/goat-native-controls/ios/GoatCameraCaptureModule.swift`: `GoatCameraCapture.captureAsync()` on the main queue. Checks `UIImagePickerController.isSourceTypeAvailable(.camera)` and `NSCameraUsageDescription` before anything else, asks `AVCaptureDevice` for video access, presents the camera **`.overFullScreen`** (the React Native surface stays in the window) on the top controller once no transition is running, writes the shot as a JPEG to the caches folder, and always resolves one outcome: `captured` (uri, width, height), `canceled`, `denied`, `unavailable`, `busy`, `failed` (message). One capture at a time; the delegate is retained until it settles; destroy/deinit settles `canceled`. |
| Contract | `expo-module.config.json` lists `GoatCameraCaptureModule`; `apps/mobile/src/native/GoatCameraCapture.ts` reads it with `requireOptionalNativeModule` and maps a missing module or a rejection to an outcome. |
| JS | `captureComposerPhoto` on iOS uses `GoatCameraCapture` (drops the `expo-device` guess and expo-image-picker camera); Android keeps expo-image-picker and `getPendingResultAsync` recovery. `captureComposerPhoto` never rejects. `onCaptureDraftPhoto` catches and reports; `ComposerAttachmentButton` catches each action. GOAT Bot and question callers already catch (`takeIn`, `settlePromise`). |
| Defaults/docs | `app.config.ts` unchanged (expo-camera and expo-image-picker still write `NSCameraUsageDescription`); comments updated. expo-camera bump evaluated separately. |

## Decisions

- Native presenter (coordinator scope) over passing `presentationStyle: OVER_FULL_SCREEN` to expo-image-picker, which
  both A-gate reviewers named as the smallest change. The presenter carries the same presentation change and also:
  a real `isSourceTypeAvailable(.camera)` check in place of the `expo-device` guess, `AVCaptureDevice` access without
  the Expo permissions service, a keyboard dismissal and a bounded wait for running transitions before presenting, a
  refused-presentation check so a later tap never reads `busy` forever, the JPEG written off main, and one resolved
  outcome for every path. It is not proven to remove the fatal JS error; the Diagnostics record decides that.
- `.restricted` (Screen Time / device management) reads as camera unavailable: Settings cannot turn it on.
- iOS keeps no process-death draft note: it is only for Android's activity destruction (`getPendingResultAsync`).
- expo-camera stays at `~58.0.10` (lock 58.0.10). 58.0.11 ships precompiled iOS binaries for expo-modules-core 58.0.23
  (lock 58.0.22) and 58.0.14 is rebuilt against React Native 0.88.1 (repo 0.88.0); a lone bump risks an ABI mismatch
  at launch, and expo-camera is the QR scanner, not Take Photo. Bump it with an Expo SDK patch train.
- A-gate (advisor Opus 5.5, Grok 4.7 high): no P0 after evidence corrections; P1s taken: presentation failure path,
  keyboard before the settled check, evidence wording above. P2s noted: `onPickDraftMedia`/`onPickDraftFiles` rely on
  the menu wrapper (fix forward), a `.overFullScreen` camera on iOS 27 needs a device check (no Simulator camera).

## Verification Proofs

- Red first: the 8 new tests (`ComposerAttachmentButton.test.tsx` throw/reject, `use-composer-attachment-actions.camera`
  failure alert, six iOS cases in `composerFiles.test.ts`) failed on the base source; all pass with the fix.
- `npx vp test run src/*.test.* app.config.test.ts src/lib src/state src/native src/features/threads
  src/features/goat-bot src/features/diagnostics modules/goat-native-controls` (in `apps/mobile`): 564 files, 6,189
  tests; the one failure was `freezeGuard.test.ts` asking for the new main-queue entry, now reviewed and passing.
- `pnpm --filter @goat/mobile typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`: exit 0.
- Swift: `swiftc -typecheck` of `GoatCameraCaptureModule.swift` with Xcode 27.2 (Swift 6.4.2), iOS Simulator SDK,
  `-target arm64-apple-ios18.0-simulator`, against the ExpoModulesCore 58.0.22 and ExpoModulesJSI 58.0.15 interfaces
  from the installed packages: exit 0, no errors or warnings in `-swift-version 5` and `-swift-version 6`.
- NOT RUN: a full Xcode app build and a Simulator run (no prebuilt `ios/` or dev-channel `GoatPen.xcframework` in this
  worktree, and the shared GOAT Dev iPhone was booted by another lane); the Hermes Simulator proof is handed to the
  evidence lane on the pushed head.
- NOT RUN: the camera itself (the Simulator has none; no iPhone on this host).

## Open Gaps

1. P0: the fatal JavaScript error itself. Read Settings > Diagnostics > Copy crash report on the owner's phone (build
   29950872 has the recorder). If it names app code, fix that line; if it is empty at the crash time, the abort came
   from another module's void method and this presenter does not cover it.
2. Device check of the `.overFullScreen` camera on iOS 27 (preview, status bar, Use Photo, Retake, Cancel).
