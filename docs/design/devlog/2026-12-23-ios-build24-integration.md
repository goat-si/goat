# iOS Build 24: integration

## Goal

One branch with the eight iOS Build 24 lanes and two Rust lanes, in which the lanes also work together.

## Baseline & Audit Evidence

- Base: 6fd79d09f3, the head of the Build 23 pull request (#7047), 2026-12-23. That pull request was still open, so
  origin/goat2 was not merged.
- All merges had no text conflict. The problems below showed only once the lanes were together.

## Active Branches/SHAs

| Lane | Scope | Merged head |
|---|---|---|
| SN-R1 | Rust: saved page protection | 60ba9b49d1 |
| L1 | Bots | dccc018681 |
| L2 | Markdown structure, Mermaid | 935e56574d |
| L3 | Inline math | 29b47272ae |
| L4 | Links, send, drafts, New Task | f10b894641 |
| L5 | Hub, push, machine removal, terminal | f0b7f08451 |
| L6 | Performance, decisions, SVG, accessibility | bb64b96ad8 |
| L7 | Branch, edit, fork | 187ade27a8 |
| L8 | Threads top, bot collapse | ba24f21b6d |
| Wave23R-R1 | Rust: phone library size, Codex directives and Insight blocks | 7d8f835b9b |

## Decisions

Paths are under apps/mobile-ios/Sources.

- Formulas (L2 and L3): both lanes changed table cells. The cell view of L3 now also takes the text styles of L2, so bold struck
  text and code in links stay in a cell that holds a formula.
- Terminal errors (L5): the host's error code is passed on, and decides over the words of the message.
- Titles of a bot's child threads (L1 and L5): the line of L1 stays. It covers the case of L5, in nine languages.
- Bot faces (L1 and L8): the Bots fold in the Threads tab shows a neutral circle for a face that is not known yet.
- Thread cards: marking a thread read and learning a provider's name rebuilt a card with three of its fields. The active run, the
  pin order, the sequence and the direct or relayed mark were lost (Features/Threads/LiveGoatCoreClientFrames+ThreadList.swift).
- Interrupted uploads (L4 and L5): L4 keeps a message on disk during its upload, and L5 clears what a removed machine leaves. The
  message was not cleared, and would have been sent once the machine was paired again.
- Files of old drafts (L4 and L5): L4 moved drafts to one key per thread and left their files under the old key. Removing a
  machine left those files on the phone.
- Finished bot replies (L1 and L2): a reply that ended inside a code block lost the blocks in its lists and quotes and its text
  styles, because L1 copied the parsed document without the fields L2 had added. Found by the independent review.
- One expectation changed: testDraftsStillOnDiskAreRemovedToo looks drafts up under the key of L4. The old key no longer
  returns any draft, so the old check for the removed draft would have passed without testing anything.

## Verification Proofs

On 91959cbc9c, the last commit that changes code:

- swift build --build-tests with warnings as errors: 0 errors, 0 warnings.
- swift test: XCTest 5,100 run, 85 skipped, 0 failures. Swift Testing 867 passed.
- The ten Build 24 suites on an iOS Simulator: 224 run, 2 skipped, 0 failures. These include the tests of UIKit code.
- GOAT2Native Debug Simulator build (arm64): passes. This build and the Simulator tests link a Rust core from Build 23, older
  than this branch, because the build machine has no Rust targets for iOS.
- Red first: the ten new tests that run on macOS fail on the sources from before the fixes, and so does the one for bot replies.

On 226fc30392, one commit earlier:

- The package compiles for the iOS Simulator, warnings as errors, against Swift bindings generated from this branch's Rust.
- cargo test for goat2-client-markdown and goat2-client-ffi with SN-R1 and Wave23R-R1 together: passes. No Rust changed after.
- Independent review: PASS, 0 P0, 0 P1, 1 P2, 1 P3. The P2 is fixed in 91959cbc9c. The reviewer read that fix and did not run it.

File lines 0/0, discipline 0 findings.

## Open Gaps

- P3: in a table cell with a formula, a link to a file shows as an underlined link. Other cells show the file chip
  (Features/Threads/Detail/ThreadSelectableProseText.swift). Next step: share the file chip between both.
- The version is still 1.0.0 (23) in apps/mobile-ios/project.yml. The release step sets 24.
- Remote conversation branching (#7061) is not part of this branch.

NOT RUN: an app build or test with the Rust core of this branch, a Release build, app launch and screenshots, a paired device or
Simulator, CI.
