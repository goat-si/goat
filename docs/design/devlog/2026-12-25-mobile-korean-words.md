# The Korean words of the phone apps

The iOS and Android apps use the same Korean words as the web app. The owner chose the words for the web on 2026-12-25 (branch
`i18n/korean-one-word`, entry `2026-12-24-interface-words.md`) and approved them for the phone apps the same day.

| Thing | Word | Former words |
|---|---|---|
| a computer in the fleet | 기기 | 머신 |
| a phone, simulator or emulator that an agent uses | 모바일 기기 | 기기 |
| a real phone | 실물 기기 | (neither app had the former words) |
| the main machine of a bot, and the machines in its list | 주 기기, 기기 | 주 컴퓨터, 컴퓨터 |
| a chat a person starts, and the tabs of a bot | 새 대화, 대화 | 새 스레드, 새 채팅, 채팅 |
| a thread that exists, or that a scheduled task starts | 스레드 | |

## Decisions

- Each text was read and changed by hand. A sentence about the phone on screen keeps 기기, as on the web.
- 이 앱 is the word for the app's own saved connections and rights, because the app also runs on an iPad and an Android tablet: removing
  a saved connection, returning to the hub, and the missing permission for the live view. 이 휴대폰 stays in texts about the phone itself.
- (연결된 기기) marks the paired host in the list of the default machine on iOS. The list of the main machine of a bot keeps (이 컴퓨터).
- 이 컴퓨터 replaces 이 머신 or 이 기기 where 이 기기 reads as the phone in the hand: the live view and the library on Android,
  pairing on both, and the branch and rewind messages on iOS. 컴퓨터 stays in running text about one computer.
- "Artifacts live on your machine" is 만든 기기 on Android.
- Four English texts of the machine switcher and the new chat screen on iOS are translated in all nine languages: "Search machines",
  "What should we work on?", "No project" and "on (machine)". The stored title "No project" that the thread list compares stays English.
- 새 스레드 그룹 stays: it is a new group for threads that exist.
- The usage texts of the Rust client core changed too. The TypeScript counterpart holds no Korean text.

## Search

The command palettes of both apps and the settings search on iOS find a row by the former words
(`FormerKoreanWords.swift`, `FormerKoreanWords.kt`). The table is the one of the web.

## Checks

`KoreanOneWordTests.swift` and `KoreanOneWordTest.kt` read every Korean text in the catalogs and in the source files and fail on a
former word.

| Check | Result |
|---|---|
| both word tests on the texts of the base | fail, as they should |
| `KoreanOneWordTests` | 3 passed |
| all iOS tests at `7efe6bb34b7` | 7,004 run, 92 skipped, 1 failed (see below) |
| Android JVM tests | 5,423 run, 24 skipped, 0 failed |
| Android Compose tests | 727 run, 1 skipped, 0 failed |
| `goat2-client-core` tests for the changed texts, and FFI | 30 and 5 passed |
| client parity, surface parity and ratchets | 0 findings |
| five screens per app in Korean, light and dark, paired to a seeded scratch host | no word is cut |
| 머신 in the settings search on iOS | finds the page of the connected computers |

The iOS failure, `HostMarksRenderTests.testThreadRowsInTheComputersArrangement`, happens on the base too.

- NOT RUN: a real phone or tablet, Release builds, CI.

## Open points

- iOS calls a computer 컴퓨터 in more running texts than Android and the web do.
- The settings search on Android compares only English names, so it finds no page by a Korean word, former or current.
- Texts that say "스레드를 시작" without 새 stay as they are, except the two that the web changed.
