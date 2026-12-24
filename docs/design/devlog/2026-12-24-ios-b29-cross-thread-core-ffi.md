# iOS Build 29, lane 6: cross-thread messages on the shared core

## Goal

The iOS app reads the threads a turn reached, the titles its feed gives them and the bot a typed `@name` means with the shared
Rust core (`crates/goat2-client-ffi/src/cross_thread_ffi.rs`, #7173). The Swift copies of those rules are deleted.

## Baseline & Audit Evidence

Base `87e285b501` (`goat2`, 2026-12-24), which holds #7173 and Build 28 (#7194). In Swift at that commit:

- Two parsers read the same thread calls: `TurnThreadCardsExtractor` and `TurnThreadCardsProjector`.
- `CrossThreadTitleIndex` had title rules of its own.
- `TurnThreadCardsExtractor.listedTitle(of:in:)` looked a listed title up by the bare thread id. A card could get the title of
  another computer's thread with the same id.
- `GoatBotTypedAddress.swift` and `KoreanAddressParticle` held the particles. A name that two bots have went to the first one.

## Decisions

Work class C3.

- One item goes to `collect_cross_thread_targets` when the feed is read. The feed rows keep parsed cards, so merging the cards of a
  run stays in Swift. There is one merge now, where there were two.
- Only calls whose name could reach a thread go to the core. Other outputs can be large and never cross the FFI.
- The title index is `FeedThreadTitleIndexHandle`. Swift only says which machine is "here". A record known by its node id alone and
  one known by its name alone do not match, as in Build 28. The core alone would match them.
- A listed title belongs to a machine and a thread id. When the list leaves open which thread is meant, the card gets no listed title.
- A name several bots have is not sent. The draft stays and a line says why, in the app's nine languages. It is in code beside the
  parser because `Localizable.xcstrings` belonged to another lane.
- Rules that changed with the core: `@GOAT에게서 …` stays in its chat (it was refused), a bot whose name has a space can be addressed,
  and the text of an older host's send has its secrets taken out before it shows.
- `CrossThreadCoreStandIn.swift` has the generated names for `swift test` on a Mac, which links no Rust core. The app does not
  compile it. It is not the rule book: tests of this lane also run with the real library.

## Lines of Swift

Against `87e285b501`, from `git diff --numstat`.

| Part | Added | Deleted | Net |
|---|---|---|---|
| App code | +333 | -734 | -401 |
| Stand-in, only without the Rust core | +278 | 0 | +278 |
| **Sources, both together** | +611 | -734 | -123 |
| Tests | +211 | -16 | +195 |

## Active Branches/SHAs

| Branch | Scope | Commits |
|---|---|---|
| `goat2_ios_b29_l6_cross_thread_ffi` | this lane | `90385b7fef` (reviewed), then the review fixes with this entry |

## Verification Proofs

Observed on 2026-12-24, macOS, Xcode 27.3.

- `swift build --build-tests`: 0 warnings, 0 errors.
- Full `swift test` on the final sources, without the Rust core: 6,453 XCTest, 88 skipped, 0 failures, and 871 Swift Testing passed.
- The run before it, at `90385b7fef`, had 1 failure in 6,452: `testEveryCoreFileUsingCanImportGoatClientCoreImportsItAtTop`. The
  stand-in did not import the core. It does now.
- With the real Rust library of this branch (a debug build for macOS and its generated Swift bindings, in a scratch copy of the
  package): 173 tests in the lane's 12 suites, 1 skipped, 0 failures. The same suites pass on the stand-in.
- The scratch copy needed one line that is not in this branch. `BotFacePicture.swift` calls `finishShake()`, which
  `BotFaceMotionView.swift` defines for UIKit only, so the base does not compile on macOS with the core linked. iOS is not affected.
- `node scripts/check-native-mobile-ratchets.ts`: `ios-swift-file-lines-over-800` 0 / 0. `node scripts/check-discipline.ts`: 0 findings.
- Independent review (Claude Opus 5.6, high) of `90385b7fef`: PASS, no P0 or P1, 3 P2 and 4 P3. Fixed after it, and read by no reviewer: an
  id-only record no longer matches a name-only one, and listed ids are compared before they are parsed. The rest is under Open Gaps.
- `testACardFindsAThreadListedTwiceOnOneMachine` changed on purpose. It wanted a title for a card without a known machine when two
  computers had the id.
- NOT RUN: a Simulator or phone (GOAT Dev iPhone was in use by another lane), an iOS build, the release library
  (`build-goat-pen-rs.sh macos` was stopped after about 23 minutes under load), CI.

## Open Gaps

- The core finds no bot for a half-typed particle: `@GOAT에` lists nothing until `@GOAT에게`. Build 28 listed GOAT for both. The rule is
  in `bot_mention_aliases`, shared with the web.
- `bot_recipient_context_record` is not used yet. The record is built in `Threads/NewTask/ComposerContextWireSerializer.swift`, which
  belonged to another lane.
- When two other computers share a name and give one thread id different titles, a card gets no listed title, also for this machine.
- The stand-in does not know the status of an item, OpenCode's `goat-<id>_` tool names, or two ids that name different machines.
