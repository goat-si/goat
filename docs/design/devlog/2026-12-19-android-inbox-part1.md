# Android Inbox part 1

Base: `197f25ec0f`, stacked on the Android Bots fleet components. Scope: queue presentation and preview seam; response actions and Decisions route follow in the next task.

Plan: replace the fabricated bucket screen with the RN decision queue presentation (`apps/mobile/src/features/workspace/InboxTabScreen.tsx`), keep selection in `FleetSelectionStore`, gate navigation on the registered routes, and retain the shell's independent dock badge. Add behavioral tests, then headless shell captures in both themes. Verify with the lane's locked Gradle tasks and `scripts/check-discipline.ts`.

Queue rule proof: isolated Kotlin compiler and JUnitCore ran `InboxQueueRulesTest`: 5 tests, 0 failures. The pre-implementation compilation failed on missing queue rule symbols; it did not execute behavior assertions, so behavioral red-first is not proved. The locked Gradle test was started separately.

NOT RUN: Android unit and assemble gates, discipline check, and headless captures.
