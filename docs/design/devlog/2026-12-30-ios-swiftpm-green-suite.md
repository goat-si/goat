# Green iOS SwiftPM suite

## Goal

`swift test` for the whole `apps/mobile-ios` package passes with no failure and no hang, so the result says something about a change again.

## Baseline & Audit Evidence

Observed on 2026-12-30 at `204e1710d3`: 30 cases did not pass (29 failed, 1 hung the run). They have five causes.

| Cases | Cause | Kind |
|---|---|---|
| 21 in `FirstCardsRaceTests`, `FirstCardsRequestTests`, `LaunchedConnectionsTests`, `LaunchedPagingTests`, `MainListFillTests`, `MarkAllReadPriorityTests`, `SideChatResumeTests` | Since #7947 the client ignores a managed socket ID it is not dialing (`LiveGoatCoreClient+Transport.swift:237-241`). The shared `LaunchedHost` made up the ID of its second connection. | Harness |
| 4 offline cases in `Build24E2EDraftsLinksTests`, `LiveWaveWireIOS2Tests`, `Build26ThreadStateTests` | Since #7879 opening a thread dials its computer (`LiveGoatCoreClient+ThreadOpen.swift:228-231`). The fake bridge accepts every dial, so the offline computer came online. | Harness |
| 3 in `LiveTF3GoatBotParityTests` (one hung) and `Build20NewTaskBotMenusW5BTests` | Since #7879 a bot message that loses its connection goes back to the queue. The outbox told no one, so the chat row stayed on "Sending" without Retry, Edit or Delete. | Production bug, outdated expectation |
| 1 in `Build19AppleSignInDeepLinksTests` | Since #7879 a push that names a request opens Decisions. The test expected the Inbox. | Outdated expectation |
| 1 in `CrashSweepWave2Tests` | Two Settings models built a dictionary from machine records with `uniqueKeysWithValues`, which ends the app when an ID comes twice. | Production bug |
| 1 in `Build22ThreadListGroupsTests`, intermittent, seen once in three full runs | `Build21ExtensionsPushLinksBgSyncTests` left a share in the shared in-memory handoff. Any later draft store can replay it as a second draft. | Test leak |

The hang: `retry(rowID:)` does nothing for a row on "Sending", so no second send happened, and the test waited for one on a continuation that nobody resumed.

## Decisions

- The outbox reports every message that waits after a lost connection or a timeout stopped the queue, and only the chat that holds the message acts on it. The row uses the existing waiting state: "Waiting for connection" while the bot is away, "Not delivered" with Retry once it is back. A row that the same words from another phone had replaced returns. An independent read-only audit found this defect. The first plan only changed the test.
- `LaunchedHost` now dials through the client and reports that socket as connected, so the tests take the path of the app.
- Retry on a message that still waits keeps its place in the file store, as in the Rust core. GOAT 1 keeps the place on every retry (`packages/client-runtime/src/goatBot/sendQueue.ts:184-190` at `bd37d35b33`).
- `ScriptedGoatBotService.arrived` gives up after 10 s and fails the test. Before, a call that never came hung the whole run.
- No case was deleted, skipped or given a fixed sleep.
- `Build26ThreadStateTests.swift` belongs to the open #7948. Its case passes through the shared `SlowNetHost`, and the file is unchanged.

## Active Branches/SHAs

| Branch | Scope | Base |
|---|---|---|
| `fix/ios-swiftpm-green-suite` | this entry | `goat2` after #7973 and #7956 landed |

## Verification Proofs

Observed on the working tree over `e4cdcaf8e0`.

- With the new tests and without the production changes, both `LiveTF3GoatBotParityTests` cases and the `CrashSweepWave2Tests` case failed, and the run ended by itself.
- With a temporary pause before its last check, the `Build22ThreadListGroupsTests` case failed after the leaking test and passed once the leak was gone.
- Since #7941 the rules of the Threads list are only in Rust, so no single run covers the package. The supported way is that of `.github/workflows/native-ios.yml`: one run without the core that skips the suites in `apps/mobile-ios/Tests/rust-list-tests.txt`, and one with the macOS core (`native/goat-pen-rs/scripts/build-goat-pen-rs.sh macos`, then `apps/mobile-ios/scripts/sync-goat-client-core.sh`) that runs only those.
- On `781f9ac788` with this change, both builds passed with warnings as errors, and both runs passed three times in a row: 4,253 XCTest cases (14 skipped) with 440 Swift Testing cases, and 497 XCTest cases with the core.

NOT RUN: a device, and the bot outbox on the Rust store, since the tests use the file store.

## Open Gaps

1. The Rust outbox puts a message back with `Failed` and then `Retry`, and `Retry` moves it behind messages that waited after it (`crates/goat2-client-core/src/domains/bot_session/outbox.rs`). Only the file store keeps the order after a lost connection. Next step: an in-place requeue in the core with a two-message test.
2. "This bot is no longer available" counts as a lost connection, so it is tried again each time and holds the queue (`GoatBotFullViewModel+Composer.swift`, `classifySendFailure`).
3. The saved list of paired computers is loaded without removing an ID that comes twice (`NativePairedMachineStore.swift`).
4. `native-ios.yml` builds the package without the core and then again with it. The second build reused the objects of the first on the Mac used here, and the first list test stopped with "GoatClientCore, which is not linked". After removing `.build` it passed. Next step: remove `.build` before the second build in that workflow.
5. All suites in one run with the core linked is not a supported mode: 27 XCTest cases and 1 Swift Testing case outside `rust-list-tests.txt` expect the Swift stand-ins. The XCTest cases fail the same way without this change.
