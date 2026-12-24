# Android Korean and nine-language copy, GOAT2 naming, WebView renderer loss

## Goal
On a phone set to Korean, or to any of the other eight supported languages, the Android app shows its composer, pull request, thread list, inbox, pairing, library, usage and new task screens in that language. The app calls itself GOAT2. When the system ends the renderer process that all web pages share, the app stays open.

## Baseline & Audit Evidence
Baseline `origin/goat2` at `5500c996f8`, 2026-12-24.

- Observed: the nine languages already had the same resource names, with no empty value and matching `%s`/`%d` slots. The visible English came from sentences written in Kotlin.
- Observed: `"Ask anything"` was written in `features/threads/newtask/NewTaskDraftScreen.kt:624`, `NewTaskDraftComposer.kt:376` and `features/bots/chat/GoatBotComposerBar.kt:155`.
- Observed: the pull request list, sheets, diff and thread screens never called the existing sentence translator.
- Observed: `features/richcontent/media/MediaBitmapDecoding.kt` and `features/settings/about/SettingsLegalScreen.kt` had a `WebViewClient` without `onRenderProcessGone`. The other four clients had one.
- Observed: the retired React Native catalogs (parent of `0f120b43f2`, `apps/mobile/src/i18n/translations/`) hold the same English sentences in nine languages.

## Decisions
- One translator, `designsystem/l10n/CopyTranslator.kt`, serves the whole app. Logic files keep their English sentences, and the screen translates them when it draws. It reads `b25_pr_*` and the new `b29_copy_*` arrays in `res/values*/strings_b29_l10n.xml`.
- Translations come from the retired React Native catalogs first, then iOS, then existing Android resources. About 350 sentences without a source were written for this change. No native speaker has reviewed them.
- Names that people or computers choose are not translated. `PullRequestMenuNode.isName` and `ThreadRowMenuEntry.titleIsName` mark them, and text that may come from a computer is matched only as a whole phrase or sentence.
- "GOAT 2" became GOAT2 in app copy. It stays in `features/inbox/DecisionNotices.kt:30` and `core/rpc/MobileWireFfi.kt`, which match or mirror sentences of the host, and in "GOAT 2 Dev", the name of the Dev app.
- "GOAT Connect · Unavailable" became "Remote connection unavailable".
- The first review found that short count patterns such as `{0} of {1}` rewrote words of the computer. Slots for counts now take only numbers (`{0#}`), `{0} and {1}` is gone, and text that a computer may have written goes through `CopyTranslator.message()`, which accepts only whole phrases and full sentences of the app.
- A lost preview page opens again by itself twice, then offers "Preview unavailable. Tap to reload." A lost legal page shows the existing error screen with "Try again".
- The nine account texts of the model picker are in `strings_b29_l10n.xml` and in the Settings text catalog. Their screen belongs to another lane.

## Active Branches/SHAs
| Branch | Scope | Commits (2026-12-24) |
|---|---|---|
| `goat2_android_b29_l2_ko_l10n_lidge` | copy, naming, renderer loss | `49622134e9` |
| same | fixes for review round 1 | `ef62f3b02a` |
| same | fixes for review round 2, this entry | the commit after `ef62f3b02a` |

## Verification Proofs
All observed on 2026-12-24. The final runs are on the code of the last commit in the table.

- Red on the baseline: both WebView flows failed on "Android ends the app otherwise", and four of the five new resource tests failed. The parity test passed, because parity was already complete.
- Red before the review fixes: host words, a saved draft row, the stack merge sentence, a changed preview and a needlessly replaced preview each failed a new test.
- `:app:testPreviewDebugUnitTest`: 5055 tests, 0 failed, 20 skipped.
- `:app:contactSheetPreviewDebug --tests '*Beta29*'` (Korean screens and renderer loss): 8 tests, 0 failed.
- `:app:contactSheetPreviewDebug` in full, not part of the required suite, on `ef62f3b02a`: 128 tests, 10 failed. The same 10 fail on the baseline.
- `node scripts/check-native-mobile-ratchets.ts`: 4 checks, 0 findings. `node scripts/check-discipline.ts`: 0 findings.
- Independent review, two rounds: round 1 on `49622134e9` found 0 P0 and 2 P1. Round 2 on `ef62f3b02a` found 0 P0, 0 P1 and 4 P2. The four P2 are fixed in the last commit, which has had no review of its own.

## Open Gaps
- NOT RUN: a live check on an emulator or a phone. The Korean screens were checked in headless renders.
- NOT RUN: a cold start measurement. The first screen that needs copy loads about 5,600 strings on the main thread once per language.
- No native speaker has reviewed the sentences written for this change.
- `ThreadComposerBeta19Support.kt` answers only in Korean and English. `b29_composer_*` holds its three sentences in nine languages for the lane that owns the file.
- `core/rpc/MobileWireFfi.kt` still shows "GOAT 2" in messages that mirror the host's. Renaming them needs the host to change too.
