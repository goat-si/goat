# Native iOS S3: Threads tab RN parity

## Goal
The native iOS Threads tab (`apps/mobile-ios/Sources/Features/Threads/**`) behaves like the RN Threads tab at
`origin/goat2` `apps/mobile/src/**`: RN's filter row, Terminals roster, Priority / Threads / Working / Snoozed /
Settled list, swipe and long-press actions, empty states, search and persistence, in native SwiftUI. Closes
pass-1 TICKET-03 and the pass-2 Threads rows (U2-13, U2-14, U2-15, U2-16, U2-18 via U1-34, U2-19, U2-20,
U1-36, the tab side of U1-10 and U1-11).

## Baseline & Audit Evidence
- Base `origin/goat2_native_ios_trunk` 515bb36fae, later merged at f00421e61f (carries the navigator, #6525).
- RN reference `origin/goat2` 5ccb74afb3 (observed: `git diff HEAD origin/goat2 -- apps/mobile/src` empty).
- Observed gaps: native `ThreadSummary` has no settled, snoozed, working, branch, remote or capability data, and
  `GoatCoreClientProtocol` has none of the settle / snooze / rename / delete / mark-read / move calls.
- Audit rows corrected (inferred from RN source): the long-press menu also has Copy thread, Copy thread ID,
  Archive, Mark unread, Regenerate title and Auto-settle behavior; the "Threads" divider appears only under a
  Priority section (`threadListV2ListItems.ts:351-354`); New thread falls back to NewTaskProject.

## Decisions
- Missing calls live behind `ThreadListActionsClient` (Threads-owned); a client without it reports an empty
  snapshot and the tab shows RN's legacy branch (Copy thread, Copy thread ID, Archive, Pin, remote Stop).
- Shelf and row rules are pure Swift ports (`ThreadListPartition`, `ThreadRowActionResolver`) because no iOS
  client wires `goat2-client-core` yet; they should move to Rust when the FFI lands.
- Search ranks with a Swift port of RN's palette scoring (`ThreadsSearchRanking`).
- Destinations go through `GoatNavigator` and appear only when a registered screen draws the route.
- Hooks outside the lane: `CutoverGatedGoatCoreClient.gated(_:_:)`; `WorkspaceViewModel` drops
  `pendingThreadsFilterScope` / `openArchivedThreads` (no production caller).

## Work Log
- Plan unit and two plan-audit rounds (codex grok-4.7, then dispositions); workers W1 Terminals roster,
  W2 custom snooze sheet, W3 search ranking (codex grok-4.7 high).
- Code review: two rounds on codex gpt-6.1-terra xhigh. In-lane findings fixed; two P1s depend on other lanes:
  the shell's New thread entry points (#6531) and the fleet machine selection (#6536).

## Verification
- `swift test` (package, macOS host): 710 tests, 0 failures, 8 skipped (opt-in snapshot cases).
- `swift build -Xswiftc -warnings-as-errors`: exit 0.
- `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD`: 0 findings.
- Red evidence: terminal `closed` rule tests failed before the fix (6 failures); three rule mutations
  (divider, queued send, operate scope) each failed their suites.
- Simulator: Debug app on the shared iPhone simulator with the preview demo flag; shelves rendered, a seeded
  shelf preference survived relaunch. Headless `UIHostingController` renders of 11 states, Light and Dark.
- NOT RUN: interactive simulator capture through Phone Use (`device_access_disabled` for this thread).
- NOT RUN: Release / Hermes-equivalent build (not required for this native lane's fast loop).

## Open
- Wire `FleetUIStore.selectedEnvironmentId` as the machine filter once #6536 lands.
- Register New thread / New terminal routes (#6531 and the draft lane); the tab already calls them.
- Missing client calls and data: see the PR description.
