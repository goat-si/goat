# Android Beta .31: provider mark in tall composers, and the iOS Build 30 findings

## Goal
The model button of the three Android composers stays the provider's mark when the message has several lines, as in iOS
Build 31. Every P2 from the device test of iOS Build 30 is checked on Android, then fixed or held by a test.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `0c1534da02c` (2026-12-24). The new tests ran before any fix: 16 of 17 failed.

| Finding | Android before | Now |
|---|---|---|
| Tall composer writes the model name | shared | mark, account dot and chevron in every state |
| New bot: preview and saved colour differ | shared | the preview shows and sends the neutral colour |
| Declining a secret that ended shows an error | Inbox and bot dock: shared. Thread card: right | fixed, and the thread card has a test |
| No way back to the end of a Bot Chat | shared, only new messages had a pill | jump button, hidden while the pill shows |
| Steer now where it cannot work | shared | follows the computer's answer and the message's own model |
| Two signs for a message sent offline | shared | one, under the message |
| Untranslated texts | work log, status sheet, queue strip, menus, new bot name, Japanese detached HEAD | nine languages |
| Setup list and machine page texts | already translated | held by a test |
| Removing a machine | flashed the missing page, and a linked page had no list below | ends at the Machines list |

## Decisions
- (owner) Several lines show the mark alone. TalkBack reads model, account and effort. The long chip is gone from the code.
- (lane) An account's name is no longer written in a tall composer, as on iOS. Its dot and TalkBack tell accounts apart.
- (lane) `canPromoteToSteer` follows `turn_signals.rs` in `goat2-client-core`. A whole card without the field takes the
  answer back, and a saved or partial card does not say. An older computer never says, and
  steering stays offered there.
- (audit) A queued message with its own model is never offered Steer now, because the computer refuses it.
- (lane) The row for the computer's own queue stays in Bot Chat, since Steer and Send now live there.
- (lane) English keeps its work log sentence. Other languages list the counted parts, so no grammar is glued together.
- (lane) Thread texts have a translation table of their own. Names, and what a person or a computer wrote, stay as they are.
- (lane) Four older tests asserted the second offline sign. They now assert that there is one.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_android_b31_l1_composer_logo_qa_parity` | AND-B31-L1 | Android | see the branch |

## Verification Proofs
- `:app:testPreviewDebugUnitTest` on `d95ee7e85ba`, JDK 17: 6,044 tests in its two tasks, 0 failures, 24 skipped.
- `check-native-mobile-ratchets.ts --android` and `check-discipline.ts`: 0 findings.
- `Beta31ComposerLogoTest`, `Beta31QaParityTest` and `Beta31LocalizationTest` cover the table above. With the jump button taken
  out, its test fails on the missing button.
- Headless renders of the three composers, one line and three lines, in Light and Dark, and of a scrolled Bot Chat in Light.
  Set `AND_B31_RENDER_DIR` to write them again. They were made on `041749b9dce`, and no composer bar changed after it.
- Plan audit: one P1 (a queued message's own model was lost), fixed before the build.
- Code review (Opus 5.6, high) of `041749b9dce`: no P0 or P1, four P2 and four P3. The P2s are fixed in `d95ee7e85ba`: half
  translated work headings, English menu lines for TalkBack, a bot's purpose taken for app text, and the end of an older
  turn clearing the steer answer. Of the P3s all but the first gap below are done.
- (review) The end of a turn no longer clears the steer answer. The next whole card replaces it, as in `turn_signals.rs`.

NOT RUN: an emulator or a phone, TalkBack itself, a live computer, and a second review of the fixes in `d95ee7e85ba`.

## Open Gaps
- Declining from the Inbox stays silent as well when the phone itself could not tell which request was meant. The request then
  stays in the list. Those refusals share `request_not_found` with a request that ended.
- The translations were written by the lane and not read by native speakers.
