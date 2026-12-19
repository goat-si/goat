# Native iOS background work sheet

Base: `9d460fa27cee194743cfe003f76c1c38c72ffcce` (`goat2_nt_ios_s6h_chrome_nav`). Scope: add the typed native subscription seam, preview, RN-derived presentation and stop adapter, and register the sheet. The lead owns the entry point and simulator evidence.

RN reference: `apps/mobile/src/features/threads/ThreadBackgroundWorkSheet.tsx:31-46,48-149,151-201`; `apps/mobile/src/features/threads/floating-working-status.ts:159-208,275-399`; `packages/client-runtime/src/state/threadExecution.ts:754-765,792-840`; `apps/mobile/src/Stack.tsx:994-1001` on `origin/goat2`.

Red-first: `cd apps/mobile-ios && swift test --filter ThreadBackgroundWorkTests` exited 1 before implementation because `ThreadBackgroundWork` and the presentation functions were undefined; no tests ran.

The subscription intentionally fails with `coreBindingNotAttached` until a real core producer supplies the collected, presented work, matching the existing agents seam. Loading and retry are native async states absent from RN's synchronous atom.

NOT RUN: simulator verification (assigned to lead).

Verification: `swift build --build-tests -Xswiftc -warnings-as-errors` passed; `swift test --filter 'ThreadBackgroundWork|FloatingWorkingStatus|ThreadAgents'` ran 21 tests with 0 failures; full `swift test` ran 1,873 XCTest tests with 40 skipped and 0 failures, plus 347 Swift Testing tests passed. Skipped snapshots need an iOS Simulator.
