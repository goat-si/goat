# iOS native Build 25: central integration

Branch `pr/ios-native-tf25-build25`, from Build 24 at `99b431961f`. `goat2` at `a37029c2f6` was merged first. It has #7061 (branching on
another computer), #7062, #7066 and #7053. #7077 had not merged.

## Merged branches

| Lane | Head | Merge commit |
|---|---|---|
| goat2 | `a37029c2f6` | `8da5447709` |
| SlowNet, threads open at once | `0377982760` | `d0c34e06ba` |
| I1 appearance and notifications | `e5979f3cb8` | `1e7677053a` |
| I2 thread list and inbox | `05ed8057ee` | `b7091d9383` |
| I3 and I7 New Task and connectors | `eff8a53243` | `f0cd06a1cb` |
| I4 menu, composer, approvals | `b45b87a0c2` | `a91b6e1a67` |
| I5 conversation feed | `46d7a0b010` | `826c8c4707` |
| I6 bots and voice | `59adf525c3` | `2ddb238b09` |
| I8 pairing, Notes, branching on another computer | `a3fb2d6257` | `00429f5b5d` |

Only `Localizable.xcstrings` had text conflicts, with I5 and I8. It was merged key by key. The result has 1,114 keys, which is every key
of every branch, and no two branches changed the same key differently.

## Changes made during integration

- **I4 patch** (`2530a5ae62`). New Task no longer preselects a model whose provider is signed out, as the project default or as the last
  one used. New Task and the bot model picker sync their stars with the computer.
- **Bots of a removed computer, PL-02** (`7ffa8c3007`). Removing a computer, or being removed by it, now also deletes its saved bots and
  faces and takes them off the Bots tab. The pairing row of a computer that removed this phone stays, so the saved bots would have
  stayed on screen without the last step. After pairing again the same bots are saved again.
- **Work locally** (`00f393daee`), from review round 1. After a failed setup was tried again, the card still offered Work locally. A tap
  started a second thread with the message that the retried setup runs too. It is now offered only while the messages really wait, and
  that is checked again after the files were sent. An accepted retry counts even when the next page does not arrive.
- **Search hits** (`e103dc6328`), from review round 1. A hit newer than the saved messages failed with "Couldn't reach that message",
  because the search ended before the first page arrived. It now waits for that page.
- `case .clientPong` was already on `goat2` with #7062, so nothing was added.

Each of these fixes has a test that failed before it.

## The core of this branch

This Mac has no Rust targets for iOS, so `build-goat-pen-rs.sh macos` built the core and its Swift bindings from this branch's Rust.
The app and its tests, at `7ffa8c3007`, compile against them in a scratch copy, with `clientPong` and `remoteConversationBranching`.

- The routing, branching and frame suites pass there, 67 of 67.
- The whole suite was not made for this setup, since on macOS it normally runs without the core. 35 XCTests and 1 Swift Testing test
  fail. 32 of the 35 and the Swift Testing test fail the same way with the Build 24 sources and the same core. The other 3 are new
  tests. `testAHugeDiffBuildsOnlyALittleOfItself` expects 20,000 lines, and the core stops at 4,000 per file. Two tests in
  `Build25PairingNotesRemoteBranchTests` miss a saved artifact in the full run and pass when their suite runs alone, so another test
  probably changes the shared artifact store.

## Reviews

Round 1, by a new reviewer on `7ffa8c3007`, returned FAIL with one P1, Work locally above. It found no fault in the merges, the
patch, the removal of saved bots or the frame mapping. The result of round 2 and the final checks are in the handoff report.

## Left for later

- About 50 new texts are in English and Korean only, and a few only in English. Other languages show English. Among them are the
  computer use history, the group board, inbox search and the reason a provider is unavailable.
- The card for a setup in progress does not appear with a real computer, as in Build 24, so Work locally shows only after a failure.
- Bots and thread pages that came through a removed computer from others behind it stay saved under those computers' ids until they
  expire. The app does not show them while those computers are not in the list.
- `CURRENT_PROJECT_VERSION` in `project.yml` is still 24.
- NOT RUN: the app on a simulator or a phone, a real host, and an iOS build with this branch's core. The release step builds that core.
