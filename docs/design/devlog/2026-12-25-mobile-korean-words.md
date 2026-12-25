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
- 이 휴대폰 replaces 이 기기 where the same screen calls a computer 기기: removing a saved connection, and the missing permission for
  the live view on Android.
- 이 컴퓨터 replaces 이 머신 where 이 기기 reads as the phone in the hand: the live view, the library and pairing on Android, and the
  branch and rewind messages on iOS. 컴퓨터 stays in running text about one computer.
- "Artifacts live on your machine" is 실행 기기 on Android, as in the text for memory beside it.
- 새 스레드 그룹 stays: it is a new group for threads that exist.
- The usage texts of the Rust client core changed too. The TypeScript counterpart holds no Korean text.

## Search

The command palettes of both apps and the settings search on iOS find a row by the former words
(`FormerKoreanWords.swift`, `FormerKoreanWords.kt`). The table is the one of the web.

## Checks

`KoreanOneWordTests.swift` and `KoreanOneWordTest.kt` read every Korean text in the catalogs and in the source files and fail on a
former word.

## Open points

- iOS calls a computer 컴퓨터 in many texts where Android and the web say 기기.
- The settings search on Android compares only English names, so it finds no page by a Korean word, former or current.
- Texts that say "스레드를 시작" without 새 stay as they are, except the two that the web changed.
