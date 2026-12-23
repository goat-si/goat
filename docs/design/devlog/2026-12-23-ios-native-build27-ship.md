# iOS Build 27: release

## Goal

TestFlight 1.0.0 (27) of the native iOS app, uploaded before its pull request merges. The lanes and decisions behind it are in
`2026-12-23-ios-b27-central-integration.md`.

## Baseline & Audit Evidence

- Built and uploaded from 56dcaedb60, which is 8d3902fc08 with goat2 36bf4da4ac merged and the three commits below.
- App Store Connect build 058b5a75-eefe-44d2-90b1-a71533bd61d3. Processed as valid and in testing for Internal and GOAT 2 Native
  Beta since 2026-12-23 23:59 KST.
- Build 26 had landed on goat2 as one squash (#7143) with the iOS tree this branch already had, so the merge keeps this branch's
  `apps/mobile-ios` whole and takes everything else from goat2.

## What the release added

- **Swiping through a gallery** (owner report: images did not turn with a sideways swipe). SwiftUI drags on the pages and on each image took
  the touch before the pages could turn, even at normal size, where their handlers did nothing. The drag that moves an image is now on only
  while it is zoomed. Closing by a vertical drag is a UIKit pan that refuses a sideways one before it starts (`MediaViewerPan.swift`). This
  covers thread media, the media lightbox, Media Studio and the images of a review comment. The last one was not in the report and had the
  same fault.
- The mask that turns the drag off is `.subviews`. `.none` would also turn off the pinch below it.
- **Menu chips on iOS 27.** All projects and the seven pull request filters are Menus. iOS 27 stretches glass inside a Menu over its whole
  44 pt touch area, also when the button style draws it. The lane had measured on iOS 26.0 only. The pill is now drawn behind the Menu.
- The seeded test host has a thread with four images (`--open-thread gallery`).

## Size

| Bytes | Build 26 | Build 27 | Change |
|---|---|---|---|
| Signed IPA | 85,180,119 | 85,968,120 | 0.9% larger |
| Archived main binary, stripped | 104,725,328 | 105,423,328 | 0.7% larger |
| App inside the archive | 108,437,344 | 109,392,006 | 0.9% larger |
| Rust library, device slice | 56,194,168 | 56,351,944 | 0.3% larger |
| Rust library, simulator slice | 56,087,096 | 56,244,608 | 0.3% larger |

## Review

Independent review by Claude Opus 5.6 at high effort, reading only.

| Round | Range | Result |
|---|---|---|
| 1 | d347f32ab7 and 9dedcfc30b | 1 P1, 4 P3. The P1 was a page that turned while a review image was zoomed. It and two P3 are fixed in b3b76d2205 |
| 2 | d347f32ab7..56dcaedb60 | PASS, 0 P0, 0 P1, 0 P2, 2 P3. One is the chip test, which now fails when the pill moves back into the Menu |

9dedcfc30b, the line that had not been reviewed before, hides no failure.

## Verification Proofs

On 56dcaedb60, the uploaded commit:

- `swift test` on macOS 27.0: 6,172 XCTest, 87 skipped, 0 failures, and 871 Swift Testing passed. On the release Mac, whose macOS 27.2 is a
  beta, d347f32ab7 had one failure, `testTheWorkDotStopsWhenTheAppGoesAway`, known there since Build 24.
- iOS 27.0 simulator with the Rust core linked: `testAMessageLinkOpensOnlyPlacesInTheApp`, `testAThreadLinkThatNamesItsMachineOpensThere` and
  the 9 tests of the gallery and chip suites, 11 of 11.
- Rust framework: 2,902 exported functions in each slice, as in Build 26. No `ring`.
- Archive and both Release simulator apps with the core linked: 0 warnings. Discipline 0 findings, ratchets passed.
- Signed IPA: Apple Distribution, 1.0.0 (27), release Pen channel, signature verified, dSYM matches the binary.
- Release app of the shipping variant: opens past the splash screen into the live UI, unpaired. No crash report.
- Release Dev variant, paired to an isolated seeded host and driven through Phone Use:
  - Gallery: 1/4, swipe left 2/4, swipe right 1/4, swipe down closes it. A Debug build of the sources before the fix stayed on 3/4 after two
    swipes left.
  - The chips of the Threads list are level in Light and Dark. Before the fix All projects stood 10 pt taller.
  - Goal line of 44 pt in Light and Dark, and the search button of the Bots header with three bots.
- Double tap and pinch, with a throw-away UI test, because two taps through Phone Use are too far apart: both zoom in and out, a zoomed image
  keeps its page and does not close, and the pages turn again at normal size.

The goal and the two extra bots came from a scratch copy of the seeded host's script. The checks on the final head are in the pull request.

## Open Gaps

1. A thread link opened within seconds of a first pairing can jump back to the thread list. Seen in two of the three pairings where it could
   be told. A thread opened later stayed open for the minute it was watched. The cause was not looked for.
2. P3: a pressed menu chip dims its words and not its pill.
3. P3: a zoomed image of a review comment cannot be moved. It never could.
4. P3: a note about an oversized file, added while a slow message is on its way, can disappear when that message turns out to have
   arrived. Older than 9dedcfc30b.
5. The Rust library has no debug symbols in App Store Connect, so its frames in crash reports have no names.

NOT RUN: a physical phone, real machines, the pull request filters on iOS 27, an open filter menu, the lightbox, Media Studio and review-comment
viewers on a simulator (the change there is covered by tests and review), an iOS 18 or 26 simulator, and the full test suite with the Rust core.
