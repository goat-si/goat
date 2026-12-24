# Android Beta .32: the model name in tall composers, and goal controls at the top

## Goal
A composer with one line shows the provider's mark alone. With more lines it also names the model and its effort, and never the
provider, in Thread, Bot Chat and New Task. In the Progress sheet a goal's buttons and numbers come before its text.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `e7168acd8a` (2026-12-25). The new tests ran on the old code first: 7 failed.

| Finding | Before | Now |
|---|---|---|
| Tall composer hides the model name (Beta .31) | mark, dot and chevron only | mark, dot, model, effort and chevron |
| Thread composer and a line that wraps | stayed small, unlike iOS and the other two | becomes tall |
| Bot Chat and New Task after a deleted new line | stayed tall until the text was almost empty | small again at once |
| Goal with a long text | buttons and numbers below it | state, buttons, numbers, then the text |

## Decisions
- (owner, 2026-12-25) One line shows the mark alone. More lines add the model name and the effort. The provider name is left out.
- (owner, 2026-12-25) The goal's buttons are at the top of the Progress sheet.
- (lane) `ComposerLineFit` is the one rule for all three composers. It measures the shown text on the line of the small capsule, and
  replaces two character counts in Bot Chat and New Task and the Thread's rule of new lines only.
- (audit) The shown text counts, because a file mention is stored as a long link and shown as a short label.
- (review) A tall composer follows the width of its pane, for example when the list beside a thread hides.
- (lane) The model name shortens first. An effort is written whole or left out, so a large font on a narrow phone shows the name alone.
- (lane) A photo or a mention chip also opens the tall composer, so one line of text with a photo shows the model name.
- (lane) A mode such as Plan is said by TalkBack and not written, because the owner's order lists the name and the effort only.
- (lane) Clear goal uses the danger colour, as on iOS. It still asks first.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_android_b32_l1_multiline_composer_model_name` | AND-B32-L1 | Android | code `f706a13d2e` (2026-12-25) |

## Verification Proofs
- `:app:testPreviewDebugUnitTest` on `f706a13d2e`, JDK 17: 6,055 tests in its two tasks, 0 failures, 25 skipped.
- The run before it, on the same commit, had one failure: `Beta19ComposerQueueOutboxTest` met an exception that an earlier test had
  left behind. See the first gap. Nothing was changed between the two runs.
- `check-native-mobile-ratchets.ts --android` and `check-discipline.ts`: 0 findings.
- `Beta32ComposerModelNameTest`, `Beta32GoalControlsTest` and `Beta29ScrollComposerStabilityTest` cover the table above, a pane that gets
  wider, another font size, another thread, a photo, and a line that wraps in one step, also while a syllable is being composed. The
  one-step test already passed on the old code. The pane test was not run without its fix.
- Headless renders, looked at in Light and Dark: the three composers with one line and three lines, and the Progress sheet in Korean.
  In Light only: a long name at 320dp with normal and double font size. Set `AND_B31_RENDER_DIR` to write them again.
- Plan audit (Opus 5.6, high): two P1, both in how a wrapped line was detected, solved by measuring before the build. The goal
  controls came after this audit and were part of the code review.
- Code review (Opus 5.6, high): round 1 on `055ea387fb` had no P0 or P1 and one P2 (pane width), fixed in `dbdecb7815`. Round 2 on
  `dbdecb7815`: PASS with two P3.

NOT RUN: an emulator or a phone, TalkBack itself, a live computer, and a review of `f706a13d2e` (the effort whole or left out).

## Open Gaps
- (P2, older than this branch) `LiveGoatCoreClientReconnect.kt:657` at `f706a13d2e` calls `toList()` on the entries of a
  `ConcurrentHashMap`. When the only computer is removed at that moment, it throws in a background job. A test run showed it. By reading
  the code, the app can meet it too. Next step: iterate the map directly, with a test, in a change of its own.
- (P3) In Bot Chat and New Task the capsule can follow a wrapping line one frame late when the draft comes back late. The old code did
  too. Next step: read the field's own text, as the Thread does.
- (P3) A phone that is turned during dictation in a thread can keep the tall composer for a text that fits, until the text is edited.
- (P3) A button that goes away beside a tall composer, such as the Fast mark, counts only when the composer is small again.
- Dictation in place of the field and a right-to-left layout have no test here.
