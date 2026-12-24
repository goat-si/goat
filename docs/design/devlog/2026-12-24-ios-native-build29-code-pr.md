# iOS Build 29: the code goes to goat2 first

## Goal

Land the six Build 29 lanes on goat2. **TestFlight 1.0.0 (29) is not uploaded.** It waits for #7205, which corrects the 3D bot faces
that came with #7165. The two do not ship apart.

## Baseline

- Base goat2 d3b10e6e8c, code commit 127bc662a3. The integration of lanes L1 to L5 is in `2026-12-24-ios-build29-integration.md`.
- Lane L6 was picked on top (87e285b501..69fba25bc6), without a conflict and without Rust files. See
  `2026-12-24-ios-b29-cross-thread-core-ffi.md`.

## Decisions

- The code lands before the TestFlight build, so the first archive of Build 29 comes after this pull request.
- The Inbox tab still hides requests of a paired computer that is offline, the rule of Build 17. The hub route of 7b2fd23542 therefore
  helps when a request is opened from a notification or the watch. Showing such requests in the tab would be a product change.

## Verification Proofs

On 127bc662a3:

| Check | Result |
|---|---|
| swift build --build-tests -Xswiftc -warnings-as-errors | passed, 0 warnings |
| swift test on a Mac | 6,524 XCTest, 89 skipped, 0 failures. 878 Swift Testing passed |
| build-goat-pen-rs.sh ios | passed, 3,008 exported functions in each slice (2,944 in Build 28) |
| Independent review of d3b10e6e8c..127bc662a3, Claude Opus 5.6, high, reading only | PASS, 0 P0, 0 P1, 4 P2, 2 P3 |

## Open from the review

1. P2: with two hubs, opening a request can read through the hub that is offline and fail, also on Retry. Nothing is sent. Older than this
   build.
2. P2: the feed keeps rows mounted without an upper limit in a long turn of short rows, or while the reader stays scrolled up.
3. P2: account deletion opens a web page. Someone with only a phone has to send an email there, which App Review can question.
4. P3: an answer whose outcome is unknown gets a new key when the retry takes another route. The request id stays the same.
5. P3: the @ list stays open after a space when several bots share the name. Sending is still refused.

NOT RUN: an iOS app build that finished with this Rust core linked, tests on a simulator, a live check on a simulator or phone, the opt-in
CI jobs, TestFlight.

## Remaining Work

- Take #7205, archive, test on the simulator and upload TestFlight 1.0.0 (29).
