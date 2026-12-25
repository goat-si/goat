# Interface words in every language

Lane W of the follow-up to #7249. The final audit found English words in the menus, the palette, the approval card, the
work log and many other places in every language but English.

## What was wrong

- `scripts/lib/web-i18n-hardcoded.ts` left out the files lifted from GOAT 1 and the bot screens. 866 texts in 145 files
  sat behind that exemption.
- The scan reads JSX, visible attributes and toasts. Words that reach the screen as data (menu items, work log titles,
  error messages) were out of its sight.
- Korean had two names for the inbox, and so did most other languages.
- Durations and clock times in a thread ignored the language and the time format setting.

## What changed

- The texts come from the catalogs, in nine languages, at render time. New words sit in lazy groups
  (`apps/web/src/i18n/groups/`), so the start bundle holds only what the first screen needs.
- `packages/goat2-client` keeps its English data for the other clients. The web app translates it where it shows it
  (`apps/web/src/i18n/workLabels.ts`, `apps/web/src/settings/fixedMessages.ts`).
- The inbox has one name per language. Korean uses 대기함.
- The strip under the composer keeps one row from 36rem on. Its labels are cut and show in full in a tooltip.
- `apps/web/src/i18n/koreanInterface.test.tsx` opens the thread menus, the palette, the approval card and a failed thread
  in Korean and fails on any English interface word. On its first run it found "Provider error" in the failed row.
- The scan covers the whole web app. Names, key names and sample values are listed in `HARDCODED_UI_KEEP` with a reason.

- The app has one start for its language (`startWebLanguage`) and one wait for its words before the first frame
  (`apps/web/src/i18n/startLanguage.ts`, at most 3 seconds). English waits for nothing. Word files that come late or fail
  leave the app in English, and it changes when they arrive. The wait costs 64 ms in the median on the Settings page
  (88285e7579, production build, 30 loads, load average 24 to 32).
- The host names usage windows in finished English. `apps/web/src/usageWindowLabel.ts` translates the names the engines
  are known to send, and shows any other name as sent.
- An approval has its own line in the timeline, and an answered request is translated like a waiting one
  (`apps/web/src/i18n/askAnswerText.ts`).
- Korean list items in Markdown keep words whole, as paragraphs did.
- The palette finds settings pages by words of the interface language. Search takes a query of fewer than four characters
  as a whole word only, so "설정" is a search word of its own.

## Decisions

- Text for an agent stays English: review comment titles, the terminal context, stop and take over reasons.
- Names of products and models, commands, paths, and text from a provider or a person stay as they are.
- Five chat files are pinned to GOAT 1's bytes by tests. `apps/web/src/timeline/testing/interfaceWords.ts` records each
  changed place, and the pins and their checksums stay as they were.

## One word for one thing in Korean (2026-12-25)

The owner chose the words. `apps/web/src/i18n/koreanOneWord.test.ts` keeps them.

| Thing | Word | Former words |
|---|---|---|
| a computer in the fleet | 기기 | 머신, and 컴퓨터 in the sidebar and the panel of a bot and in the standby backup |
| a real phone, beside a simulator | 실물 기기 | 실기기, 실제 기기, 실물 폰 |
| a phone, tablet, simulator or emulator, its panel and its settings page | 모바일 기기 | 디바이스, 폰 · 디바이스, 기기 패널 |
| a chat a person starts, and the tabs of a bot | 새 대화, 대화 | 새 스레드, 새 채팅, 채팅 |
| a thread that exists, or that a routine or a Slack channel starts | 스레드 | |

- 컴퓨터 stays for computer use, for a computer in general, and on the settings page for phones, where "이 기기" could mean the phone.
- 가상 머신 stays. Inside the phone panel a sentence about the phone on screen still says 기기 ("기기가 잠겨 있습니다").
- Settings search and the palette still find everything by the former words
  (`settingsSearchSynonyms.ts`, `apps/web/src/palette/formerKoreanWords.ts`).
- The phone apps keep the former words until the owner decides. Lines with them, without tests: iOS 15 머신, 20 새 스레드,
  3 새 채팅. Android 54 머신, 18 새 스레드, 1 새 채팅. The shared Rust client core has 3 머신.

## Limits

- The eight other languages were written by a language model. NOT RUN: a review by native speakers.

## Verification

On eff715e13f221ae03465024c3fe3eaf917500ffa, on Linux.

- Typecheck, ratchets, i18n (9 languages, 16,222 keys, 0 missing), discipline, web-flat, oxlint, the web build and the entry
  bundle check pass.
- Tests of the touched folders pass: 4,566 unit tests (2 skipped) and 281 browser tests.
- A wider browser run had 1,015 passes and one failure, `src/forge/PrReview.browser.test.tsx:60`. After "Expand all files" no
  diff line was drawn in time ("expected 0 to be greater than 0"). Repeated alone, line 60 passed 10 of 10 on `eff715e13f` and
  10 of 10 on `a8513a34b4`. Line 33 failed once in the 10 runs on `eff715e13f`, at the click on "Review pull request" (3 s limit).
  Load is likely and not proven.
- The whole unit suite on `eff715e13f` (lidge): 1,582 files, 11,769 passed, 3 skipped, 0 failed.
- Pictures on a Mac, Korean, light and dark, 1440x900 and 1024x768: the changed texts read correctly.

## Open points

Found in 92 Korean pictures of cb65585344 and in the pictures of eff715e13f on a Mac, and left as they are.

- About 2,000 older Korean texts end in 합니다 where the app speaks in 해요.
- Side chats and the library of a bot say 채팅 (사이드 채팅, 이 채팅의 파일). 검토자 and 리뷰 are both in use.
- The host sends finished English that the web app cannot translate safely: the usage line of a dreaming run
  ("3 turns · 1.4s") and a provider's sign-in label.
- The one-line usage summary in the thread details shows a short window name ("7d", "5h") that is English in every language.
  The pop-up it opens is translated.
- "Local" is cut to "Lo…" under the composer in Spanish and French at 1024px. The tooltip shows it in full.
- Layout: the provider column in Fleet cuts long versions, "나중에" does not line up with the button below it, "닫을 이슈"
  has no icon, and a suggested action without an icon starts further left in the palette.
- Ignored folders in the file tree have a contrast of about 2 to 1 in both schemes.
- The message in `apps/web/index.html` for an app that did not start is English, because it shows before any word file.
