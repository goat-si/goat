# Android Beta .28: the Inbox on the shared core (Wave A3b, PR B)

Branch `goat2_android_b28_l3_inbox_core_ffi`, based on `goat2` at 7359f054a1. No pull request: the Beta .28 integration takes the branch.
The shared half is [2026-12-23-core-inbox-requests.md](./2026-12-23-core-inbox-requests.md) (#7169).

## Goal
A phone paired with several computers lists each request once and answers the one on screen, on the computer that asks, by the rules that iOS and Web
have too. Android keeps no copy of those rules.

## What moved

| Gone from Kotlin | Now |
|---|---|
| `InboxFleetFanInDedup.kt` (270 lines), the join in `LiveGoatCoreClientFrames.publishInbox`, the filter in `LiveInboxAndThreadsActions` | `InboxFleetHandle.rows` |
| `inboxMetaById`, the map keyed by request id (P2-1) | `InboxFleetHandle.find` and `answer_target` |
| `LiveInboxThreadRequests.kt` (254 lines): open requests, matching, whether a request is whole | `inbox_open_requests`, `inbox_match_request` |
| `InboxRequestState` and its rules in `LiveInboxRequestLoader.kt` (155 lines) | `inbox_request_transition` |
| The outcome of each answer, per kind | `inbox_action_command`, `inbox_available_actions` |

`InboxRequestFailure` and `InboxAnswerID`, which the brief names, exist only on iOS.

The app keeps what a card draws (`LiveInboxLists.kt`, `LiveInboxRequestContent.kt`), reading a thread (`LiveInboxCards.kt`), and
`deduplicateDecisionRecords`, as the contract says.

## The four rules of the contract
1. `LiveInboxCards.submit` sends only after `Submit` was applied. `answer_target` gets the request that was read from the thread.
2. A notification passes its thread id. When its computer has no current list, a request it names in full is sent to that computer, which checks it.
   Without that, "Approve" on a notification would fail while the app is still connecting.
3. A listed secret is read from its thread first, also when it is answered from the thread screen or declined.
4. `acceptAlways` is not offered or sent for an approval. A sign-in still takes it.

## What a person notices
- A summary from a hub hides as soon as the computer that asks lists anything for that thread. Before, a question from the hub could stand beside it.
- The newest request comes first.
- A request answered on this phone says that it waits, until the list drops it. One that closed elsewhere says so (new text, nine languages).
- A secret card keeps "Open in thread" while its thread is being read.

## Size
Counted with git diff --numstat 7359f054a1.

| | Added | Deleted | Net |
|---|---|---|---|
| Production Kotlin (main, uniffiDirect, uniffiStub) | 1165 | 1167 | -2 |
| Tests, including the stand-in | 1000 | 113 | +887 |

The rules left Kotlin (679 lines in the three deleted files), but production Kotlin did not shrink by that much. The typed bridge
(InboxCoreContracts, DirectInboxUniFfi, 235 lines), the lists (179), the cards (281) and the card content (137) took their place. Part of
that is new behaviour: one request at a time per card, the refusal of a saved answer, and reading a listed secret first.

## Tests without the library
JVM tests have no Rust library. `uniffiStub` finds `InboxCoreStandIn` through `ServiceLoader`. That class exists only in the test sources, so no app
contains it. `InboxCoreGoldenTest` replays the shared vectors through the bridge and through the stand-in, and compares both on three thread logs, for
which there are no shared vectors.

## Verification Proofs
Android commands ran with JDK 17, --max-workers=1 and -Xmx4g. Cargo ran with -j 1.

- Real Rust library, --tests '*Inbox*' '*Beta26*' '*Beta10*': 407 tests, 2 failed. All shared vectors (InboxCoreGoldenTest) and all Beta28InboxCoreTest
  tests passed. The two failures are under Open Gaps. This run needed a local change that is not committed, see Open Gaps.
- Full :app:testPreviewDebugUnitTest on a8de88d500: BUILD SUCCESSFUL. 4,986 tests, 0 failed, 14 skipped, and the Compose task with 699 tests, 0 failed,
  1 skipped. Gradle reused the Compose result of the run before, which had the same code. That run had one failure in 4,986,
  AndroidTF5AShellPushResilienceTest.and_p0_2: the app also opens the client in the background, which can take the failure the test plants. It passed
  alone and in the final run. This branch does not change that code.
- node scripts/check-native-mobile-ratchets.ts: all four 0 / 0.
- node scripts/check-discipline.ts 7359f054a1: 0 findings.
- Review by Opus 5.6 (high), round 1 on d32ca9a8ff: two P1, two P2, three P3. Both P1, both P2 and one P3 are fixed in a8de88d500. The regression tests
  for the P1 and P2 findings failed before the fixes and pass after them.
- Round 2 on a8de88d500: PASS, no P0 or P1.

## Open Gaps
- The real library rejects the namespaces of the cloud vault when several Robolectric tests open it in one process. The runs with the real library used a
  local change to DirectCloudAuthUniFfi that makes the namespace unique. It is not in this branch.
- With the real library, Beta15InboxLibraryProvidersP0Test.p0_s4_01 fails, also when it runs with few others: a file of exactly 50 MB is downloaded. It
  tests the file viewer, which this branch does not change. NOT RUN: the same test with the real library on the base commit.
- InboxCardInteractionTest failed in that run and passes when each Compose test class has its own process, as the full suite runs it. A --tests filter
  turns that off.
- Two hubs can give two rows with one item id, and the rows then share a card (review P3).
- The identity of an unconfirmed secret answer is a 32-bit hash that stays in memory (review P3). It lets the same answer go again with the same key.
- Review round 2, P2, already in the base: a secret that only a hub lists has no request id, and its card on the thread screen sends the item id instead, so
  the answer fails there (ThreadRequestWireParser.kt:303). The Inbox card can answer it.
- Review round 2, P3: a socket that is replaced without a disconnect keeps the old list current for a moment, so a notification answered then can be refused.
- Review round 2, P3: no new test covers a computer that drops its own connection while the hub relays it, the secret route, the badge count then, or
  the handoff filter in InboxQueueViewModel.
- NOT RUN: an emulator, a phone, and screenshots.
