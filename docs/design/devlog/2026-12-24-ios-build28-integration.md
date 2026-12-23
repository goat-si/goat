# iOS Build 28 integration base

## Goal

One branch, `pr/ios-native-tf28-build28`, that holds Build 27, Connect Apps and messages between bots and threads, so the
Build 28 lanes start from the same code.

## Baseline

- Base: goat2 at `ca14ee31d9`. The work began on `d8130f0d3e` (#7158). The two commits between them change no iOS file.
- Picked as commits: `758655c980..93b5e17373` (Connect Apps, 7) and `a6f83724d8..4a013a0e58` (bots and threads, 4).

## Decisions

- Bots header: the Connect Apps layout with one search state, `isSearchOpen`. The Build 27 rules that close it stay: the clear
  button, a roster that can no longer be searched, and opening a chat on a phone.
- Git also dropped the end of the New bot button in `WorkspaceTabHeader.swift` outside any conflict marker (touch area, label
  and the empty slot). It was put back from the Connect Apps branch.
- `evaluateCleanView` stays deleted, as in Build 27. No test called it.
- `earlierLines` goes only with the newest page, as in Build 27. A saved chat already holds those lines, and an older page comes
  before them. All three calls pass `peerBot`.
- Folding: one pass folds what another bot wrote and groups results of work. The row index knew only the first message of a
  folded row, so `rebuildFeed` now records them all.
- The string catalog was merged per key and language: 1908 keys of Build 27, 245 of Connect Apps and 8 of bots and threads.
  None is lost, and no Build 27 value changed.

## Verification

Observed on 2026-12-24 at `8de52c04fa`, the last code commit:

- `swift build --build-tests -Xswiftc -warnings-as-errors`: no warnings. It was also clean from an empty build folder before the
  move to `ca14ee31d9`, with the same iOS tree.
- `swift test`: 6312 XCTest tests, 88 skipped, 0 failures, and 871 Swift Testing tests passed.
- `Build28BotFeedFoldingTests`: the index test failed before its fix. The test of the folding order passed without a change.
- GOAT2Native Debug for the iOS Simulator: no warnings, version 1.0.0 (28), without the Rust core.
- Catalog: 2161 keys, each in nine languages, equal to the expected merge of the three sources.
- check-native-mobile-ratchets passes and check-discipline has 0 findings.

NOT RUN: a simulator or phone, screenshots of the merged header, an iOS build that links the Rust core, an independent review of
this head, CI, TestFlight.

## Remaining Work

- Rebuild the Rust core from this base before shipping. Bots and threads calls fields the Build 27 core does not have.
- Find scrolls to a folded message of another bot and leaves it closed, and the New line is missing when the first unread message
  is inside a fold.
