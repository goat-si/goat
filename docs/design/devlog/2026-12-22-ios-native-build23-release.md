# iOS native Build 23: release

TestFlight 1.0.0 (23) of the native iOS app. The branches and decisions behind it are in
`2026-12-22-ios-build23-central-integration.md`.

- Built and uploaded from b2fa936e05, which merges goat2 0d6a765007. Later commits on the branch change only this
  entry and test files, not the app.
- App Store Connect build 2133dd7f-b2c0-4345-89a8-0dc43028f04f, in testing for GOAT 2 Native Beta and Internal since
  2026-12-22 23:20 KST.
- The owner chose to upload before the pull request merged, and to distribute with the test failures below known.

## Size

| | Build 22 | Build 23 |
|---|---|---|
| Signed IPA | 87,087,934 | 80,224,680 (7.9% smaller) |
| Archived main binary, stripped | 115,050,048 | 102,199,808 (11.2% smaller) |

Bytes. The app inside the Build 23 archive is 104,883,407 bytes. Build 22's app total was not recorded the same way.

## Checks on b2fa936e05

- Rust client framework built once from the Wave 22-R sources: 2,828 exported functions in the device and the simulator
  slice (2,756 in Build 22).
- `swift build --build-tests -Xswiftc -warnings-as-errors` passed with 0 warnings. Discipline 0 findings, Swift file
  size ratchet 0 / 0.
- Signed IPA: Apple Distribution, version 1.0.0 (23), release Pen channel, signature verified.
- The Release simulator app opened past the splash screen into the live UI. No crash report was written.
- The same commit as the Dev variant, paired to an isolated seeded host: Threads, thread detail and Bots in Light and
  Dark, Storage in Light. The composer is one row. `@Browser` shows as `@Browser` in the composer and in the sent
  message.

## Tests with the Rust core on a simulator

The macOS run in CI does not link the Rust core. This run did: 156 test classes, 1,909 tests, 1,895 passed, 14 failed.
No P0 or P1 fault was found in the 14.

| Test | Cause |
|---|---|
| Build19ModelSwitchResendTests, checkpoint request cards | Test data has no `requestId`, which the contract requires |
| Build21WorktreesQueueGitBrowserTests, history backfill | Test data has no `cursor`, which every host sends |
| I12LivePendingOutboxTests, outbox wake | The test writes past the client, so its empty-outbox cache stays |
| Build20FfiWire4BinaryWsVoicePtyTests, voice settings | Test data contains entries no host sends |
| Build20FfiWire4BinaryWsVoicePtyTests, old terminal JSON | Rust reads a non-boolean `gap` or `reset` as false. Hosts send booleans |
| Build18InboxNotesPRsUsageTests, notes editing | The test bridge has no Rust notes store |
| LiveTF5FPrsGitNotesTests, notes and start work | The test puts the draft in the shared store. With the Rust core the client reads its own |
| WaveArchIOSMig0708Tests, live view curtain | Rust keeps the curtain closed until a frame says it is clear |
| Build20FfiWire1CoreSupervisorTests, unattached bridge | Throws only when the Rust core is not linked |
| Build19HapticsOverridesDriversTests | The first haptic is in a macOS-only block, so later counts are one off |
| LiveTF5iOSPerfOptTests, cache trim | With the Rust core this cache is never filled |
| Build23StorageMediaCacheTests, URL cache purge | Failed on the first run, passed the next 2. Probably a race with the cache's first write |
| Build11CorePerfFixesTests, 20 host burst | Failed on the first run at 13 s, passed the next 2 at 0.05 s |
| Build17AutomationFoldTests, scheduled task title | App fault, see Open gaps 1 |

Most causes come from reading the code against the contracts. The last run of the notes test was traced: the list loads,
a read error reaches the caller, and only the draft step fails.

## Native iOS job in CI

The first run on 40fefe7343 never got a runner. The second ran 4,884 tests and 4 failed. No app code changed for them.

- Build23HostRebootReconnectTests, a removed phone that must pair again: the fake bridge delivered the refusal reason
  after the close. Delivering it late on purpose gives the same failure. The app is safe, because Rust stores the reason
  first (`pen_bridge.rs`). The fake now does the same.
- LiveWave2AThreadPerfAndParityTests, queued edit: the message was queued while connected, so the automatic send could
  race the test. It is now queued offline.
- Build23StorageMediaCacheTests, two GIF tests: only the first frame was ever seen. That is the app's behaviour with
  Reduce Motion on, which is the likely setting on the runner. The tests now check the behaviour for either setting.

On 032cf77c6b the job twice got no runner. The third attempt ran: those four tests passed and two others failed. The
same commit passed all three steps on another Mac (Xcode 27.0): 4,884 tests, 84 skipped, 0 failures.

- Build13RealPoolBotsP0FixesTests, bots still loading: the test read the attempt count, then the workspace. The second
  attempt can answer in between. The test now reads the count again after the workspace.
- M3IntiOSThreadList6718Tests, provider subscription: the client registers a socket just before it sends the first
  subscriptions, and the test could look between the two. It now waits for the drain queue.

With a delay added at each of those points both tests failed the same way, and passed once fixed. The app sends the
subscriptions and keeps the loading state either way. Build and tests took 18 min 39 s of the job's 20 minutes, with the
iOS Simulator build still to run, so that limit is too short. Raising it here made CI run the Rust checks, and Fast
Windows Rust check timed out twice at 30 minutes with no compile error. The change was taken out of this branch and
needs its own pull request.

6fd79d09f3 passed the same three steps on another Mac (Xcode 27.0): 4,884 tests, 84 skipped, 0 failures. GitHub had no
Mac for it. The owner approved merging on that result, without the Native iOS job.

## Open gaps

1. A scheduled task row shows the first line of its prompt and not the task name (P3, also in Build 22). Rust returns
   `tasks` as a map keyed by id (`settings_suite/types.rs`), and `ThreadAutomationMessageRowView.swift` expects a list.
2. Two or more open requests restored from a checkpoint can be listed in reverse order (P3, also in Build 22). Found by
   reading `LiveGoatCoreClientThreadPageProjection.swift`, not reproduced.
3. The tests above need test data that works with the Rust core linked.
4. The Environment caches heading on the Storage page had nothing under it with one paired host.
5. On a 27.2 beta whose Foundation lacks the Date comparisons <= and >=, code that uses them crashes. It was seen in
   tests on a Mac with such a beta. The app imports both functions. Not tested on an iPhone beta.
6. The Rust hold for uncertain outbox messages stays off, as in the integration.

NOT RUN: a physical phone, a live host restart, a check against real machines, the full test suite with the Rust core.
