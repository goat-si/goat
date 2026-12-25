# iOS Build 32, lane 7: the model name in tall composers, and the goal's buttons on top

Branch `goat2_ios_b32_l7_multiline_composer_model_name` off `goat2` at `e7168acd8a`. Only `apps/mobile-ios` and this file change. No Rust
crate, `native/`, `Cargo.lock` or `Localizable.xcstrings` change.

## 1. The model name

The owner had asked for the provider's name to go from the composer with several lines. Build 31 took the model's name away with it.

| Composer | Model button |
|---|---|
| One line | provider mark with the account's dot, chevron |
| Two rows | provider mark with the account's dot, model, speed bolts when on, effort or the persistence symbol, chevron |

Thread, Bot Chat and New Task draw it with one view, `ComposerRailPhraseView`. Its `isExpanded` has no default value, so each composer has to
say which height it has. VoiceOver reads model, provider or account, effort and speed at both heights, as before.

Decisions:

- An account's name is not written either. The owner's second account was itself called "Antigravity", which is how the provider's name got
  into Build 30. The dot and VoiceOver tell accounts apart.
- An attachment also gives the composer two rows, so the model is named there with one line of text too.
- A long model name is cut in the middle and the effort stays whole. The button stops growing at the text size xxxLarge, because the effort
  would then take the room of the model.

## 2. The goal's buttons

Added by the coordinator during the lane, for the owner. In the "In progress" sheet, Pause, Resume and Clear goal stood below the objective,
which can be pages long. Now the state, the tokens, time and checks, and the buttons come first (`ThreadStatusGoalSection.swift`).

- The buttons are at least 44 pt high and equally wide. They stand below each other when the longer label does not fit its half.
- A failure is shown below the button that was pressed. It used to be at the end of the sheet.
- All texts existed already.

## Checks

On `e5d9990425`, the last commit with code:

- `swift build --build-tests` with warnings as errors: 0 warnings. `swift test`: 6,874 XCTest tests with 94 skipped and 904 Swift Testing tests,
  0 failures. The three known hanging link tests of `Build26NewTaskListInboxTests` were left out.
- `check-native-mobile-ratchets.ts --ios` and `check-discipline.ts`: 0 findings. Every changed Swift file is below 800 lines.
- `GOAT Dev iPhone`: 41 tests in six classes around the composer and the sheet, and the two composer tests in `Build30StreamingFeedTests`,
  0 failures.
- The new tests failed on the old code first: 6 assertions for the composers and 3 for the sheet. They compare pictures of the real views and
  change one word at a time. For example, another account name must not change the picture, and another model must.
- Pictures of the three composers and the sheet from the Simulator, in Light and Dark, were looked at.

Two Simulator tests fail with this branch and on `e7168acd8a` as well:

| Test | Base | Branch |
|---|---|---|
| `S8P11ComposerSlotIOSTests.testTheShownSlotKeepsItsSlashMenuVisible` | 3 of 3 runs fail | 3 of 3 runs fail |
| `Build30StreamingFeedTests.testTheChatStaysAtTheEndOfAFastReply`, on a very busy machine | 3 of 3 runs fail | 1 of 3 runs fails |

## Review

Plan audit (gpt-6.1-terra, xhigh): no blockers. Code review (Opus 5.6, high), two rounds, both PASS with 0 P0 and 0 P1. Round 1 had four P2 and
four P3, round 2 one P2 and three P3. All are fixed. No review ran on the fixes for round 2 (`e5d9990425`), because two rounds are the limit.

NOT RUN: a real iPhone, an iPad, the app paired to a live Dev host, a spoken VoiceOver pass, TestFlight, CI, and a pull request with its
screenshots.
