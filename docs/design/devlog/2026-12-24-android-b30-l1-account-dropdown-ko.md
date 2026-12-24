# Android Build 30: one provider tab, an account menu, Korean copy

## Goal
In the Android model picker a provider has one tab, however many accounts it has, and one menu in the card switches between the accounts. On a Korean phone the pairing greeting, the machine menu, the model picker and an unconfirmed message no longer show English or wrong words.

## Baseline & Audit Evidence
Baseline `origin/goat2` at `5e107bed94`, 2026-12-24.

- Reported by the owner on Build 30: two Antigravity accounts appeared as two tabs and again as a row of chips below them.
- Observed: `ModelPickerState.dockTabs` made one tab per account, and `ModelPickerAccountBar` drew the chips.
- Observed: the header of the pairing page was already translated. The greeting of a first pairing, `features/pairing/flow/FirstConnectionFace.kt:168`, drew the same title in English.
- Observed: `navigation/HomeChromeParts.kt` had "Offline" and "Pair a machine" in the code.
- Observed: "Drop" had no Korean text in the inbox. The only "Drop" in the retired React Native catalogs is the shape of a face (물방울), so those catalogs cannot serve as a source for it.
- Observed: "Pin", "Mark unread", "Archive" and the auto-settle "Never" (안 함) of the thread menu were already right. They are now covered by a test on the built menu.
- Observed: two other "Never" texts read 보관 안 함. One is a date that never came. The other means that episodes are never deleted.

## Decisions
- A tab stands for the driver. Registry agents (`acpRegistry`) are separate programs and keep a tab each. With several accounts the tab has the provider's name, with one account the account's name, as before.
- A tab opens on the account picked in this visit, else on the account in use, else on the provider's first account that can run a model. Looking at another account changes nothing that is sent.
- The search field names the account when there are several, because it searches only that account.
- An account that is in use but lists no models is not in the catalog, so the picker shows a sibling, as before.
- The menu marks the current account with a check mark and no fill (`PHIL-01`).
- Words such as "Default" and "Hidden" are string resources. In the shared sentence catalog they could translate a name.
- For a resend request, the two answers and the fixed sentence of the computer are translated. The options of any other decision are the words of whoever asks and stay.
- The memory date reads 없음. The memory retention takes the web text (`settings.memory.scoped.retentionNever`, 삭제하지 않음) in eight languages.
- The 1Password accounts page moved from Korean and English in the code to resources in nine languages. The Korean and English words did not change.
- The Korean test of the chip bar was removed with the bar. `Beta30KoreanCopyTest` covers the menu.

## Active Branches/SHAs
| Branch | Scope | Commits (2026-12-24) |
|---|---|---|
| `goat2_android_b30_l1_account_dropdown_ko` | picker, copy, tests | `119b172af6` |
| same | fixes for the review | `4bb8ed7556` |

## Verification Proofs
All observed on 2026-12-24.

- Red on the baseline: 5 of the first 7 `*Beta30*` tests failed. The pairing title test passed there because it did not draw the greeting. It was rewritten to draw it.
- `:app:testPreviewDebugUnitTest` on `4bb8ed7556`: 5225 tests and 729 in its Compose part, 0 failed, 23 skipped.
- `:app:contactSheetPreviewDebug --tests '*Beta29Korean*' --tests '*Beta30*'` on `4bb8ed7556`: 12 tests, 0 failed. The Light and Dark pictures were looked at.
- `node scripts/check-native-mobile-ratchets.ts`: 4 checks, 0 findings. `node scripts/check-discipline.ts`: 0 findings.
- Plan audit before the build: it found the untranslated greeting and a wrong Korean word for the memory retention. Both were fixed, and the second look passed.
- Independent review by Opus 5.6 (high), one round, on `119b172af6`: 0 P0, 0 P1, 3 P2, 3 P3. The three P2 are fixed in `4bb8ed7556`, which has had no review of its own.
- NOT RUN: the whole `:app:contactSheetPreviewDebug` suite, a release build, CI.

## Open Gaps
- NOT RUN: a live check on an emulator or a phone. The pictures are headless renders, and the account menu is drawn there without its popup window.
- An enabled account that lists no models, for example after a failed check, is not in the account menu, because the picker knows only models. The tab keeps the provider's name, and the card names the account it lists.
- Inbox search compares the English sentence of a resend request, not the Korean one on the card. Thread titles and message texts are found as before.
- Effort levels such as "High" stay in English in the picker, as in the composer.
- No native speaker has reviewed the texts written for this change.
