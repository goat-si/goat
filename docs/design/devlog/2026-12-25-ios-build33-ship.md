# iOS Build 33: release

## Goal

TestFlight 1.0.0 (33) of the native iOS app with ten Build 33 lanes and the first-launch fix of Build 32 lane 8. Then the same code as
`si.goat.goat2.mobile` 1.0.0 (29968293) in App Store Connect. Each lane has its own entry, `2026-12-25-ios-b33-l*.md`.

## Baseline

- Base f08dbb8529 with goat2 1636d966ec.
- Merged in this order: Build 32 L8 bc2f6397c8, L1 cf73d4fcf7, L2 a7bbc59e5b, L9 e9d97a1ead, L10 626d9fa14d, L6 7b842cb2b4, L5 95750cbab6,
  L7 a499a1e48e, L4 f69a8e2a95, L8 33f34ab85f, L3 1021797ea0.

## Decisions

- **No AI question in Demo Mode (L4 with L7).** The demo sends nothing to anyone, but L7's question named a provider there. The agreement
  also stayed in memory after the demo, under the ids `mac-studio` and `macbookpro2`, which real computers can have. The demo now asks nothing
  and records nothing. A reply from a notification stays strict, because it goes to a real computer.
- **Work from a note asks first (L7 with L5).** It was the last way for a person's words to an AI provider without the question that L7 had
  listed for Notes. When several accounts share a model id, each of their providers is named. Without a model, and for the id "default", the
  project's own provider is named, or none when the computer has not said.
- **The storage is put back before the consent is read.** `GoatMobileiOSApp.init` ends an interrupted demo first.
- **Note text of an interrupted demo.** The folder of L5's unsaved note text is now among those that the demo puts back.
- **The Account card stays without billing (L3 with L7).** L3 had translated the subscription status that L7 removed for App Review 3.1.1.
- **The Legal page keeps the texts of L1**, which name the document. The merge had put L3's general title back without a conflict.
- **Privacy manifest.** A report about an AI reply is declared as Customer Support and Other Diagnostic Data, not linked to the person: the app sends
  no account with it.
- **Contact address.** jun@lidgeai.com, one constant for legal pages and reports.
- **Left out:** the patch for the P2 of Build 32 (a hole in a bot chat that closes at the top of the screen). It changes the order in which a scroll is
  handled, and there was no time to watch that on a phone.

## Review

Independent review by Claude Opus 5.6 at high effort, reading only, on d8a92a8fbb: PASS, 0 P0, 0 P1, 1 P2, 2 P3. All three are fixed in dbb943458b: the
provider of a model called "default", note text of an interrupted demo, and a question on a page that had closed. No second round.

## TestFlight

- App Store Connect build beef4a49-55c3-40b3-835c-a007f04947d5, archived from c1c3917e15. VALID and in testing for Internal and GOAT 2 Native Beta, seen at
  20:02 KST on 2026-12-25.
- `check-archive-symbols.sh`: ok, 1 binary with its dSYM, no `Frameworks` folder. `atos` gives file and line for Rust (`lib.rs:157`, `engine.rs:357`). The upload
  log has no dSYM warning.
- Signed IPA: Apple Distribution, si.goat.goat2.native 1.0.0 (33), release Pen channel, signature verified, privacy manifest as in the source. Main binary
  113,213,248 bytes (Build 32: 111,075,344).
- Known in this build: on an iPad, a file that opens while a narrow window gets wider can leave the files column or the thread list missing (found by L3).

## Verification Proofs

On c1c3917e15 unless a line says otherwise.

- Rust core with L1's packaging: 3,148 exported functions per slice, line tables verified for device and simulator.
- macOS: `swift build --build-tests -Xswiftc -warnings-as-errors` with 0 warnings. `swift test` without the three link tests of `Build26NewTaskListInboxTests`: 7,380
  XCTest, 97 skipped, 0 failures, and 917 Swift Testing passed.
- Release apps on the iOS 27.0 simulator, `si.goat.goat2.native` and `si.goat.goat2.mobile`: each opens and stays alive for 30 seconds in Light and in Dark.
- `Build32ScrollFrameTests.testAFastScrollThroughAMixedThread` as the only test of its process: passed.
- iPhone simulator, 86 classes: 666 XCTest, 20 skipped, 3 tests failed, and 13 Swift Testing passed. `GoatBotGenUiTests.testOnlyBotMessagesSpendOneBudgetAcrossProseAndFences`
  failed before Build 32 too. Two tests of `Build33UnsavedTextSheetTests` type into a text field, which needs an app. Inside the app that class passed, 10 of 10.
- iPad simulator, 7 classes: 74 tests, 7 skipped, 3 failed. Two are the same tests. `Build33PadResizeTests.testBackWhileTheWindowWidensAndNarrowsAgain` failed
  once, and passed 3 of 3 inside the app. There `testBackWhileTheWindowNarrowsShowsThePageBelow` failed in 2 of 3 runs, the lost Back that L3 lists as open.
- By hand in the Release app, iPhone, Light, English: the demo from the pairing page, an answer in its inbox without an AI question, the way out by the pill, and an
  app that was ended during the demo. Its storage was put back at the next start.

## Open

- `Explore demo` is at the end of the pairing page, below the fold. The notes for App Review have to name the way there, and that the demo does not show the question
  about AI data.
- Two errors about marking threads as read are English only.

NOT RUN: a real iPhone or iPad, the folder browser and the recovery of a connection against a paired host by hand, typing in the demo by hand, VoiceOver, and Dark, Korean
and iPad by hand.
