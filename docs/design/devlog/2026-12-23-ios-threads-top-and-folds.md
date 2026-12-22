# iOS Threads tab: top of the list and folds

## Goal

The top of the native iOS Threads tab, and the folds under it, read and behave like the React Native app and Web.
Reported by the owner on 2026-12-23 with a screenshot of Build 23.

## Baseline & Audit Evidence

- Base: 032cf77c6b (Build 23). Reference: goat2 at 51d82f5052.

| Item | React Native | Web and Desktop | iOS Build 23 |
|---|---|---|---|
| Bot attention events | No reader of subscribe_attention, no cards | notifications/coordinator.ts turns them into notifications, no rows | Up to 3 cards above the list |
| No thread groups | MobileThreadGroupsSection returns null, and no screen mounts it | ThreadGroupSections returns null | "Thread groups" and New group always shown |
| New group | None | Thread row menu, sectionMenu.ts | List header and thread row menu |
| Launched threads fold | Flat 12 pt line, dots at the trailing edge, no fill, border or divider | Flat line, dots at the trailing edge | Filled capsule with a border, dots beside the label, divider under it |
| Nested rows | 16 pt a level, no guide lines | 12 px a level, no guide lines | 20 pt at the first level, a guide line per level |
| Bots fold | Keeps an ended thread for 2.5 s, comes back closed | Same | No hold, came back open |
| Coding work a bot launched | In the bots fold, which reads every thread | In the bots fold | Missing: the list admitted top-level threads only |

## Decisions

- The Threads tab no longer subscribes to bot attention. The cards were its only reader, and no iOS notification came
  from it. Requests that need the person still arrive as the host's phone_alert.
- A direct worker's finished or failed result has no phone alert, on React Native or here
  (crates/goat2-host-core ring.rs). The cards used to show it while the app was open.
- The wire stream (subscribeAttention and its cursor) stays in Core with its test. No screen reads it now.
- Thread groups are drawn once one exists. New group is in the thread row menu only, so a group starts with a thread.
- The fold line is React Native's 30 pt line at the top of a 44 pt touch target, as DESIGN.md asks for.
- Korean for the folds is Web's: 스레드 N개 · 실행 중 N개 · 확인 필요 N개, N개 더 보기, 봇 · 실행 중 N개. React Native has
  English only. "읽은 스레드 치우기" for Clear read threads is new, since Web has it in English only.
- A hairline is drawn only between a thread row and a thread row right after it, as in threadListV2ListItems.ts.
- The bots fold keeps thread IDs through the hold and draws the current thread from every thread the phone knows. One that
  is archived, deleted or no longer coding work leaves at once.
- Not changed: a thread in a group is also listed below, as before. Web shows groups inside a project and takes their
  threads out of that project's list.
- Dot colors stay React Native's: muted for running, blue for needs you, green for finished.

## Verification

- Build24ThreadsTopCollapseParityTests was run against the base first: all 8 behavior tests failed (21 assertions). The
  divider and bots fold tests call functions the base lacks, so there they ran on stand-ins for what the base did.
- iPhone simulator, iOS 27: the same suite passes, and the whole tab was rendered folded and open, Light in Korean and
  Dark in English. It starts at Priority with no card, no groups row and no blank row.
- Moving the Priority menu glyph back to its old place fails its test on the simulator.
- A test through the real list builder failed before launched coding work was added to the fold, and passes after.
- Independent reviews: the plan review found the missing 2.5 s hold, and the second code review found an ended thread
  looked up in the filtered list. Both were fixed. The last review found no P0 or P1. The commit after it only builds the
  bots fold's thread index once per redraw.
- On 9b86565b44: strict build passes, 4,895 XCTest tests with 0 failures and 85 skipped, 867 Swift Testing tests pass, the
  GOAT2Native simulator build passes, 69 touched tests pass on the simulator, ios-swift-file-lines-over-800 is 0 / 0 and
  the discipline check has 0 findings.

NOT RUN: a physical phone, a paired live host, VoiceOver by hand, and scripts/check-ratchets.ts (this worktree has no
Node packages; the native ratchet script it shares its iOS check with passed).
