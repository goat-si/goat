# iOS Build 29 integration

## Goal

One branch, pr/ios-native-tf29-build29, that holds the five Build 29 lanes on goat2 with version 1.0.0 (29).

## Baseline

- Base: goat2 at d3b10e6e8c. It has Build 28 (#7194) and the core changes #7168, #7169, #7170 and #7173.
- Picked in this order, only the commits of each lane:

| Lane | Commits |
|---|---|
| L3 shared-core lifts | b944312df8..131720f5bc |
| L1 store compliance | bba27b6504..9fa6b81915 |
| L4 blank feed and browser | a2bc885377..994ebe2b40 |
| L2 localization | bba27b6504..8d7b2cae3a |
| L5 Inbox | bf9b249018..a23d07c4a1 |

## Decisions

- GoatCoreModels.swift keeps chatThreadIDs, faceFacts and the new isMain.
- AddEnvironmentView.swift keeps the note about AI providers, the page anchor and the place of the scan card.
- CloudAccountModels.swift takes the localized texts of L2. The signed-out header is the one of L1, which names no provider.
- The Inbox parts of LiveGoatCoreClientFrames take L5. The Build 28 lookup by request id and its carried helper are gone.
- Found while integrating: when a paired computer was away, the core sent the answer through the hub, but the app read the thread
  from the computer that was away and failed. loadInboxRequest now reads the thread the way the answer goes.
- Two tests in Build28HostWireTests changed, because the shared core has other rules than the Build 28 lookup:
  - The hub test now has a thread log. A summary is read before it is answered, and both the read and the answer use the hub.
  - A request id that two threads share was answered on the newest one. It is refused now, and a reference with its thread works.

## Verification Proofs

Observed on 7b2fd23542, the last code commit.

| Check | Result |
|---|---|
| swift build --build-tests -Xswiftc -warnings-as-errors | passed, 0 warnings |
| swift test | 6,513 XCTest, 89 skipped, 0 failures. 878 Swift Testing, 0 failures |
| Both remote browser suites and the work dot test, 10 runs alone | 42 tests each, 0 failures |
| Hub test before the loadInboxRequest fix | failed, the read went to the computer that was away |
| Localizable.xcstrings | 2,887 keys, 9 languages, none empty, equal to L2 |
| check-native-mobile-ratchets.ts, check-discipline.ts | pass, 0 findings |

- NOT RUN: an iOS build that links the Rust core, a simulator or phone, screenshots, CI, TestFlight, an independent review.

## Remaining Work

- Rebuild the xcframework from this base before shipping. swift test on a Mac uses Swift stand-ins for the core.
