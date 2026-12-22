# iOS native Build 23: central integration

Branch `pr/ios-native-tf23-build23`. Started from `goat2` at `84ee147b17`; `goat2` at `c5f407bb0c` (Wave 22-R) was merged in at the end.

## Merged branches

| Lane | Head | Merge commit |
|---|---|---|
| L1 schedules, memory, settings | `4264e9743e` | `609a996866` |
| L2 bots, channels, voice | `137dadf1a2` | `deb7b7d2e6` |
| L3 review, board, pull requests | `ac51420734` | `3c6b417c8a` |
| L4 size, math, translations | `f865e0ac1d` | `1bda574b61` |
| L5 thread detail, steer, sync | `e9e229b240` | `e06b38430b` |
| L6 repaired tests | `cb6a9e5388` | `e72ce125b2` |
| L7 host reboot and reconnect | `8372824099` | `8410c3de7f` |
| L8 storage and media cache | `a15aeb1acc` | `d3a237547b` |
| L9 stuck states | `1a919747c3` | `a3c6d08818` |

L10 changes the React Native app and has its own pull request, so it is not here.

## Changes made during integration

- L4 devlog committed (`9872f00296`), L7 patch applied (`a9d0823a12`), L9 patch applied (`5df4262485`).
- Feed images use `GoatAnimatedImageView`, Storage measures and clears video posters, and an outer fold without a `<summary>` keeps the titles of its inner folds (`ae23da54c2`).
- The composer does not mount `ThreadContextUsageMeterView`. `/status` works as before. The code of the pre-compact fork remains, but its only button was in that view, so nothing in the app opens it now.
- L4's catalog test found text from other lanes without translations. They were added in `db6038ad23`.

## Two bugs reported from a phone running Build 22

1. A sent message showed the `<goat_context version="1">` block and `[Capability: Browser; ref=capability_browser]`. `ThreadUserMessageText` now removes them from bubbles, queue rows, copied text, prompt links, find and previews. The same text inside code, or written by the user, stays.
2. The composer showed `[Browser](goat-context://v1/capability/capability_browser)`. It now shows `@Browser`. The draft keeps the link, so the host receives the same message format as before.

The first review and the follow-up work found related faults, fixed in `43a34fda55`:

- Editing a queued message, and sending one written offline, passed the raw link to the host.
- After a send, typing `@Browser` by hand attached the reference picked for the previous message.
- The mention menu opened again right after a pick.

The second review found that editing a new task queued offline had the same fault as editing a queued message. The thread then started with the raw link. An edited new task is now prepared the same way as one written from the start, and references removed from its text are no longer attached. Editing it while connected no longer sends the host an `edit_queued` request for a thread it does not have. Unsent tasks are listed by their readable text, and text sent as the feedback of a declined approval is prepared like a message.

With the fixes temporarily disabled, the new tests failed for display, mention state, the offline queue, queued edits, edited new tasks, unsent task titles, approval feedback and the menu. They pass with the fixes restored.

## Tests that failed now and then

- The Build 16 outbox retry test raced the automatic send. It now queues while offline (`b09e5ce1d7`).
- `M3IntiOSLiveNewTaskTests` checked the first subscriptions before the drain queue had sent them, and failed 1 of 40 runs. It now waits for the drain queue (`fc47bc1849`) and passed 150 of 150.

## Checks

The strict build, full tests, `GOAT2Native` simulator build, file size ratchet and discipline check run on the final commit. Their results are in the handoff report.

- A simulator build that links an existing Rust core passed on `43a34fda55` with 0 errors and 0 warnings. That core predates Wave 22-R.
- On a simulator, an earlier working copy opened to the live UI. Picking Browser showed `@Browser` and its chip in the composer.
- The first independent review, of `db6038ad23`, returned FAIL with three P1 findings. The second, of `ab2fd62fe7`, returned FAIL with one P1 and found no fault in the merges or patches. All four are fixed above. The verdict on the final commit is in the handoff report.

## Left for later

- Deleting a picked mention with the keyboard and typing `@Browser` again in the same draft attaches it again.
- Sent app and thread references use a readable link form that queue rows, Copy and Find show as written.
- New tasks and existing threads give the agent differently worded instructions for the same capability.
- The test for the mention menu covers its text logic, not the menu view.

## For the release build

SwiftPM can reuse a cached manifest from before `Vendor/GoatClientCoreFFI.xcframework` existed. The build then fails with `cannot find type 'RustBuffer' in scope`. `swift package --manifest-cache none dump-package` shows whether the framework is seen. In our case a second Xcode build with fresh derived data passed.

NOT RUN: Wave 22-R XCFramework build, Release build and boot check, version change to 1.0.0 (23), TestFlight upload, check on a physical phone, sending a message to a real host from the simulator.
