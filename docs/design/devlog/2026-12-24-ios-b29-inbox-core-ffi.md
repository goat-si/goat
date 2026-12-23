# iOS Build 29: the Inbox uses the shared core (Wave A3b, PR B)

## Goal

iOS lists each open request once, and an answer goes to the request on screen, on the computer that asks, or nowhere. The
rules come from the shared core of #7169 (7359f054a1). The Swift copies of them are gone.

## Baseline & Audit Evidence

Baseline is bf9b249018 (goat2, with #7169).

- Observed: iOS kept one map by item id and request id for all computers. A hub's list replaced the entry of the computer
  that asks, and the hub's next list removed it (P1-3).
- Observed: the joined list, the search for a request in its thread and the state of a request each had their own Swift rules.
- Observed: four Swift concurrency warnings of #7165 in the pairing screens. They are fixed with the same lines as in
  goat2_ios_b29_l3_core_ffi_lifts.

## Decisions

- **Deleted.** InboxRelayDedup.swift, InboxRequestMatcher.swift, inboxMetaByID, InboxRequestFailure, InboxAnswerID and the
  Swift state enum. InboxRequestState is now a name for the core's state.
- **Kept in the app.** The cards themselves, by computer and item id, and the encoding of a hub's thread ids. iOS has no
  deduplicateDecisionRecords.
- **Names.** The app calls the generated FfiInbox names directly. swift test on a Mac has no Rust core, so two stand-in files
  declare the same names there (#if !canImport(GoatClientCore)). The core's own vectors check them.
- **Rule 1.** Every answer from a card goes through Submit first and is sent only when the core applied it. A staged approval submits
  when it is staged, so a later list cannot change its request. Undo opens it again.
- **Rule 2.** Notification and watch answers name the computer and the thread. A notification for a summary reads the thread
  first, because its request may have been replaced. One that comes before the list goes to the thread it names.
- **Rule 3.** A listed secret request is always read from its thread before it can be answered.
- **Rule 4.** acceptAlways is not offered in the Inbox for an approval. It is not sent for one either, also not from a thread.
- **Connections.** Every lookup tells the core which computers are connected now.
- **Node ids.** A computer can have several. The core gets the one that hubs use in their lists.
- **Older lists.** "from.host" and "clamped" are rewritten to "machine" and "truncated" for the core.
- **Files of another lane.** InboxParity.swift lost its call of the old joining function, and InboxRequestCopy.swift names the
  core's phases. No words changed.

Changed test expectations: acceptAlways (four tests), a listed secret that was answered without its thread (three tests), and
a second answer from the same card. The joining test now sends real lists through the client. The Build 27 tests only got the
new phase names.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_ios_b29_l5_inbox_core_ffi | iOS-B29-L5 | this entry | f0545c96cb plus this file (2026-12-24) |

Swift lines against bf9b249018:

| Part | Added | Removed | Net |
|---|---|---|---|
| Sources | 1,316 | 881 | +435 |
| of that, stand-ins left out of the app | 583 | 0 | +583 |
| Sources in the app | 733 | 881 | -148 |
| Tests | 603 | 126 | +477 |

## Verification Proofs

Observed on f0545c96cb.

| Check | Result |
|---|---|
| swift build --build-tests | 0 errors, 0 warnings |
| swift test | 6,212 XCTest, 87 skipped, 0 failures. 871 Swift Testing, 0 failures |
| build-goat-pen-rs.sh macos | passed, bindings generated from this base |
| swift test linked with the real core on macOS, in a scratch copy, for the Inbox, answer, notification, watch and secret suites | 462 tests, 4 fail. All Inbox tests pass, and the core's vectors too |
| The four failing tests on bf9b249018 with the real core | fail there too |
| check-native-mobile-ratchets.ts, check-discipline.ts | pass, 0 findings |

The scratch copy linked the core on macOS and had a stub for one existing iOS-only helper (finishShake). The four tests are about
notes, thread checkpoints, nested lists and a fixture that the copy does not have.

On the baseline, 6,195 XCTest ran with one failure. It came from a stand-in file of this lane that was added to the folder during
that run.

Independent review (Opus 5.6, high) of 5020a1392c: PASS, no P0 or P1. Its two P2 (no Retry after a late refusal and a failed
read, and a late Undo tap that opened a sent answer) and three P3 are fixed in f0545c96cb. No reviewer has read those fixes.

- NOT RUN: an iOS build that links the core, a simulator, a phone with two computers, a real notification or watch, CI.
- NOT RUN: a check of what GOAT 1 does here.

## Open Gaps

1. Merging with the Build 28 lanes conflicts in LiveGoatCoreClientFrames.swift and LiveGoatCoreClientFrames+Ingestion.swift.
   Build 28 has a first fix of P1-3 there (inboxMetaByID by computer, replaceInboxMetasLocked, carried). Take this lane's
   side: the core replaces it.
2. The integration build has to regenerate the xcframework from goat2 with #7169. Older bindings do not compile.
3. The approval card in a thread can still show acceptAlways. Tapping it is refused on the phone.
4. The pull request needs native screenshots of the Inbox. None exist yet.
