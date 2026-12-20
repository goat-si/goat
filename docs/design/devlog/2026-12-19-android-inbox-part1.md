# Android Inbox part 1

Base: `197f25ec0f`, stacked on the Android Bots fleet components. Scope: queue presentation and preview seam; response actions and Decisions route follow in the next task.

Plan: replace the fabricated bucket screen with the RN decision queue presentation (`apps/mobile/src/features/workspace/InboxTabScreen.tsx`), keep selection in `FleetSelectionStore`, gate navigation on the registered routes, and retain the shell's independent dock badge. Add behavioral tests, then headless shell captures in both themes. Verify with the lane's locked Gradle tasks and `scripts/check-discipline.ts`.

Queue rule proof: isolated Kotlin compiler and JUnitCore ran `InboxQueueRulesTest`: 5 tests, 0 failures. The pre-implementation compilation failed on missing queue rule symbols; it did not execute behavior assertions, so behavioral red-first is not proved. The locked Gradle test was started separately.

At `992f3977f4`, `node scripts/check-discipline.ts origin/goat2_native_android_trunk HEAD` reported 0 findings. This is an interim result; rerun on the final head.

The locked `:app:testPreviewDebugUnitTest --tests si.goat.mobile.ui.features.inbox.InboxQueueRulesTest` compiled the Android debug app and passed 5 tests with no skips or failures. Later UI and localization changes require the full gate to run on the final work. The Inbox copy comes from the nine RN catalogs; accessibility expansion states use Android SDK translations. A separate test checks format-argument parity.

Part 1 deliberately shows read-only expanded summaries and a minimal single-item Focus view. Approval and question operations, live queue binding, and the Decisions route are deferred to the next slice. Legacy Inbox client methods remain for their existing consumers and security tests; the fabricated bucket presentation and cached banners are removed from the screen.

The locked `:app:testPreviewDebugUnitTest :app:testPreviewReleaseUnitTest :app:assemblePreviewDebug` completed successfully. Each unit task reported 705 tests, zero failures and one skip (`Wave12GHeadlessRenderTest.rendersEveryWave12GScreenInLightAndDark`). The separate Inbox contact-sheet task produced ten captures; visual inspection found the machine pill label missing in the horizontally scrolling row and the initial loading skeleton missing. A follow-up constrains the shared pill and adds the RN skeleton. The full gate and captures must be repeated after that UI change.

After the follow-up, the same unit and assembly tasks and the Inbox contact-sheet task completed successfully. All ten images were inspected: the machine label and loading placeholders are visible in both themes. The kind-filter capture initially selected an off-screen chip through test semantics; the test now scrolls the chip into view. Its Gradle task reported BUILD SUCCESSFUL and the JUnit XML reports 1 test, 0 skips and 0 failures; the wrapper then printed a parse error after Gradle completed. All ten regenerated images were inspected under `apps/mobile-android/app/build/outputs/a2-inbox/`.

`node scripts/check-discipline.ts origin/goat2_native_android_trunk HEAD` reported 0 findings at `8c1f538768`; rerun after this documentation update. The locked `--stop` command reported no Gradle daemons running. No emulator run was requested or performed.
